//! Ctrl-C and the signals that end a program, while a command changes something: the run is stopped
//! as a cancel of the window stops it, so its lock and its file of the excludes go and no restic goes
//! on. A signal the program was started to ignore stays ignored (`nohup`, a job in the background)

use crate::core::restic::{self, UNLOCK_WAIT};
use crate::core::runs::{self, Runs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

/// the exit code of a program that Ctrl-C ended
pub(super) const EXIT_STOPPED: i32 = 130;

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
    let (sender, receiver) = channel();
    if listen(&sender) {
        // only now: without a handler Ctrl-C would not reach restic any more
        restic::in_own_group();
        let stopping = runs.clone();
        std::thread::spawn(move || stop(&stopping, &receiver));
    }
    runs
}

fn stop(runs: &Runs, signals: &Receiver<()>) {
    if signals.recv().is_err() {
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
    if signals.recv().is_ok() {
        std::process::exit(EXIT_STOPPED);
    }
}

/// sends each signal to `sender`; false when one can not be listened to
#[cfg(unix)]
fn listen(sender: &Sender<()>) -> bool {
    use tokio::signal::unix::{SignalKind, signal};
    for kind in [
        SignalKind::interrupt(),
        SignalKind::terminate(),
        SignalKind::hangup(),
    ] {
        if ignored(kind.as_raw_value()) {
            continue;
        }
        let Ok(mut signals) = signal(kind) else {
            return false;
        };
        let sender = sender.clone();
        tokio::spawn(
            async move { while signals.recv().await.is_some() && sender.send(()).is_ok() {} },
        );
    }
    true
}

#[cfg(windows)]
fn listen(sender: &Sender<()>) -> bool {
    let Ok(mut signals) = tokio::signal::windows::ctrl_c() else {
        return false;
    };
    let sender = sender.clone();
    tokio::spawn(async move { while signals.recv().await.is_some() && sender.send(()).is_ok() {} });
    true
}

/// whether the program was started to ignore the signal; a handler would undo that
#[cfg(unix)]
fn ignored(signal: libc::c_int) -> bool {
    // SAFETY: sigaction without a new action only writes the one there is into `action`, for which
    // zeros are a valid value
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        libc::sigaction(signal, std::ptr::null(), &mut action) == 0
            && action.sa_sigaction == libc::SIG_IGN
    }
}
