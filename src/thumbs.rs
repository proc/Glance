//! Background decoding of thumbnails for the strip.
//!
//! Requests are served newest first, so whatever just scrolled into view is
//! decoded before a backlog of thumbnails that have already scrolled past.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

use eframe::egui::{self, ColorImage};

/// Produces one thumbnail, or `None` if the image can't be read.
type Work = Box<dyn FnOnce() -> Option<ColorImage> + Send>;

struct Job {
    list_id: u64,
    index: usize,
    work: Work,
}

/// A finished thumbnail.
pub struct Done {
    /// The list the request was made for; results for an old list are stale.
    pub list_id: u64,
    pub index: usize,
    pub image: Option<ColorImage>,
}

#[derive(Default)]
struct Queue {
    jobs: Mutex<Vec<Job>>,
    wake: Condvar,
}

pub struct Thumbnailer {
    queue: Arc<Queue>,
    rx: Receiver<Done>,
}

impl Thumbnailer {
    /// Start the worker threads. They live for the rest of the program.
    pub fn new(ctx: &egui::Context) -> Self {
        let queue = Arc::new(Queue::default());
        let (tx, rx) = channel();
        for _ in 0..2 {
            let (queue, tx, ctx) = (queue.clone(), tx.clone(), ctx.clone());
            std::thread::spawn(move || worker(&queue, &tx, &ctx));
        }
        Self { queue, rx }
    }

    pub fn request(&self, list_id: u64, index: usize, work: Work) {
        if let Ok(mut jobs) = self.queue.jobs.lock() {
            jobs.push(Job {
                list_id,
                index,
                work,
            });
            self.queue.wake.notify_one();
        }
    }

    /// Forget every request that hasn't been started.
    pub fn clear(&self) {
        if let Ok(mut jobs) = self.queue.jobs.lock() {
            jobs.clear();
        }
    }

    /// Thumbnails finished since the last call.
    pub fn finished(&self) -> Vec<Done> {
        self.rx.try_iter().collect()
    }
}

fn worker(queue: &Queue, tx: &Sender<Done>, ctx: &egui::Context) {
    loop {
        let job = {
            let Ok(mut jobs) = queue.jobs.lock() else {
                return;
            };
            loop {
                if let Some(job) = jobs.pop() {
                    break job;
                }
                jobs = match queue.wake.wait(jobs) {
                    Ok(jobs) => jobs,
                    Err(_) => return,
                };
            }
        };
        let done = Done {
            list_id: job.list_id,
            index: job.index,
            image: (job.work)(),
        };
        if tx.send(done).is_err() {
            return; // the viewer is gone
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_come_back_with_their_index() {
        let thumbs = Thumbnailer::new(&egui::Context::default());
        for index in 0..5 {
            let work: Work = Box::new(move || {
                // Odd ones "fail to decode".
                (index % 2 == 0).then(|| ColorImage::filled([index + 1, 1], egui::Color32::RED))
            });
            thumbs.request(7, index, work);
        }
        let mut done = Vec::new();
        for _ in 0..2000 {
            done.extend(thumbs.finished());
            if done.len() == 5 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        done.sort_by_key(|d| d.index);
        let widths: Vec<_> = done
            .iter()
            .map(|d| (d.list_id, d.index, d.image.as_ref().map(|i| i.size[0])))
            .collect();
        assert_eq!(
            widths,
            [
                (7, 0, Some(1)),
                (7, 1, None),
                (7, 2, Some(3)),
                (7, 3, None),
                (7, 4, Some(5))
            ]
        );
    }
}
