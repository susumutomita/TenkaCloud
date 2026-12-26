//! Finding problems by what texts mean, with a language model that runs in this browser.
//!
//! `js/meaning.js` runs it in a worker, because only JavaScript has a library for that. What is
//! typed and what is compared stays here: only the model comes from another site.

use std::cell::Cell;
use std::collections::HashMap;
use std::pin::pin;
use std::rc::Rc;

use futures_util::future::{Either, select};
use leptos::prelude::*;
use serde_json::json;
use tenkacloud_ui::browser;
use tenkacloud_ui::time::now;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{MessageEvent, Worker, WorkerOptions, WorkerType};

/// Only its part for texts is fetched.
const MODEL: &str = "onnx-community/embeddinggemma-2-ONNX";
const REVISION: &str = "daa72c51243991dfcaf9f9137d2c573d8f7790c0";
/// Where the model is described, with its license.
pub const ABOUT: &str = "https://huggingface.co/onnx-community/embeddinggemma-2-ONNX";
/// `rust/crates/build/src/interfaces.rs` puts it there.
const SCRIPT: &str = "/assets/meaning/worker.js";
/// What the library calls the place where it keeps the model.
const KEPT: &str = "transformers-cache";
/// Milliseconds without any news after which nobody waits any longer.
const PATIENCE: i64 = 180_000;
const MOST: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Off,
    /// The percentage of the file that is being fetched.
    Loading(Option<u32>),
    Reading {
        done: usize,
        all: usize,
    },
    Ready,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// There was no answer for three minutes.
    Silent,
    Failed(String),
}

/// Why there is no answer.
enum Missing {
    /// Somebody stopped it, who does not have to be told.
    Stopped,
    Because(Trouble),
}

/// What a problem says about itself, in the words that the model was trained with.
pub struct Document {
    pub id: String,
    pub text: String,
}

#[derive(Clone, Copy)]
pub struct Meaning {
    worker: StoredValue<Option<Worker>, LocalStorage>,
    /// What was read already.
    known: StoredValue<HashMap<String, Vec<f32>>>,
    pub stage: RwSignal<Stage>,
    pub trouble: RwSignal<Option<Trouble>>,
}

/// The program that waits for an answer ends when the worker does.
fn same(a: &Worker, b: &Worker) -> bool {
    js_sys::Object::is(a, b)
}

impl Meaning {
    pub fn new() -> Self {
        let meaning = Self {
            worker: StoredValue::new_local(None),
            known: StoredValue::new(HashMap::new()),
            stage: RwSignal::new(Stage::Off),
            trouble: RwSignal::new(None),
        };
        on_cleanup(move || meaning.stop());
        meaning
    }

    /// Whether this browser lets a page compute on the graphics card.
    pub fn is_possible() -> bool {
        let navigator = browser::window().map(|window| window.navigator());
        navigator.is_some_and(|navigator| {
            js_sys::Reflect::has(&navigator, &"gpu".into()).unwrap_or_default()
        })
    }

    pub fn stop(self) {
        let worker = self.worker.try_update_value(Option::take).flatten();
        if let Some(worker) = worker {
            worker.terminate();
        }
        self.stage.try_set(Stage::Off);
    }

    fn give_up(self, missing: Missing) {
        if let Missing::Because(trouble) = missing {
            self.stop();
            self.trouble.try_set(Some(trouble));
        }
    }

    async fn ask(self, worker: &Worker, question: serde_json::Value) -> Result<JsValue, Missing> {
        let heard = Rc::new(Cell::new(now()));
        let news = Rc::clone(&heard);
        let answer = js_sys::Promise::new(&mut move |resolve, reject| {
            let (news, refuse) = (Rc::clone(&news), reject.clone());
            let hear = move |event: MessageEvent| {
                let data = event.data();
                let part = |name: &str| js_sys::Reflect::get(&data, &name.into()).ok();
                let part = |name| part(name).filter(|value| !value.is_undefined());
                news.set(now());
                if let Some(progress) = part("progress") {
                    let percent = progress.as_f64().map(|percent| percent.round() as u32);
                    self.stage.try_set(Stage::Loading(percent));
                } else if let Some(error) = part("error") {
                    let _ = refuse.call1(&JsValue::NULL, &error);
                } else {
                    let done = part("done").unwrap_or(JsValue::NULL);
                    let _ = resolve.call1(&JsValue::NULL, &done);
                }
            };
            let hear = Closure::<dyn Fn(MessageEvent)>::new(hear).into_js_value();
            worker.set_onmessage(Some(hear.unchecked_ref()));
            let failed = move |event: web_sys::Event| {
                let why = js_sys::Reflect::get(&event, &"message".into());
                let _ = reject.call1(&JsValue::NULL, &why.unwrap_or(JsValue::NULL));
            };
            let failed = Closure::<dyn Fn(web_sys::Event)>::new(failed).into_js_value();
            worker.set_onerror(Some(failed.unchecked_ref()));
            let question = js_sys::JSON::parse(&question.to_string());
            // Plain text always passes.
            let _ = question.and_then(|question| worker.post_message(&question));
        });
        let watch = async {
            loop {
                browser::sleep(1000).await;
                let is_there =
                    |now: &Option<Worker>| now.as_ref().is_some_and(|it| same(it, worker));
                if !self.worker.try_with_value(is_there).unwrap_or_default() {
                    return Missing::Stopped;
                }
                if now() - heard.get() > PATIENCE {
                    return Missing::Because(Trouble::Silent);
                }
            }
        };
        match select(pin!(JsFuture::from(answer)), pin!(watch)).await {
            Either::Left((Ok(answer), _)) => Ok(answer),
            Either::Left((Err(why), _)) => {
                let why = why.as_string().unwrap_or_else(|| format!("{why:?}"));
                Err(Missing::Because(Trouble::Failed(why)))
            }
            Either::Right((missing, _)) => Err(missing),
        }
    }

    /// Fetches the model, or takes it from what this browser kept.
    pub async fn load(self) {
        self.trouble.set(None);
        self.stage.set(Stage::Loading(None));
        let options = WorkerOptions::new();
        options.set_type(WorkerType::Module);
        let worker = match Worker::new_with_options(SCRIPT, &options) {
            Ok(worker) => worker,
            Err(why) => {
                return self.give_up(Missing::Because(Trouble::Failed(format!("{why:?}"))));
            }
        };
        self.worker.set_value(Some(worker.clone()));
        let question = json!({ "model": MODEL, "revision": REVISION });
        match self.ask(&worker, question).await {
            Ok(_) => self.stage.set(Stage::Ready),
            Err(missing) => self.give_up(missing),
        }
    }

    async fn read(self, worker: &Worker, text: String) -> Result<Vec<f32>, Missing> {
        let known = |known: &HashMap<String, Vec<f32>>| known.get(&text).cloned();
        if let Some(known) = self.known.try_with_value(known).flatten() {
            return Ok(known);
        }
        let answer = self.ask(worker, json!({ "text": text })).await?;
        let meaning = js_sys::Float32Array::new(&answer).to_vec();
        let kept = meaning.clone();
        self.known
            .try_update_value(|known| known.insert(text, kept));
        Ok(meaning)
    }

    async fn compare(
        self,
        worker: &Worker,
        wish: &str,
        documents: Vec<Document>,
    ) -> Result<Vec<String>, Missing> {
        let all = documents.len();
        let mut read = Vec::with_capacity(all);
        for (done, Document { id, text }) in documents.into_iter().enumerate() {
            self.stage.try_set(Stage::Reading { done, all });
            read.push((id, self.read(worker, text).await?));
        }
        let wish = format!("task: search result | query: {}", wish.trim());
        let wish = self.read(worker, wish).await?;
        Ok(closest(&wish, read))
    }

    /// The problems that are closest to a wish. Nothing where somebody stopped it or it failed.
    pub async fn rank(self, wish: &str, documents: Vec<Document>) -> Option<Vec<String>> {
        let worker = self.worker.try_with_value(Option::clone).flatten()?;
        self.trouble.set(None);
        match self.compare(&worker, wish, documents).await {
            Ok(found) => {
                self.stage.try_set(Stage::Ready);
                Some(found)
            }
            Err(missing) => {
                self.give_up(missing);
                None
            }
        }
    }

    /// Whether this browser has nothing left of the model.
    pub async fn forget(self) -> bool {
        let kept = browser::window().and_then(|window| window.caches().ok());
        let Some(kept) = kept else {
            return false;
        };
        JsFuture::from(kept.delete(KEPT)).await.is_ok()
    }
}

/// The best first. Texts with a similar meaning point into a similar direction.
fn closest(wish: &[f32], known: Vec<(String, Vec<f32>)>) -> Vec<String> {
    let length = |it: &[f32]| it.iter().map(|part| part * part).sum::<f32>().sqrt();
    let closeness = |it: &[f32]| {
        let along: f32 = wish.iter().zip(it).map(|(a, b)| a * b).sum();
        along / (length(wish) * length(it))
    };
    let known = known.into_iter().map(|(id, it)| (id, closeness(&it)));
    let mut known: Vec<_> = known.filter(|(_, close)| close.is_finite()).collect();
    known.sort_by(|(_, a), (_, b)| b.total_cmp(a));
    known.into_iter().take(MOST).map(|(id, _)| id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_closest_come_first_whatever_their_length() {
        let known = [
            ("far", [0.0, 1.0]),
            ("same", [0.2, 0.0]),
            ("near", [9.0, 1.0]),
            ("nothing", [0.0, 0.0]),
            ("odd", [f32::NAN, 1.0]),
        ];
        let known = known.map(|(id, it)| (id.to_owned(), it.to_vec())).to_vec();
        assert_eq!(closest(&[3.0, 0.0], known), ["same", "near", "far"]);
        let many = (0..9).map(|id| (id.to_string(), vec![1.0]));
        assert_eq!(closest(&[1.0], many.collect()), ["0", "1", "2", "3", "4"]);
    }
}
