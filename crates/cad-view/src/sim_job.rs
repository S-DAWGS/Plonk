//! Shared plumbing for simulations that run on a background thread: a progress
//! bar with a plain label, a Cancel button, and reuse of the last finished
//! result when nothing in the inputs changed.

use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    mpsc::{self, Receiver, TryRecvError},
    Arc,
};
use std::time::Duration;

/// Error text a solver returns when it stopped because it was asked to.
pub(crate) const CANCELLED: &str = "Cancelled";

/// Cancel flag and progress counter shared between the panel and the solver.
#[derive(Clone)]
pub(crate) struct Control {
    cancel: Arc<AtomicBool>,
    progress: Arc<AtomicU32>,
    limit: u32,
}

impl Control {
    /// `limit` is the progress count that means "finished" (an iteration cap
    /// or 1000 for per-mille estimates).
    pub(crate) fn new(limit: u32) -> Self {
        Self {
            cancel: Arc::new(AtomicBool::new(false)),
            progress: Arc::new(AtomicU32::new(0)),
            limit: limit.max(1),
        }
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Relaxed);
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.load(Relaxed)
    }

    /// The flag the solver loop checks.
    pub(crate) fn cancel_flag(&self) -> &AtomicBool {
        &self.cancel
    }

    /// The counter the solver loop writes.
    pub(crate) fn progress_cell(&self) -> &AtomicU32 {
        &self.progress
    }

    /// Progress never goes backwards.
    pub(crate) fn report(&self, done: u32) {
        self.progress.fetch_max(done.min(self.limit), Relaxed);
    }

    /// 0 to 1.
    pub(crate) fn fraction(&self) -> f32 {
        (self.progress.load(Relaxed) as f32 / self.limit as f32).clamp(0., 1.)
    }
}

/// "Solving heat… 40 %".
pub(crate) fn label(verb: &str, fraction: f32) -> String {
    format!("{verb}… {} %", (fraction.clamp(0., 1.) * 100.).floor() as u32)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Note {
    Cancelled,
    Unchanged,
}

impl Note {
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::Cancelled => "Cancelled. Showing the previous result.",
            Self::Unchanged => "No changes since last run.",
        }
    }
}

struct Running<T> {
    control: Control,
    receiver: Receiver<Result<T, String>>,
}

impl<T> Drop for Running<T> {
    fn drop(&mut self) {
        self.control.cancel();
    }
}

/// One simulation's job, last result and the inputs that result came from.
pub(crate) struct SimRun<K, T> {
    pub(crate) result: Option<Result<T, String>>,
    key: Option<K>,
    pending_key: Option<K>,
    stale: bool,
    job: Option<Running<T>>,
    pub(crate) note: Option<Note>,
}

impl<K, T> Default for SimRun<K, T> {
    fn default() -> Self {
        Self {
            result: None,
            key: None,
            pending_key: None,
            stale: false,
            job: None,
            note: None,
        }
    }
}

impl<K: PartialEq, T: Send + 'static> SimRun<K, T> {
    pub(crate) fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// The finished result, unless the inputs have moved on since.
    pub(crate) fn fresh(&self) -> Option<&T> {
        if self.stale {
            return None;
        }
        self.result.as_ref()?.as_ref().ok()
    }

    /// Inputs changed: keep the old result on screen but call it out of date.
    pub(crate) fn mark_stale(&mut self) {
        self.stale = self.result.is_some();
        self.note = None;
    }

    /// Call when Run is pressed. False means the stored result already matches
    /// these inputs and is shown as it is.
    pub(crate) fn needs_run(&mut self, key: &K) -> bool {
        let reusable = matches!(self.result, Some(Ok(_))) && self.key.as_ref() == Some(key);
        if reusable {
            self.stale = false;
            self.note = Some(Note::Unchanged);
        }
        !reusable
    }

    /// Forget the result and stop any job (inputs changed in a way that makes
    /// the old result misleading).
    pub(crate) fn clear(&mut self) {
        self.job = None;
        self.pending_key = None;
        self.result = None;
        self.key = None;
        self.stale = false;
        self.note = None;
    }

    /// A start-up failure replaces the old result.
    pub(crate) fn fail(&mut self, message: String) {
        self.result = Some(Err(message));
        self.key = None;
        self.stale = false;
        self.note = None;
    }

    /// Start the solve on a thread. The previous result stays until it ends.
    pub(crate) fn launch(
        &mut self,
        name: &str,
        key: K,
        limit: u32,
        wake: impl Fn() + Send + 'static,
        work: impl FnOnce(&Control) -> Result<T, String> + Send + 'static,
    ) {
        let control = Control::new(limit);
        let worker = control.clone();
        let (sender, receiver) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let _ = sender.send(work(&worker));
                wake();
            });
        match spawned {
            Ok(_) => {
                self.job = Some(Running { control, receiver });
                self.pending_key = Some(key);
                self.note = None;
            }
            Err(error) => self.fail(format!("Could not start the solver. {error}")),
        }
    }

    /// Stop promptly. The previous result stays visible.
    pub(crate) fn cancel(&mut self) {
        if self.job.take().is_some() {
            self.pending_key = None;
            self.note = Some(Note::Cancelled);
        }
    }

    /// Drop a running job without a note (panel closed, scene changed).
    pub(crate) fn abandon(&mut self) {
        self.job = None;
        self.pending_key = None;
    }

    /// Collect a finished job. True when something changed.
    pub(crate) fn poll(&mut self) -> bool {
        let Some(job) = &self.job else { return false };
        let outcome = match job.receiver.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err("The solver stopped unexpectedly.".into()),
        };
        self.job = None;
        let key = self.pending_key.take();
        match outcome {
            Err(message) if message == CANCELLED => self.note = Some(Note::Cancelled),
            Err(message) => {
                self.result = Some(Err(message));
                self.key = None;
                self.stale = false;
            }
            Ok(value) => {
                self.result = Some(Ok(value));
                self.key = key;
                self.stale = false;
                self.note = None;
            }
        }
        true
    }

    /// Progress bar plus Cancel while running, otherwise the status note.
    pub(crate) fn show(&mut self, ui: &mut egui::Ui, verb: &str) {
        self.poll();
        if let Some(job) = &self.job {
            let fraction = job.control.fraction();
            ui.add(egui::ProgressBar::new(fraction).text(label(verb, fraction)));
            let cancel = ui.button("Cancel").clicked();
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            if cancel {
                self.cancel();
            }
        } else if let Some(note) = self.note {
            ui.weak(note.text());
        } else if self.stale {
            ui.weak("Out of date. Press the button to solve again.");
        }
    }

    #[cfg(test)]
    pub(crate) fn wait(&mut self) {
        let start = std::time::Instant::now();
        while self.job.is_some() {
            self.poll();
            assert!(start.elapsed() < Duration::from_secs(30), "solve hung");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// A stand-in solver: loops until done, reporting progress, checking cancel.
    fn slow(control: &Control, steps: u32) -> Result<u32, String> {
        for step in 1..=steps {
            if control.cancelled() {
                return Err(CANCELLED.into());
            }
            std::thread::sleep(Duration::from_millis(2));
            control.report(step);
        }
        Ok(steps)
    }

    fn run(sim: &mut SimRun<u32, u32>, key: u32, steps: u32) {
        sim.launch("test-solve", key, steps, || {}, move |c| slow(c, steps));
    }

    #[test]
    fn progress_rises_from_zero_to_one() {
        let control = Control::new(100);
        assert_eq!(control.fraction(), 0.);
        let mut last = 0.;
        for done in [10, 5, 40, 40, 90, 100, 500] {
            control.report(done);
            assert!(control.fraction() >= last);
            last = control.fraction();
        }
        assert_eq!(last, 1.);
        assert_eq!(label("Solving heat", 0.4), "Solving heat… 40 %");
    }

    #[test]
    fn progress_is_monotonic_while_running() {
        let mut sim = SimRun::<u32, u32>::default();
        run(&mut sim, 1, 40);
        let control = sim.job.as_ref().unwrap().control.clone();
        let mut last = 0.;
        while sim.busy() {
            let now = control.fraction();
            assert!(now >= last);
            last = now;
            sim.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(control.fraction(), 1.);
        assert_eq!(sim.fresh(), Some(&40));
    }

    #[test]
    fn cancel_stops_quickly_and_keeps_old_result() {
        let mut sim = SimRun::<u32, u32>::default();
        run(&mut sim, 1, 5);
        sim.wait();
        assert_eq!(sim.fresh(), Some(&5));
        // A solve that would take minutes if left alone.
        run(&mut sim, 2, 100_000);
        std::thread::sleep(Duration::from_millis(20));
        let flag = sim.job.as_ref().unwrap().control.clone();
        let started = Instant::now();
        sim.cancel();
        assert!(!sim.busy());
        assert_eq!(sim.note, Some(Note::Cancelled));
        assert!(matches!(sim.result, Some(Ok(5))));
        // The worker sees the flag within a few loop turns.
        assert!(flag.cancelled());
        assert!(started.elapsed() < Duration::from_millis(500));
        // The old inputs still match, so Run now reuses it.
        assert!(!sim.needs_run(&1));
    }

    #[test]
    fn cancelled_worker_result_is_not_stored() {
        let mut sim = SimRun::<u32, u32>::default();
        run(&mut sim, 1, 5);
        sim.wait();
        sim.launch("test-solve", 2, 1000, || {}, |c| {
            c.cancel();
            slow(c, 1000)
        });
        sim.wait();
        assert_eq!(sim.note, Some(Note::Cancelled));
        assert!(matches!(sim.result, Some(Ok(5))));
    }

    #[test]
    fn unchanged_inputs_reuse_and_changed_inputs_rerun() {
        let mut sim = SimRun::<u32, u32>::default();
        assert!(sim.needs_run(&7));
        run(&mut sim, 7, 3);
        sim.wait();
        assert!(!sim.needs_run(&7));
        assert_eq!(sim.note, Some(Note::Unchanged));
        assert_eq!(Note::Unchanged.text(), "No changes since last run.");
        assert!(sim.needs_run(&8));
        // Changed and then changed back: still reusable.
        sim.mark_stale();
        assert!(sim.fresh().is_none());
        assert!(!sim.needs_run(&7));
        assert_eq!(sim.fresh(), Some(&3));
        run(&mut sim, 8, 4);
        sim.wait();
        assert_eq!(sim.fresh(), Some(&4));
        assert!(!sim.needs_run(&8));
        assert!(sim.needs_run(&7));
    }

    #[test]
    fn failed_run_is_not_reused() {
        let mut sim = SimRun::<u32, u32>::default();
        sim.launch("test-solve", 1, 1, || {}, |_| Err("Bad grid.".into()));
        sim.wait();
        assert!(matches!(&sim.result, Some(Err(e)) if e == "Bad grid."));
        assert!(sim.needs_run(&1));
    }
}
