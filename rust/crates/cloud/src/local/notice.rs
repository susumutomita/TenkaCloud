//! Lines for the operator's terminal. None carries a credential.

use std::rc::Rc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    Info(String),
    Warning(String),
}

#[derive(Clone)]
pub struct Notify(Rc<dyn Fn(Notice)>);

impl Notify {
    pub fn new(show: impl Fn(Notice) + 'static) -> Self {
        Self(Rc::new(show))
    }
    pub fn info(&self, message: String) {
        (self.0)(Notice::Info(message));
    }
    pub fn warn(&self, message: String) {
        (self.0)(Notice::Warning(message));
    }
}
