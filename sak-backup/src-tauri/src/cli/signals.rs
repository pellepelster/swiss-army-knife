//! Ctrl-C and the signals that end a program, while a command changes something: the run is stopped
//! as a cancel of the window stops it, so its lock and its file of the excludes go and no restic goes
//! on. A signal the program was started to ignore stays ignored (`nohup`, a job in the background,
//! sak_desktop_shared::signals)

use crate::core::restic::{self, UNLOCK_WAIT};
use crate::core::runs::{self, Runs};
use sak_desktop_shared::exit::EXIT_STOPPED;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

static STOPPED: AtomicBool = AtomicBool::new(false);

/// whether a signal stopped the command
pub(super) fn stopped() -> bool {
    STOPPED.load(Ordering::SeqCst)
}

/// a run that signals stop. The first one cancels it, the command then says what that means and
/// ends with `EXIT_STOPPED`; a second one, or the first one while nothing runs (e.g. a password is
/// typed), ends the program at once. Called in the runtime, before the run begins
pub(super) fn stoppable_run() -> Runs {
    let runs = Runs::default();
    if let Ok(mut signals) = sak_desktop_shared::signals::listen() {
        // only now: without a handler Ctrl-C would not reach restic any more
        restic::in_own_group();
        let stopping = runs.clone();
        std::thread::spawn(move || stop(&stopping, &mut signals));
    }
    runs
}

fn stop(runs: &Runs, signals: &mut UnboundedReceiver<()>) {
    if signals.blocking_recv().is_none() {
        return;
    }
    STOPPED.store(true, Ordering::SeqCst);
    if !runs.is_running() {
        std::process::exit(EXIT_STOPPED);
    }
    runs::cancel(runs);
    // the command ends by itself then; not for ever, and not when it waits for something else
    let waiting = runs.clone();
    std::thread::spawn(move || {
        waiting.wait(UNLOCK_WAIT + Duration::from_secs(5));
        std::thread::sleep(Duration::from_secs(2));
        std::process::exit(EXIT_STOPPED);
    });
    if signals.blocking_recv().is_some() {
        std::process::exit(EXIT_STOPPED);
    }
}
