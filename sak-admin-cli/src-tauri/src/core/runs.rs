//! the runs of sakadmin that have a container, a provisioning or a session: a signal, a cancel and the
//! end of the window stop them, remove their containers and, of a provisioning, its directory, which has
//! secrets. The next run removes a directory that a killed sakadmin left

use crate::core::container;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// a run going on, for `stop_runs`. It stays until its drop, so a container started after the
/// stop sees it is stopped
struct Run {
    path: PathBuf,
    runtime: String,
    container: String,
    stopped: bool,
}

static RUNS: Mutex<Vec<Run>> = Mutex::new(Vec::new());

/// registers a run of `container`; `path` is empty for a container without a directory
fn track(path: PathBuf, runtime: &str, container: &str) {
    if let Ok(mut runs) = RUNS.lock() {
        runs.push(Run {
            path,
            runtime: runtime.to_string(),
            container: container.to_string(),
            stopped: false,
        });
    }
}

/// whether `stop_runs` stopped the run of `container`: what is about to start it starts nothing,
/// what started it removes it
pub(crate) fn stopped(container: &str) -> bool {
    RUNS.lock().is_ok_and(|runs| {
        runs.iter()
            .any(|run| run.container == container && run.stopped)
    })
}

/// the directory of a run and the name of its container. Below the runtime directory of the user
/// (a tmpfs only the user reads), else below the temporary directory
pub(crate) struct RunDir {
    pub path: PathBuf,
    pub container: String,
}

impl RunDir {
    pub fn create(runtime: &str) -> Result<Self, String> {
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        remove_left_behind(&base);
        let name = format!(
            "{RUN_PREFIX}{}-{}",
            std::process::id(),
            crate::core::encoding::random_hex::<16>()?
        );
        Self::create_at(base.join(&name), runtime, name)
    }

    /// fails when anything exists at `path`, also a link of someone else; private from the start
    fn create_at(path: PathBuf, runtime: &str, name: String) -> Result<Self, String> {
        #[allow(unused_mut)]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path).map_err(|e| e.to_string())?;
        track(path.clone(), runtime, &name);
        Ok(RunDir {
            path,
            container: name,
        })
    }

    /// a new file only the user can read; the container reads it as the user
    pub fn write(&self, name: &str, content: &str) -> Result<(), String> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o400);
        }
        let mut file = options
            .open(self.path.join(name))
            .map_err(|e| e.to_string())?;
        file.write_all(content.as_bytes())
            .map_err(|e| e.to_string())
    }
}

impl Drop for RunDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
        if let Ok(mut runs) = RUNS.lock() {
            runs.retain(|run| run.path != self.path);
        }
    }
}

/// the start of the name of a run directory; the process id of its sakadmin follows
const RUN_PREFIX: &str = "sakadmin-run-";

/// how often `stop_runs` ran: a provisioning compares it with the count from before it started,
/// so a stop that came before its run was tracked stops it too
static STOPS: AtomicU64 = AtomicU64::new(0);

pub fn stops() -> u64 {
    STOPS.load(Ordering::SeqCst)
}

/// whether the run of `container` may start it: neither it was stopped nor any run since `since`
pub(crate) fn may_start(container: &str, since: u64) -> bool {
    !stopped(container) && stops() == since
}

/// how long the runtime gets to remove a container. One that does not answer until then may leave
/// it; waiting for ever would remove nothing either
const REMOVE_TIMEOUT: Duration = Duration::from_secs(10);

/// `REMOVE_TIMEOUT`, shorter for the test with a runtime that never answers only: a real one may
/// need more
fn remove_timeout() -> Duration {
    #[cfg(test)]
    if let Some(short) = *SHORT_TIMEOUT.lock().unwrap() {
        return short;
    }
    REMOVE_TIMEOUT
}

#[cfg(test)]
static SHORT_TIMEOUT: Mutex<Option<Duration>> = Mutex::new(None);

/// the removals `begin_stop` started: the containers of the ones that go on, and of the ones that
/// took too long, which are not tried again
struct Removals {
    going: Vec<String>,
    gave_up: Vec<String>,
}

static REMOVALS: Mutex<Removals> = Mutex::new(Removals {
    going: Vec::new(),
    gave_up: Vec::new(),
});

/// told when a removal ends
static REMOVED: Condvar = Condvar::new();

/// stops the runs and waits until their containers are removed, for when no `Drop` runs any more
/// (a signal, the window closes). At most about `REMOVE_TIMEOUT`, also after a `begin_stop`
pub fn stop_runs() {
    begin_stop();
    wait_for_removals();
}

/// stops the runs: each is marked and its directory, which has secrets, is gone when this returns.
/// It does not wait for the runtime, so a run that starts afterwards is never stopped by it; all
/// the containers are removed at the same time meanwhile (`wait_for_removals`). A container not
/// there yet is removed once it starts, a run not tracked yet starts none (`stops`)
pub fn begin_stop() {
    STOPS.fetch_add(1, Ordering::SeqCst);
    let runs: Vec<(PathBuf, String, String)> = RUNS
        .lock()
        .map(|mut runs| {
            runs.iter_mut()
                .map(|run| {
                    run.stopped = true;
                    (run.path.clone(), run.runtime.clone(), run.container.clone())
                })
                .collect()
        })
        .unwrap_or_default();
    for (path, ..) in &runs {
        if !path.as_os_str().is_empty() {
            let _ = std::fs::remove_dir_all(path);
        }
    }
    for (_, runtime, container) in runs {
        begin_removal(runtime, container);
    }
}

/// removes the container on a thread of its own, unless that goes on already or took too long
/// before. One that ended is done again: the container may be there only since then
fn begin_removal(runtime: String, container: String) {
    {
        let mut removals = removals();
        if removals.going.contains(&container) || removals.gave_up.contains(&container) {
            return;
        }
        removals.going.push(container.clone());
    }
    let name = container.clone();
    let started = std::thread::Builder::new().spawn(move || {
        let answered = remove_container(&runtime, &container);
        removal_ended(&container, answered);
    });
    if started.is_err() {
        removal_ended(&name, true);
    }
}

fn removal_ended(container: &str, answered: bool) {
    let mut removals = removals();
    removals.going.retain(|going| going != container);
    if !answered {
        removals.gave_up.push(container.to_string());
    }
    REMOVED.notify_all();
}

fn removals() -> MutexGuard<'static, Removals> {
    REMOVALS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// waits until the removals that go on ended, with a second for their threads to say so
pub fn wait_for_removals() {
    let limit = remove_timeout() + Duration::from_secs(1);
    let _ = REMOVED.wait_timeout_while(removals(), limit, |removals| !removals.going.is_empty());
}

/// a container without a directory of its own that `stop_runs` removes too, e.g. the one of an ssh
/// session; `untrack_container` when it is gone
pub(crate) fn track_container(runtime: &str, name: &str) {
    track(PathBuf::new(), runtime, name);
}

/// stops the one container of `name` that `track_container` registered: its run is marked
/// stopped, what is about to start it starts nothing, and it is removed
pub(crate) fn stop_container(runtime: &str, name: &str) {
    if let Ok(mut runs) = RUNS.lock() {
        runs.iter_mut()
            .filter(|run| run.container == name)
            .for_each(|run| run.stopped = true);
    }
    remove_container(runtime, name);
}

pub(crate) fn untrack_container(name: &str) {
    if let Ok(mut runs) = RUNS.lock() {
        runs.retain(|run| run.container != name);
    }
}

/// whatever state the container is in; false when the runtime did not answer in time
/// (`REMOVE_TIMEOUT`) and its command was ended
pub(crate) fn remove_container(runtime: &str, name: &str) -> bool {
    let Ok(mut child) = container::command(runtime)
        .args(["rm", "--force", name])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return true;
    };
    let deadline = Instant::now() + remove_timeout();
    while let Ok(None) = child.try_wait() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

/// stops the runs on ctrl+c, a termination or a hangup (unix), then ends the process with
/// `EXIT_STOPPED`
pub fn stop_runs_on_signal() {
    // a runtime of its own: the listener lives as long as the process
    let Ok(listener) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    std::thread::spawn(move || {
        listener.block_on(async {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{SignalKind, signal};
                let (Ok(mut terminate), Ok(mut hangup)) = (
                    signal(SignalKind::terminate()),
                    signal(SignalKind::hangup()),
                ) else {
                    return;
                };
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = terminate.recv() => {}
                    _ = hangup.recv() => {}
                }
            }
            #[cfg(not(unix))]
            if tokio::signal::ctrl_c().await.is_err() {
                return;
            }
            stop_runs();
            std::process::exit(crate::core::error::EXIT_STOPPED);
        })
    });
}

/// removes the run directories that a killed sakadmin left: the process id in their name names no
/// live process. Only on unix; elsewhere every process counts as alive
fn remove_left_behind(base: &Path) {
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(pid) = name
            .strip_prefix(RUN_PREFIX)
            .and_then(|rest| rest.split_once('-'))
            .and_then(|(pid, _)| pid.parse::<u32>().ok())
        else {
            continue;
        };
        if pid != std::process::id() && !alive(pid) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// signal 0 checks without sending anything; a process of another user answers EPERM, and lives
#[cfg(unix)]
fn alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: kill with signal 0 sends no signal and touches no memory of this process
    let answer = unsafe { libc::kill(pid, 0) };
    answer == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(unix))]
fn alive(_pid: u32) -> bool {
    true
}

#[cfg(test)]
mod tests;
