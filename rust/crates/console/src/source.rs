//! What a screen shows of the server and changes there.

use std::future::Future;

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::de::DeserializeOwned;
use tenkacloud_ui::browser;
use tenkacloud_ui::http::{Call, Failure};
use tenkacloud_ui::parts::{Notice, Tone};

use crate::state::Console;

/// How often a list is read again that others change too.
pub const RENEW: u64 = 30_000;

type Asking = Box<dyn Fn() -> Call + Send + Sync>;

pub struct Source<A: Send + Sync + 'static> {
    pub console: Console,
    asking: StoredValue<Asking>,
    pub value: RwSignal<Option<A>>,
    /// Why it could not be read, until it can.
    unread: RwSignal<Option<String>>,
    /// Why a change was refused, until the next change.
    refused: RwSignal<Option<String>>,
    pub busy: RwSignal<bool>,
}

impl<A: Send + Sync + 'static> Clone for Source<A> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<A: Send + Sync + 'static> Copy for Source<A> {}

impl<A: DeserializeOwned + PartialEq + Send + Sync + 'static> Source<A> {
    /// Reads now, and again after every so many milliseconds if there are any.
    pub fn new(
        console: Console,
        every: Option<u64>,
        asking: impl Fn() -> Call + Send + Sync + 'static,
    ) -> Self {
        let source = Self {
            console,
            asking: StoredValue::new(Box::new(asking)),
            value: RwSignal::new(None),
            unread: RwSignal::new(None),
            refused: RwSignal::new(None),
            busy: RwSignal::new(false),
        };
        Effect::new(move || {
            spawn_local(source.renew());
            if let Some(every) = every {
                browser::every(every, move || spawn_local(source.renew()));
            }
        });
        source
    }

    pub async fn renew(self) {
        let Some(call) = self.asking.try_with_value(|asking| asking()) else {
            return;
        };
        match self.console.send::<A>(call).await {
            Ok(value) => {
                self.unread.try_set(None);
                let same = |shown: &Option<A>| shown.as_ref() == Some(&value);
                if self.value.try_with_untracked(same) == Some(false) {
                    self.value.set(Some(value));
                }
            }
            Err(failure) => drop(self.unread.try_set(Some(failure.to_string()))),
        }
    }

    /// Does `work`, one at a time, and shows what became of it.
    pub fn attempt(self, work: impl Future<Output = Result<(), Failure>> + 'static) {
        self.attempt_or(async { work.await.map_err(|failure| failure.to_string()) });
    }

    /// The same for work that explains itself what went wrong.
    pub fn attempt_or(self, work: impl Future<Output = Result<(), String>> + 'static) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.refused.set(None);
        spawn_local(async move {
            if let Err(why) = work.await {
                self.refused.try_set(Some(why));
            }
            self.renew().await;
            self.busy.try_set(false);
        });
    }

    /// The same for a change whose answer says nothing of interest.
    pub fn make(self, call: Call) {
        self.attempt(self.console.tell(call));
    }

    /// Nothing can be changed now.
    pub fn off(self) -> Signal<bool> {
        Signal::derive(move || !self.console.may_change() || self.busy.get())
    }

    pub fn error(self) -> Option<String> {
        self.refused.get().or_else(|| self.unread.get())
    }

    /// What went wrong, if something did.
    pub fn trouble(self) -> impl IntoView {
        move || {
            let error = self.error()?;
            Some(view! { <Notice tone=Tone::Bad>{error}</Notice> })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::screen;

    #[test]
    fn tells_first_what_became_of_the_change() {
        screen(|shown| {
            let source = Source::<u32>::new(shown.console, None, || Call::get("x"));
            assert_eq!(source.error(), None);
            source.unread.set(Some("unread".into()));
            assert_eq!(source.error().as_deref(), Some("unread"));
            source.refused.set(Some("refused".into()));
            assert!(source.trouble().into_view().to_html().contains("refused"));
            assert!(!source.off().get());
            source.busy.set(true);
            assert!(source.off().get());
        });
    }
}
