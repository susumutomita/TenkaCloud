//! One plugin in one QuickJS runtime. The engine has no file, network, process or timer access;
//! `engine.js` adds the few globals that plugins get.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use hmac::{Hmac, KeyInit as _, Mac};
use rquickjs::function::{Args, IntoArg};
use rquickjs::{
    CatchResultExt, CaughtError, Context, Ctx, Exception, Function, IntoJs, Module, Object,
    Persistent, Runtime, TypedArray, Value as JsValue,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tenkacloud_core::error::Fault;
use tenkacloud_core::js;

const ENGINE: &str = include_str!("engine.js");

/// What one plugin may use before its call fails.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub memory_bytes: usize,
    /// What Node gives a script. It must stay well below the stack of the thread that runs the
    /// host.
    pub stack_bytes: usize,
    pub call: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory_bytes: 256 * 1024 * 1024,
            stack_bytes: 1024 * 1024,
            call: Duration::from_secs(10),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Contract {
    pub version: i64,
    pub ticks: bool,
    pub migrates: bool,
}

/// An argument of a plugin hook.
pub(crate) enum Arg<'a> {
    Json(&'a Value),
    Text(&'a str),
    Number(i64),
    Undefined,
}

pub(crate) struct Instance {
    pub contract: Contract,
    // Released before the runtime that owns it.
    hooks: Persistent<Object<'static>>,
    context: Context,
    clock: Rc<Clock>,
    limits: Limits,
}

#[derive(Default)]
struct Clock {
    deadline: Cell<Option<Instant>>,
    expired: Cell<bool>,
}

/// A failed call. `broken` engines hold an unknown state and must be rebuilt.
pub(crate) struct Failure {
    pub fault: Fault,
    pub broken: bool,
}

impl Instance {
    pub fn load(bundle: &str, limits: Limits) -> std::result::Result<Self, Failure> {
        let unavailable = |error: rquickjs::Error| Failure {
            fault: Fault::internal(format!("Battle engine is unavailable: {error}")),
            broken: true,
        };
        let runtime = Runtime::new().map_err(unavailable)?;
        runtime.set_memory_limit(limits.memory_bytes);
        runtime.set_max_stack_size(limits.stack_bytes);
        let clock = Rc::new(Clock::default());
        let watched = Rc::clone(&clock);
        runtime.set_interrupt_handler(Some(Box::new(move || {
            let late = watched.deadline.get().is_some_and(|at| Instant::now() > at);
            watched.expired.set(watched.expired.get() || late);
            late
        })));
        let context = Context::full(&runtime).map_err(unavailable)?;
        let loaded = run(&context, &clock, limits, |ctx| {
            let (surroundings, evaluated) =
                Module::declare(ctx.clone(), "surroundings", ENGINE)?.eval()?;
            evaluated.finish::<()>()?;
            let install: Function = surroundings.get("default")?;
            let load: Function = install.call((natives(ctx)?,))?;
            // Complete by itself, so that nothing of it ends up outside of the function.
            Module::declare(ctx.clone(), "rules", bundle)?;
            let module = format!("(function (exports, require, module) {{{bundle}\n}})");
            // In strict mode, as in the module that a Worker has of it.
            let factory: Function = ctx.eval(module)?;
            let hooks: Object = load.call((factory,))?;
            let version: f64 = hooks.get("version")?;
            let contract = Contract {
                version: version as i64,
                ticks: hooks.get("ticks")?,
                migrates: hooks.get("migrates")?,
            };
            Ok((contract, Persistent::save(ctx, hooks)))
        });
        let (contract, hooks) = loaded?;
        Ok(Self {
            contract,
            hooks,
            context,
            clock,
            limits,
        })
    }

    /// The hook's JSON result, or `None` for `undefined`.
    pub fn call(
        &self,
        hook: &str,
        arguments: &[Arg<'_>],
    ) -> std::result::Result<Option<Value>, Failure> {
        let text = run(&self.context, &self.clock, self.limits, |ctx| {
            let hook: Function = self.hooks.clone().restore(ctx)?.get(hook)?;
            let mut values = Args::new(ctx.clone(), arguments.len());
            for argument in arguments {
                argument.to_js(ctx)?.into_arg(&mut values)?;
            }
            let result: JsValue = hook.call_arg(values)?;
            let json = ctx.json_stringify(result)?;
            json.map(|json| json.to_string()).transpose()
        })?;
        let value = text.map(|text| serde_json::from_str(&text)).transpose();
        value.map_err(|error| Failure {
            fault: Fault::internal(format!("Coordination plugin returned {error}.")),
            broken: false,
        })
    }
}

impl Arg<'_> {
    fn to_js<'js>(&self, ctx: &Ctx<'js>) -> rquickjs::Result<JsValue<'js>> {
        match self {
            Self::Json(value) => ctx.json_parse(value.to_string()),
            Self::Text(text) => text.into_js(ctx),
            Self::Number(number) => (*number as f64).into_js(ctx),
            Self::Undefined => Ok(JsValue::new_undefined(ctx.clone())),
        }
    }
}

fn run<T>(
    context: &Context,
    clock: &Clock,
    limits: Limits,
    body: impl for<'js> FnOnce(&Ctx<'js>) -> rquickjs::Result<T>,
) -> std::result::Result<T, Failure> {
    clock.expired.set(false);
    clock.deadline.set(Some(Instant::now() + limits.call));
    let result = context.with(|ctx| body(&ctx).catch(&ctx).map_err(|error| describe(&error)));
    clock.deadline.set(None);
    result.map_err(|message| {
        let expired = clock.expired.get();
        let exhausted = message.contains("out of memory");
        Failure {
            fault: Fault::internal(if expired {
                format!(
                    "Coordination plugin did not answer within {} ms.",
                    limits.call.as_millis()
                )
            } else {
                message
            }),
            broken: expired || exhausted,
        }
    })
}

fn describe(error: &CaughtError<'_>) -> String {
    match error {
        CaughtError::Exception(exception) => exception
            .message()
            .filter(|message| !message.is_empty())
            .unwrap_or_else(|| "Coordination plugin failed.".to_owned()),
        CaughtError::Value(value) => value
            .as_string()
            .and_then(|text| text.to_string().ok())
            .unwrap_or_else(|| "Coordination plugin failed.".to_owned()),
        CaughtError::Error(error) => error.to_string(),
    }
}

fn natives<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<Object<'js>> {
    let native = Object::new(ctx.clone())?;
    // SHA-256, or HMAC-SHA-256 when a key is given.
    let sha256 = |ctx: Ctx<'js>, chunks: Vec<String>, key: Option<String>, hex: bool| {
        let digest = match key {
            None => {
                let mut hash = Sha256::new();
                chunks.iter().for_each(|chunk| hash.update(chunk));
                hash.finalize()
            }
            Some(key) => {
                let mut hash = Hmac::<Sha256>::new_from_slice(key.as_bytes())
                    .map_err(|error| Exception::throw_type(&ctx, &error.to_string()))?;
                chunks
                    .iter()
                    .for_each(|chunk| hash.update(chunk.as_bytes()));
                hash.finalize().into_bytes()
            }
        };
        if hex {
            js::hex(&digest).into_js(&ctx)
        } else {
            TypedArray::<u8>::new(ctx, digest.to_vec()).map(TypedArray::into_value)
        }
    };
    native.set("sha256", Function::new(ctx.clone(), sha256)?)?;
    let compare = |left: String, right: String| js::locale_compare(&left, &right) as i32;
    native.set("compare", Function::new(ctx.clone(), compare)?)?;
    Ok(native)
}
