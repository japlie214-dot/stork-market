//! How background work reaches the model: it never touches it, it posts a job
//! that the frame runs (Go's `a.post`).

use std::sync::{Arc, mpsc};

use parking_lot::Mutex;

use crate::model::Model;

pub type Job = Box<dyn FnOnce(&mut Model) + Send>;

type Waker = Arc<dyn Fn() + Send + Sync>;

/// A handle background work keeps: `post.post(|m| …)`.
#[derive(Clone)]
pub struct Post {
    tx: mpsc::Sender<Job>,
    waker: Arc<Mutex<Option<Waker>>>,
}

pub(crate) fn channel() -> (Post, mpsc::Receiver<Job>) {
    let (tx, rx) = mpsc::channel();
    (Post { tx, waker: Arc::default() }, rx)
}

impl Post {
    /// Runs `f` on the model, then publishes what changed to the window, as
    /// Go's `a.post` does.
    pub fn post(&self, f: impl FnOnce(&mut Model) + Send + 'static) {
        self.send(Box::new(move |m: &mut Model| {
            f(m);
            m.publish_ui();
        }));
    }

    /// Runs `f` on the model without publishing (Go's `a.postModel`): for what
    /// arrives often and repaints only the charts that show it.
    pub fn post_model(&self, f: impl FnOnce(&mut Model) + Send + 'static) {
        self.send(Box::new(f));
    }

    fn send(&self, job: Job) {
        // The model is gone with the window: what comes later has no one.
        if self.tx.send(job).is_ok() {
            let waker = self.waker.lock().clone();
            if let Some(wake) = waker {
                wake();
            }
        }
    }

    /// The app asks for a frame here (`egui::Context::request_repaint`).
    pub fn set_waker(&self, wake: impl Fn() + Send + Sync + 'static) {
        *self.waker.lock() = Some(Arc::new(wake));
    }
}
