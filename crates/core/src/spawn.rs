//! Background work: tokio tasks that stop when what asked for them is dropped
//! (Go's context cancellation).

use std::{future::Future, pin::Pin, sync::Arc};

use parking_lot::Mutex;

pub type Work = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Where `Model::spawn` sends work.
#[derive(Clone, Default)]
pub enum Spawner {
    Tokio(tokio::runtime::Handle),
    /// Tests: the future is dropped unrun, as Go's testApp drops it.
    #[default]
    Drop,
    /// Tests that run what was started: see `Model::run_held`.
    Hold(Arc<Mutex<Vec<Work>>>),
}

/// A running task, aborted when this drops. Call [`Task::detach`] for work
/// that should end on its own (Go's `a.spawn` without a context).
#[must_use = "dropping a Task stops it; call detach() to let it run"]
#[derive(Debug, Default)]
pub struct Task(Option<tokio::task::AbortHandle>);

impl Task {
    pub fn none() -> Self {
        Self(None)
    }
    pub fn detach(mut self) {
        self.0 = None;
    }
    /// Whether it has ended, or never ran.
    pub fn is_finished(&self) -> bool {
        self.0.as_ref().is_none_or(|h| h.is_finished())
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        if let Some(h) = &self.0 {
            h.abort();
        }
    }
}

impl Spawner {
    pub fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) -> Task {
        match self {
            Spawner::Tokio(rt) => Task(Some(rt.spawn(work).abort_handle())),
            Spawner::Drop => Task::none(),
            Spawner::Hold(held) => {
                held.lock().push(Box::pin(work));
                Task::none()
            }
        }
    }
}
