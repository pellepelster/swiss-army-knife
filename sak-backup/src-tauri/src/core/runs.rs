//! the one run that goes on: its cancel, and the lock of its repository

use crate::core::restic::Restic;
use crate::core::run::{RunError, failed};
use std::io::Read;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// the run of restic that goes on, one at a time
#[derive(Clone, Default)]
pub struct Runs(pub(super) Arc<RunState>);

impl Runs {
    /// held while a backup, a restore or a change of the snapshots goes on, restic and what comes
    /// before and after it (the password, the snapshots a plan no longer keeps): sakbackup is not
    /// restarted meanwhile
    pub fn busy(&self) -> Busy {
        self.0.busy.fetch_add(1, Ordering::SeqCst);
        Busy(self.0.clone())
    }

    /// a backup from its start to its end, what it asks the instance and the expiry included: one at
    /// a time, and what `cancel` stops (DA-32)
    pub(crate) fn begin(&self) -> Result<Run, RunError> {
        let child = self.0.child.lock().unwrap();
        if child.is_some() || self.0.starting.swap(true, Ordering::SeqCst) {
            return Err(RunError::Running);
        }
        drop(child);
        self.0.cancelled.store(false, Ordering::SeqCst);
        Ok(Run {
            runs: self.clone(),
            lock: Mutex::new(None),
        })
    }

    /// waits until nothing goes on any more (`is_running`), with what comes after restic, e.g. the
    /// password, at most `timeout`; whether nothing does
    pub fn wait(&self, timeout: Duration) -> bool {
        let started = Instant::now();
        while self.is_running() {
            if started.elapsed() >= timeout {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    }

    /// whether a backup, a restore or a change of the snapshots goes on
    pub fn is_running(&self) -> bool {
        self.0.busy.load(Ordering::SeqCst) > 0
            || self.0.starting.load(Ordering::SeqCst)
            || self.0.child.lock().is_ok_and(|child| child.is_some())
    }
}

/// a backup, a restore or a delete of a snapshot that goes on (`Runs::begin`); it is over when this
/// goes. Its repository is locked for every other sakbackup of the user (`lock`)
pub(crate) struct Run {
    pub(super) runs: Runs,
    lock: Mutex<Option<std::fs::File>>,
}

impl Run {
    pub(super) fn cancelled(&self) -> bool {
        self.runs.0.cancelled.load(Ordering::SeqCst)
    }

    /// the repository of `account` for this run only, among all sakbackups of the user: the window,
    /// a second window, the command line of a timer. Released when the run goes, also when the
    /// process ends (DA-33)
    pub(crate) fn lock(&self, account: &str) -> Result<(), RunError> {
        let dir = match cfg!(test) {
            // never among the locks of the user
            true => std::env::temp_dir().join(format!("sakbackup-test-{}", std::process::id())),
            false => sak_desktop_shared::cli::config_dir(crate::core::IDENTIFIER),
        }
        .join("locks");
        *self.lock.lock().unwrap() = Some(lock_in(&dir, account)?);
        Ok(())
    }

    /// `work` with restic, whose commands it runs with what it is given (`output`). A cancel stops
    /// the one that runs, none starts after it, and the lock it left goes; then it is `Cancelled`
    pub(crate) fn stoppable<T>(
        &self,
        restic: &Restic,
        work: impl FnOnce(&dyn Fn(&mut Command) -> Result<Output, RunError>) -> Result<T, RunError>,
    ) -> Result<T, RunError> {
        if self.cancelled() {
            return Err(RunError::Cancelled);
        }
        let done = work(&|command| self.output(command));
        if self.cancelled() {
            restic.unlock();
            return Err(RunError::Cancelled);
        }
        done
    }

    /// a command of restic in this run that `cancel` stops, e.g. forget or prune of the expiry: its
    /// output, or `Cancelled`
    pub(crate) fn output(&self, command: &mut Command) -> Result<Output, RunError> {
        if self.cancelled() {
            return Err(RunError::Cancelled);
        }
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(failed)?;
        let read = |pipe: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                if let Some(mut pipe) = pipe {
                    let _ = pipe.read_to_end(&mut bytes);
                }
                bytes
            })
        };
        let stdout = read(
            child
                .stdout
                .take()
                .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
        );
        let stderr = read(
            child
                .stderr
                .take()
                .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
        );
        let child = Arc::new(Mutex::new(child));
        *self.runs.0.child.lock().unwrap() = Some(child.clone());
        // a cancel that came while it started
        if self.cancelled() {
            let _ = child.lock().unwrap().kill();
        }
        let status = loop {
            if let Some(status) = child.lock().unwrap().try_wait().map_err(failed)? {
                break status;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        *self.runs.0.child.lock().unwrap() = None;
        let (stdout, stderr) = (
            stdout.join().unwrap_or_default(),
            stderr.join().unwrap_or_default(),
        );
        if self.cancelled() {
            return Err(RunError::Cancelled);
        }
        Ok(Output {
            status,
            stdout,
            stderr,
        })
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.runs.0.starting.store(false, Ordering::SeqCst);
        *self.runs.0.child.lock().unwrap() = None;
    }
}

/// the lock file of the repository of `account` in `dir`, held: none when another process holds it
pub(super) fn lock_in(dir: &std::path::Path, account: &str) -> Result<std::fs::File, RunError> {
    std::fs::create_dir_all(dir).map_err(failed)?;
    // the address of the repository as a name of a file
    let name: String = account
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(format!("{name}.lock")))
        .map_err(failed)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(RunError::RunningElsewhere),
        Err(std::fs::TryLockError::Error(error)) => Err(failed(error)),
    }
}

/// what `Runs::busy` hands out; the work is over when it goes
pub struct Busy(Arc<RunState>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.busy.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
pub(super) struct RunState {
    pub(super) child: Mutex<Option<Arc<Mutex<Child>>>>,
    // a backup that goes on (`Run`), from its start to its end, also while no restic runs
    pub(super) starting: AtomicBool,
    pub(super) cancelled: AtomicBool,
    // the commands that hold a `Busy`
    busy: std::sync::atomic::AtomicUsize,
}

/// stops the run that goes on, a backup, a restore or a delete of a snapshot, also before restic
/// started and during the expiry. Whether it stopped a restic. No restic starts in the run after it,
/// but it is over only when the lock of the stopped one is removed (`Runs::wait`)
pub fn cancel(runs: &Runs) -> bool {
    if runs.0.starting.load(Ordering::SeqCst) {
        runs.0.cancelled.store(true, Ordering::SeqCst);
    }
    match runs.0.child.lock().unwrap().as_ref() {
        Some(child) => child.lock().unwrap().kill().is_ok(),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sakbackup_is_busy_while_a_command_holds_it_or_a_run_starts() {
        let runs = Runs::default();
        assert!(!runs.is_running());
        let backup = runs.busy();
        let restore = runs.busy();
        assert!(runs.is_running());
        drop(backup);
        assert!(runs.is_running());
        drop(restore);
        assert!(!runs.is_running());
        runs.0.starting.store(true, Ordering::SeqCst);
        assert!(runs.is_running());
    }
}
