//! The background thread that runs the nest while the window stays responsive.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use deepnest_core::{Config, NestResult, Nester};
use deepnest_io::Part;
use eframe::egui;

pub enum Update {
    Progress {
        generation: usize,
        evaluated: usize,
        /// Best layouts so far, best first. Empty when nothing changed.
        results: Vec<NestResult>,
        /// Parts that could not be nested at all (reported once).
        skipped: Vec<usize>,
    },
    Finished,
}

pub struct Job {
    rx: Receiver<Update>,
    cancel: Arc<AtomicBool>,
    pub finished: bool,
}

impl Job {
    /// Validate the input and start nesting. The search runs until [`Job::stop`].
    pub fn start(parts: Arc<Vec<Part>>, config: Config, ctx: egui::Context) -> Result<Job, String> {
        let inputs = deepnest_io::nest_inputs(&parts);
        let mut nester = Nester::new(&inputs, config).map_err(|e| e.to_string())?;

        let (tx, rx): (Sender<Update>, Receiver<Update>) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        std::thread::Builder::new()
            .name("nest".into())
            .spawn(move || {
                let mut skipped = nester.skipped.clone();
                let mut last_fitness: Vec<f64> = Vec::new();
                while !flag.load(Ordering::Relaxed) {
                    nester.step(&flag);
                    let fitness: Vec<f64> = nester.results().iter().map(|r| r.fitness).collect();
                    let results = if fitness != last_fitness {
                        // mirrored sheets are nested un-mirrored; flip their layouts back
                        nester.results().iter().map(|r| deepnest_io::finish_result(&parts, r.clone())).collect()
                    } else {
                        Vec::new()
                    };
                    last_fitness = fitness;
                    let update = Update::Progress {
                        generation: nester.generation(),
                        evaluated: nester.evaluated(),
                        results,
                        skipped: std::mem::take(&mut skipped),
                    };
                    if tx.send(update).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
                let _ = tx.send(Update::Finished);
                ctx.request_repaint();
            })
            .map_err(|e| e.to_string())?;

        Ok(Job { rx, cancel, finished: false })
    }

    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn drain(&mut self) -> Vec<Update> {
        self.rx.try_iter().collect()
    }
}
