//! Who is signed in.

use leptos::ev;
use leptos::leptos_dom::helpers::window_event_listener;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use crate::time::now;

/// What proves it to the server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Token {
    /// A cookie that no script can read.
    Cookie,
    Key(String),
}

/// Leaves when nobody has touched the page for this long.
pub fn leave_when_idle(milliseconds: i64, leave: impl Fn() + Clone + Send + Sync + 'static) {
    let last = StoredValue::new(now());
    let touched = move || last.set_value(now());
    let listeners = [
        window_event_listener(ev::mousedown, move |_| touched()),
        window_event_listener(ev::keydown, move |_| touched()),
        window_event_listener(ev::touchstart, move |_| touched()),
        window_event_listener(ev::focus, move |_| touched()),
        window_event_listener(ev::scroll, move |_| touched()),
    ];
    on_cleanup(move || listeners.into_iter().for_each(|listener| listener.remove()));
    // A computer that slept does not run timers, so the clock is asked instead of counting.
    crate::browser::every(30_000, move || {
        if now() - last.get_value() >= milliseconds {
            leave();
        }
    });
}
