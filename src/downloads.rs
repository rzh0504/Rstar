//! Each download queue starts its own workers on first use.

use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;

const WORKERS: usize = 4;
type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
pub struct DownloadQueue {
    sender: Option<Sender<Job>>,
}

impl DownloadQueue {
    pub fn submit(&mut self, job: impl FnOnce() + Send + 'static) -> bool {
        let sender = self.sender.get_or_insert_with(start_workers);
        if sender.send(Box::new(job)).is_err() {
            // No workers could start. Allow a later submission to try again.
            self.sender = None;
            return false;
        }
        true
    }
}

fn start_workers() -> Sender<Job> {
    let (tx, rx) = channel::<Job>();
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..WORKERS {
        let rx = rx.clone();
        let _ = thread::Builder::new().spawn(move || {
            loop {
                // Release the receiver lock before running the download.
                let next = rx.lock().unwrap_or_else(|e| e.into_inner()).recv();
                let Ok(job) = next else { break };
                job();
            }
        });
    }
    tx
}
