//! Runs requests and tasks as sections: what one poll of a future does is one transaction. A
//! section's writes are durable before the future continues, before a request it began is sent and
//! before the tasks it spawned start.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Wake, Waker};

use futures_util::future::LocalBoxFuture;
use std::future::poll_fn;
use tenkacloud_core::error::{Fault, Result};

use crate::lease::Lease;
use crate::replica::{Change, Place, Rejected, Replica, outdated};

/// For how long a request starts over because others changed the organization first. Each time one
/// of the others is done, so only a crowd that keeps growing can hold it up until then.
const CROWDED_MS: i64 = 10_000;

/// What the rules want done beyond the database, held back until their section is durable.
#[derive(Default)]
pub struct Effects {
    spawned: RefCell<Vec<LocalBoxFuture<'static, ()>>>,
    /// The section ended at a [`Effects::settled`], not to wait for anything.
    settling: Cell<bool>,
}

impl Effects {
    /// Starts `task` once the current section is durable, or never if it is discarded.
    pub fn spawn(&self, task: LocalBoxFuture<'static, ()>) {
        self.spawned.borrow_mut().push(task);
    }
    /// Ends the current section. Whatever leaves this process awaits this first.
    pub async fn settled(&self) {
        let mut ended = false;
        poll_fn(|context| {
            if ended {
                return Poll::Ready(());
            }
            ended = true;
            self.settling.set(true);
            context.waker().wake_by_ref();
            Poll::Pending
        })
        .await;
    }
}

/// Where sections run.
#[derive(Clone)]
pub struct Work {
    pub replica: Rc<Replica>,
    pub effects: Rc<Effects>,
    /// Set for the work that only one process does at a time. It ends once the lease is lost.
    pub lease: Option<Rc<Lease>>,
    /// Runs an accepted task to its end, beyond the request that began it.
    pub start: Rc<dyn Fn(LocalBoxFuture<'static, ()>)>,
}

/// Tells one future's wake-ups from those of the commits in between.
#[derive(Default)]
struct Woken {
    flag: AtomicBool,
    outer: Mutex<Option<Waker>>,
}

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.flag.store(true, Ordering::SeqCst);
        let outer = self.outer.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(waker) = &*outer {
            waker.wake_by_ref();
        }
    }
}

impl Woken {
    async fn wait(&self) {
        poll_fn(|context| {
            let mut outer = self.outer.lock().unwrap_or_else(PoisonError::into_inner);
            *outer = Some(context.waker().clone());
            if self.flag.swap(false, Ordering::SeqCst) {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
    }
}

struct Section<T> {
    result: Poll<T>,
    changes: Vec<Change>,
    spawned: Vec<LocalBoxFuture<'static, ()>>,
    settling: bool,
    generation: i64,
}

impl Work {
    fn section<T>(
        &self,
        future: Pin<&mut (dyn Future<Output = T> + '_)>,
        woken: &Arc<Woken>,
        under: &[Change],
    ) -> Result<Section<T>> {
        let waker = Waker::from(Arc::clone(woken));
        let generation = self.replica.generation();
        self.replica.lay_over(under)?;
        self.effects.settling.set(false);
        let result = future.poll(&mut Context::from_waker(&waker));
        Ok(Section {
            result,
            changes: self.replica.take_changes(under)?,
            spawned: self.effects.spawned.take(),
            settling: self.effects.settling.get(),
            generation,
        })
    }

    fn release(&self, spawned: Vec<LocalBoxFuture<'static, ()>>) {
        for task in spawned {
            (self.start)(Box::pin(resume(self.clone(), task)));
        }
    }

    /// Continues a future whose first section is durable.
    async fn follow<T>(
        &self,
        mut future: Pin<Box<dyn Future<Output = T> + '_>>,
        woken: Arc<Woken>,
        mut settling: bool,
    ) -> Result<T> {
        loop {
            woken.wait().await;
            if !settling {
                self.replica.pull().await?;
            }
            let section = self.section(future.as_mut(), &woken, &[])?;
            if !section.changes.is_empty() {
                let _turn = self.replica.commit_turn().await;
                let mut changes = section.changes;
                let mut generation = section.generation;
                loop {
                    if self.replica.generation() != generation {
                        // What the section did outside cannot be done again, so its writes move
                        // to the current rows, or the work ends as if the process had.
                        let moved = self.replica.rebase(changes)?;
                        changes = moved.ok_or_else(outdated)?;
                        generation = self.replica.generation();
                    }
                    let lease = self.lease.as_deref();
                    match self.replica.commit(&changes, generation, lease).await {
                        Ok(()) => break,
                        Err(Rejected::Outdated) => {}
                        Err(Rejected::Failed(fault)) => return Err(fault),
                    }
                }
            }
            self.release(section.spawned);
            match section.result {
                Poll::Ready(result) => return Ok(result),
                Poll::Pending => settling = section.settling,
            }
        }
    }
}

/// Runs `make`'s future on the latest rows. Until its first section is durable nothing has left
/// this process, so it starts over whenever others changed the organization in the meantime.
/// What is `likely` to write need not find that out first.
pub async fn serve<'a, T>(
    work: &Work,
    mut likely: bool,
    make: impl Fn() -> Pin<Box<dyn Future<Output = T> + 'a>>,
) -> Result<T> {
    let replica = &work.replica;
    let begin = |under: &[Change]| {
        let woken = Arc::<Woken>::default();
        let mut future = make();
        let section = work.section(future.as_mut(), &woken, under)?;
        Ok::<_, Fault>((section, future, woken))
    };
    replica.pull().await?;
    let since = replica.now();
    loop {
        let mut begun = if likely { None } else { Some(begin(&[])?) };
        if begun
            .as_ref()
            .is_none_or(|(section, ..)| !section.changes.is_empty())
        {
            let lease = work.lease.as_deref();
            let place = replica.place(lease.is_some()).await;
            let (Place::First(group, _) | Place::Later(group)) = &place;
            let under = group.changes();
            let current = |(section, ..): &(Section<T>, _, _)| {
                under.is_empty() && section.generation == replica.generation()
            };
            let mut begins = match begun.take().filter(current) {
                Some(begun) => begun,
                None => begin(&under)?,
            };
            replica.fits(&begins.0.changes)?;
            group.add(std::mem::take(&mut begins.0.changes));
            begun = Some(begins);
            let committed = match place {
                Place::First(group, turn) => replica.commit_group(&group, turn, lease).await,
                Place::Later(group) => replica.outcome(&group).await,
            };
            match committed {
                Ok(()) => {}
                // The latest rows are there already, and whoever waits falls behind.
                Err(Rejected::Outdated) if replica.now() - since < CROWDED_MS => {
                    likely = true;
                    continue;
                }
                Err(Rejected::Outdated) => return Err(outdated()),
                Err(Rejected::Failed(fault)) => return Err(fault),
            }
        }
        let Some((section, future, woken)) = begun else {
            continue;
        };
        work.release(section.spawned);
        return match section.result {
            Poll::Ready(result) => Ok(result),
            Poll::Pending => work.follow(future, woken, section.settling).await,
        };
    }
}

/// A task that a durable section began. It ends quietly when its work was taken over.
async fn resume(work: Work, task: LocalBoxFuture<'static, ()>) {
    let woken = Arc::<Woken>::default();
    woken.flag.store(true, Ordering::SeqCst);
    let _: Result<(), Fault> = work.follow(task, woken, false).await;
}
