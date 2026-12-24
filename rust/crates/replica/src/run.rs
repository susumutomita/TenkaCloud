//! Runs requests and tasks as sections: what one poll of a future does is one transaction. A
//! section's writes are durable before the future continues, before a request it began is sent and
//! before the tasks it spawned start.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Wake, Waker};

use futures_util::future::LocalBoxFuture;
use std::future::poll_fn;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::js::hex;

use crate::replica::{Change, Rejected, Replica, RowId, outdated};

/// How often a request starts over because others changed the organization first.
const ATTEMPTS: usize = 8;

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
    /// The tables whose rows only one piece of work changes at a time. Work that wrote such a row
    /// ends once somebody else wrote it too: what it still remembers of the row is outdated.
    pub exclusive: &'static [&'static str],
    /// Fresh random bytes, to recognize a commit whose answer was lost.
    pub random: Rc<dyn Fn() -> [u8; 16]>,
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

/// The exclusive rows as a piece of work left them.
#[derive(Default)]
struct Own(HashMap<RowId, Option<Rc<str>>>);

impl Own {
    /// Whether nobody else changed them since.
    fn keep(&mut self, work: &Work, changes: &[Change]) -> bool {
        let exclusive = |change: &&Change| work.exclusive.contains(&&*change.row.0);
        changes.iter().filter(exclusive).all(|change| {
            let left = self.0.insert(change.row.clone(), change.after.clone());
            left.is_none_or(|left| left == change.before)
        })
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
    ) -> Result<Section<T>> {
        let waker = Waker::from(Arc::clone(woken));
        let generation = self.replica.generation();
        self.effects.settling.set(false);
        let result = future.poll(&mut Context::from_waker(&waker));
        Ok(Section {
            result,
            changes: self.replica.take_changes()?,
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
        mut own: Own,
    ) -> Result<T> {
        loop {
            woken.wait().await;
            if !settling {
                self.replica.pull().await?;
            }
            let section = self.section(future.as_mut(), &woken)?;
            if !own.keep(self, &section.changes) {
                return Err(outdated());
            }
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
                    let name = hex(&(self.random)());
                    match self.replica.commit(&changes, generation, &name).await {
                        Ok(()) => break,
                        Err(Rejected::Outdated) => self.replica.pull().await?,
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
pub async fn serve<'a, T>(
    work: &Work,
    make: impl Fn() -> Pin<Box<dyn Future<Output = T> + 'a>>,
) -> Result<T> {
    let mut turn = None;
    let mut own = Own::default();
    for _ in 0..ATTEMPTS {
        work.replica.pull().await?;
        let woken = Arc::<Woken>::default();
        let mut future = make();
        let section = work.section(future.as_mut(), &woken)?;
        if !section.changes.is_empty() {
            if turn.is_none() {
                turn = Some(work.replica.commit_turn().await);
            }
            let name = hex(&(work.random)());
            let committed = work
                .replica
                .commit(&section.changes, section.generation, &name)
                .await;
            match committed {
                Ok(()) => {}
                Err(Rejected::Outdated) => continue,
                Err(Rejected::Failed(fault)) => return Err(fault),
            }
        }
        drop(turn);
        own.keep(work, &section.changes);
        work.release(section.spawned);
        return match section.result {
            Poll::Ready(result) => Ok(result),
            Poll::Pending => work.follow(future, woken, section.settling, own).await,
        };
    }
    Err(outdated())
}

/// A task that a durable section began. It ends quietly when its work was taken over.
async fn resume(work: Work, task: LocalBoxFuture<'static, ()>) {
    let woken = Arc::<Woken>::default();
    woken.flag.store(true, Ordering::SeqCst);
    let _: Result<(), Fault> = work.follow(task, woken, false, Own::default()).await;
}
