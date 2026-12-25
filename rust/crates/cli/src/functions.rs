//! Threads that run the functions of the built-in Simulator.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_python::{INTERPRETER, LIBRARY, Means, Outcome, Program, Runtime, Step};
use tenkacloud_simulator::{Ask, Runner};
use tokio::sync::{OnceCell, Semaphore, mpsc, oneshot};
use tokio::task::spawn_blocking;

use crate::platform::fill;

/// The time of a function goes on while others compute, so not many of them share a processor.
const PER_PROCESSOR: usize = 4;
/// How soon a function that sleeps notices that the Simulator ends.
const NAP: Duration = Duration::from_millis(100);

type Asked = (String, oneshot::Sender<String>);

pub struct Threads {
    /// Read once somebody calls a function.
    runtime: OnceCell<Arc<Runtime>>,
    free: Semaphore,
    ended: Arc<AtomicBool>,
}

impl Default for Threads {
    fn default() -> Self {
        let processors = std::thread::available_parallelism().map_or(1, usize::from);
        Self {
            runtime: OnceCell::new(),
            free: Semaphore::new(processors * PER_PROCESSOR),
            ended: Arc::default(),
        }
    }
}

impl Threads {
    /// Stops the functions that run, and starts no other.
    pub fn end(&self) {
        self.ended.store(true, Ordering::Relaxed);
        self.free.close();
    }
}

fn lost(error: impl std::fmt::Display) -> Fault {
    Fault::internal(format!("The thread of a function failed: {error}"))
}

fn play(
    runtime: &Runtime,
    program: &Program,
    asks: &mpsc::Sender<Asked>,
    ended: &AtomicBool,
) -> Result<Outcome> {
    let now = || {
        let elapsed = SystemTime::now().duration_since(UNIX_EPOCH);
        u64::try_from(elapsed.unwrap_or_default().as_nanos()).unwrap_or(u64::MAX)
    };
    let means = Means {
        now: Box::new(now),
        random: Box::new(fill),
    };
    let mut run = runtime.begin(program, means)?;
    loop {
        if ended.load(Ordering::Relaxed) {
            fail!("The Simulator ends.");
        }
        match run.step() {
            Step::Works => {}
            Step::Sleeps(nanoseconds) => {
                let ends = std::time::Instant::now() + Duration::from_nanos(nanoseconds);
                while !ended.load(Ordering::Relaxed) {
                    let left = ends.saturating_duration_since(std::time::Instant::now());
                    if left.is_zero() {
                        break;
                    }
                    std::thread::sleep(left.min(NAP));
                }
            }
            Step::Asks(line) => {
                let (answer, answered) = oneshot::channel();
                asks.blocking_send((line, answer)).map_err(lost)?;
                run.answer(answered.blocking_recv().map_err(lost)?);
            }
            Step::Ends(outcome) => return Ok(outcome),
        }
    }
}

#[async_trait(?Send)]
impl Runner for Threads {
    async fn run(&self, program: Program, ask: &mut Ask<'_>) -> Result<Outcome> {
        let _free = self.free.acquire().await.map_err(lost)?;
        let read = || async {
            let runtime = spawn_blocking(|| Runtime::new(INTERPRETER, LIBRARY));
            Ok::<_, Fault>(Arc::new(runtime.await.map_err(lost)??))
        };
        let runtime = Arc::clone(self.runtime.get_or_try_init(read).await?);
        let (asks, mut asked) = mpsc::channel(1);
        let ended = Arc::clone(&self.ended);
        let thread = spawn_blocking(move || play(&runtime, &program, &asks, &ended));
        while let Some((line, answer)) = asked.recv().await {
            // Nobody takes the answer once the thread has failed, which the thread itself says.
            let _ = answer.send(ask(&line));
        }
        thread.await.map_err(lost)?
    }
}
