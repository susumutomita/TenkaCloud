//! Work that others wait for, whether it succeeds, fails or is abandoned.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use tokio::sync::watch;

/// Resolves once the [`Latch`] it came from is gone.
#[derive(Clone)]
pub(super) struct Opened(watch::Receiver<()>);

impl Opened {
    pub async fn wait(mut self) {
        while self.0.changed().await.is_ok() {}
    }
}

/// The newest latch of each key.
#[derive(Default)]
pub(super) struct Latches {
    newest: RefCell<HashMap<String, (u64, Opened)>>,
    created: Cell<u64>,
}

/// Holds its key closed until it is dropped or a newer latch takes the key over.
pub(super) struct Latch {
    latches: Rc<Latches>,
    key: String,
    id: u64,
    closed: watch::Sender<()>,
}

impl Latches {
    pub fn close(self: &Rc<Self>, key: &str) -> Latch {
        let (closed, opened) = watch::channel(());
        let id = self.created.get() + 1;
        self.created.set(id);
        let mut newest = self.newest.borrow_mut();
        newest.insert(key.to_owned(), (id, Opened(opened)));
        Latch {
            latches: Rc::clone(self),
            key: key.to_owned(),
            id,
            closed,
        }
    }
    pub fn get(&self, key: &str) -> Option<Opened> {
        let newest = self.newest.borrow();
        newest.get(key).map(|(_, opened)| opened.clone())
    }
}

impl Latch {
    pub fn opened(&self) -> Opened {
        Opened(self.closed.subscribe())
    }
}

impl Drop for Latch {
    fn drop(&mut self) {
        let mut newest = self.latches.newest.borrow_mut();
        if newest.get(&self.key).is_some_and(|(id, _)| *id == self.id) {
            newest.remove(&self.key);
        }
    }
}
