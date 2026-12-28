use std::future::Future;

use futures::channel::oneshot;
use tokio::runtime::Handle;

/// The app's one background thread: a single-threaded Tokio runtime, parked
/// in the kernel whenever there is nothing to do.
#[derive(Clone)]
pub struct Background {
    handle: Handle,
}

impl Background {
    pub fn start() -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            // DNS lookups and disk writes; they end after 10 idle seconds.
            .max_blocking_threads(2)
            .build()?;
        let handle = runtime.handle().clone();
        std::thread::Builder::new()
            .name("background".into())
            .stack_size(1024 * 1024)
            .spawn(move || runtime.block_on(std::future::pending::<()>()))?;
        Ok(Self { handle })
    }

    /// Runs `work` on the background thread. The receiver resolves with its
    /// result on any executor; dropping it does not cancel the work.
    pub fn run<F>(&self, work: F) -> oneshot::Receiver<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        self.handle.spawn(async move {
            let _ = tx.send(work.await);
        });
        rx
    }
}
