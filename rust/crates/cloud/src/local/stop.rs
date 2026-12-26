//! The operator's request to stop, observed by everything that waits.

use tokio::sync::watch;

#[derive(Clone)]
pub struct Stop(watch::Receiver<bool>);

pub struct Stopping(watch::Sender<bool>);

impl Stop {
    pub fn channel() -> (Stopping, Self) {
        let (sender, receiver) = watch::channel(false);
        (Stopping(sender), Self(receiver))
    }
    pub fn requested(&self) -> bool {
        *self.0.borrow()
    }
    /// Resolves once a stop is requested. Whoever could request it may already be gone; then it
    /// never resolves.
    pub async fn wait(&self) {
        let mut receiver = self.0.clone();
        if receiver.wait_for(|stop| *stop).await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

impl Stopping {
    pub fn stop(&self) {
        self.0.send_replace(true);
    }
}
