//! What `js/worker.js` calls, and what this crate needs of the browser.

use std::rc::Rc;

use futures_util::future::LocalBoxFuture;
use js_sys::{Function, Promise, Uint8Array};
use tenkacloud_core::platform::Platform;
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsError, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::{Clock, Exercise};

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = Date)]
    fn now() -> f64;
    #[wasm_bindgen(js_namespace = crypto, js_name = getRandomValues)]
    fn random_values(out: &Uint8Array);
    #[wasm_bindgen(js_namespace = console, js_name = info)]
    fn log(message: &str);
    #[wasm_bindgen(js_name = setTimeout)]
    fn set_timeout(done: &Function, milliseconds: f64);
}

fn random(out: &mut [u8]) {
    // As much as a browser gives at once.
    for part in out.chunks_mut(65_536) {
        let filled = Uint8Array::new_with_length(part.len() as u32);
        random_values(&filled);
        filled.copy_to(part);
    }
}

struct Page;

impl Platform for Page {
    fn now(&self) -> i64 {
        now() as i64
    }
    fn random(&self, out: &mut [u8]) {
        random(out);
    }
    fn log(&self, message: &str) {
        log(message);
    }
    fn spawn(&self, task: LocalBoxFuture<'static, ()>) {
        wasm_bindgen_futures::spawn_local(task);
    }
    fn sleep(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        let slept = Promise::new(&mut |resolve, _| set_timeout(&resolve, milliseconds as f64));
        Box::pin(async move {
            // A timer does not fail.
            let _ = JsFuture::from(slept).await;
        })
    }
    fn ports_free(&self, _ports: Vec<u16>, _host: String) -> LocalBoxFuture<'static, bool> {
        // A page has no ports, so none is taken.
        Box::pin(async { true })
    }
}

fn shown(fault: tenkacloud_core::error::Fault) -> JsError {
    JsError::new(&fault.to_string())
}

#[wasm_bindgen]
pub struct Opened(Rc<Exercise>);

#[wasm_bindgen(getter_with_clone)]
pub struct Answer {
    pub status: u16,
    pub kind: String,
    pub body: String,
}

/// Deploys the problem with these files.
#[wasm_bindgen]
pub async fn open(metadata: String, template: String) -> Result<Opened, JsError> {
    let clock = Clock {
        now: || (now() * 1e6) as u64,
        random,
    };
    let exercise = Exercise::open(Rc::new(Page), clock, &metadata, &template).await;
    Ok(Opened(Rc::new(exercise.map_err(shown)?)))
}

#[wasm_bindgen]
impl Opened {
    /// Resolves to an [`Answer`].
    pub fn ask(
        &self,
        method: &str,
        query: Option<String>,
        kind: Option<String>,
        body: String,
    ) -> Promise {
        let exercise = Rc::clone(&self.0);
        let method = match method {
            "GET" => "GET",
            "POST" => "POST",
            _ => return Promise::reject(&JsError::new("The page has no such method.").into()),
        };
        wasm_bindgen_futures::future_to_promise(async move {
            let answer = exercise.ask(method, query, kind, body.into_bytes()).await;
            let answer = answer.map_err(shown)?;
            Ok(JsValue::from(Answer {
                status: answer.status,
                kind: answer.content_type.to_owned(),
                body: String::from_utf8_lossy(&answer.body).into_owned(),
            }))
        })
    }

    #[wasm_bindgen(js_name = solvedBy)]
    pub fn solved_by(&self, submission: &str) -> bool {
        self.0.solved_by(submission)
    }
}
