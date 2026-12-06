//! restic of this computer and the repositories of the instance it reaches (BACKUP-1, BACKUP-2): a
//! repository is the REST backend of the instance below the origin of the api of the session, with
//! the token of the repository as its login. The token and the password the user gives go to restic
//! in its environment, which only the user reads, never as arguments, which every user of the
//! computer sees; the paths go to its standard input, the excludes in a file only the user reads

use crate::core::api::REPOSITORIES;
use crate::core::progress::Said;
use crate::core::run::{RunError, failed};
use sak_desktop_shared::api;
use sak_desktop_shared::encoding::{lines, random_hex};
use sak_desktop_shared::process::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, set_creation_flags};
use sak_desktop_shared::session::SessionManager;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{ChildStderr, ChildStdout, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use url::Url;
use zeroize::Zeroizing;

/// restic of this computer: on the path, or where the packages of linux and macOS put it
pub(crate) fn program() -> Option<PathBuf> {
    find_program(std::env::var_os("PATH"))
}

/// restic in an absolute directory of `path` or of the packages. An empty or relative entry of the
/// path is a directory of the moment, e.g. the current one: a `./restic` there would get the token
/// and the password (BK-22)
fn find_program(path: Option<std::ffi::OsString>) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "restic.exe"
    } else {
        "restic"
    };
    path.map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|dir| dir.is_absolute())
        .chain(package_dirs())
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// where the packages of linux and macOS put restic. A build of the tests takes the ones of
/// `SAK_BACKUP_TEST_PACKAGES` instead, none when it is empty, so that a test finds no restic also
/// on a machine that has one
fn package_dirs() -> Vec<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(dirs) = std::env::var_os("SAK_BACKUP_TEST_PACKAGES") {
        return std::env::split_paths(&dirs)
            .filter(|dir| dir.is_absolute())
            .collect();
    }
    ["/usr/bin", "/usr/local/bin", "/opt/homebrew/bin"]
        .map(PathBuf::from)
        .to_vec()
}

/// the oldest restic all integration tests pass with: an older one restores no folder of a snapshot
/// (a restore where the files were on windows) and keeps fewer snapshots with the same numbers
pub(crate) const MINIMUM: &str = "0.16.0";

/// whether sakbackup works with this version, e.g. `0.18.0` or `0.17.0-dev`; also with one that is
/// not understood, e.g. of a build of one's own
pub(crate) fn is_supported(version: &str) -> bool {
    match (numbers(version), numbers(MINIMUM)) {
        (Some(found), Some(minimum)) => found >= minimum,
        _ => true,
    }
}

/// `(0, 17, 0)` of `0.17.0-dev`
fn numbers(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.split(['-', '+']).next()?.split('.');
    let mut number = || parts.next().map_or(Some(0), |part| part.parse().ok());
    Some((number()?, number()?, number()?))
}

/// restic of this computer (`program`) when sakbackup works with its version, for both faces and
/// for a run of a timer, which makes no checks at its start
pub(crate) async fn supported_program() -> Result<PathBuf, RunError> {
    let program = program().ok_or(RunError::NoRestic)?;
    let asked = program.clone();
    let version = tokio::task::spawn_blocking(move || crate::core::checks::version(&asked))
        .await
        .map_err(failed)?;
    match version {
        Ok(version) if !is_supported(&version) => Err(RunError::OldRestic { version }),
        // one that does not say it: what it is used for says what is wrong
        _ => Ok(program),
    }
}

/// the variables of restic of the user that restic still gets: they tune it, and change neither
/// what it backs up, restores or deletes nor where it connects to
const KEPT_VARIABLES: [&str; 4] = [
    "RESTIC_CACHE_DIR",
    "RESTIC_COMPRESSION",
    "RESTIC_PACK_SIZE",
    "RESTIC_READ_CONCURRENCY",
];

/// every `RESTIC_*` of `names` but `KEPT_VARIABLES` (DA-87): e.g. `RESTIC_HOST` filters the
/// snapshots, an expiry then removes nothing and a restore finds none; `RESTIC_PASSWORD_FILE` would
/// win over the password. Case is ignored, as windows does
fn removed_variables(names: impl Iterator<Item = std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    names
        .filter(|name| {
            let name = name.to_string_lossy().to_ascii_uppercase();
            name.starts_with("RESTIC_") && !KEPT_VARIABLES.contains(&name.as_str())
        })
        .collect()
}

/// how often restic tells its progress, a second
const PROGRESS_FPS: &str = "4";

/// whether restic starts in a process group of its own
static OWN_GROUP: AtomicBool = AtomicBool::new(false);

/// from now on Ctrl-C in the terminal goes to sakbackup only, which stops restic itself: else restic
/// ends first and leaves its lock before sakbackup knows why (DA-62). For a program that handles
/// the signals; without that, restic would go on after it
pub fn in_own_group() {
    OWN_GROUP.store(true, Ordering::SeqCst);
}

/// the pattern of `--include` for exactly `name` in the folder that is restored, and what is in it.
/// A character that is a pattern is a class of its own, which works on windows too: there a
/// backslash escapes nothing, and is in no name
pub(crate) fn only_name(name: &str) -> String {
    let mut pattern = String::from("/");
    for c in name.chars() {
        match c {
            '*' | '?' | '[' => pattern.extend(['[', c, ']']),
            '\\' => pattern.push_str("\\\\"),
            c => pattern.push(c),
        }
    }
    pattern
}

/// the creation flags of restic on windows. The console program (`console`) has its terminal, and
/// Ctrl-C in it ends restic too when it is in no group of its own; any other one has none, and restic
/// would open a window
pub(crate) fn creation_flags(own_group: bool, console: bool) -> u32 {
    let group = if own_group {
        CREATE_NEW_PROCESS_GROUP
    } else {
        0
    };
    let window = if console { 0 } else { CREATE_NO_WINDOW };
    group | window
}

/// runs a command of restic that no cancel stops
pub(crate) fn uncancelled(command: &mut Command) -> Result<Output, RunError> {
    command.output().map_err(failed)
}

/// gets each line of the standard error of a command first: the ones it takes are not in the
/// output (`read_all`)
pub(crate) type Take<'a> = &'a mut (dyn FnMut(&str) -> bool + Send);

/// runs a command with what `take` leaves of its standard error, e.g. a restore (`Restic::restore`)
pub(crate) type RunTaking<'a> = &'a dyn Fn(&mut Command, Take) -> Result<Output, RunError>;

/// `uncancelled` with what `take` leaves of the standard error
#[cfg(test)]
pub(crate) fn uncancelled_taking(command: &mut Command, take: Take) -> Result<Output, RunError> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    read_all(stdout, stderr, take, || child.wait().map_err(failed))
}

/// the output of a started command until `wait` gives its end: all of its standard output, of its
/// standard error the lines `take` does not take, the first and the last ones (`Said`). Neither
/// grows with what restic says of each file (BK-14)
pub(crate) fn read_all(
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    take: Take,
    wait: impl FnOnce() -> Result<std::process::ExitStatus, RunError>,
) -> Result<Output, RunError> {
    std::thread::scope(|scope| {
        let stdout = scope.spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = stdout {
                let _ = std::io::Read::read_to_end(&mut pipe, &mut bytes);
            }
            bytes
        });
        let stderr = scope.spawn(move || {
            let mut said = Said::default();
            for line in stderr.into_iter().flat_map(lines) {
                if !take(&line) {
                    said.push(line);
                }
            }
            said.text()
        });
        let status = wait();
        let stdout = stdout.join().unwrap_or_default();
        let stderr = stderr.join().unwrap_or_default();
        Ok(Output {
            status: status?,
            stdout,
            stderr: stderr.into_bytes(),
        })
    })
}

/// how long the removal of the lock of a stopped restic may take (`Restic::unlock`)
pub(crate) const UNLOCK_WAIT: Duration = Duration::from_secs(15);

/// restic with a repository and its password
pub(crate) struct Restic<'a> {
    pub program: &'a Path,
    /// what restic takes as the repository, with its login
    pub repository: &'a str,
    pub password: &'a str,
}

/// the variables the command line takes a session from (`cli`); no program sakbackup starts gets
/// them, restic and what it starts need no session of SAK (SEC-44)
pub const ADDRESS_VARIABLE: &str = "SAK_BACKUP_ADDRESS";
pub const SESSION_VARIABLE: &str = "SAK_BACKUP_SESSION_TOKEN";

/// a program without the session of the command line in its environment (SEC-44)
pub fn without_session(mut command: Command) -> Command {
    command
        .env_remove(ADDRESS_VARIABLE)
        .env_remove(SESSION_VARIABLE);
    command
}

/// the token of the repository as restic could print it, hidden in all that it says (DA-9): as it is
/// in the address, and without the encoding of one. No Debug, it holds the token
#[derive(Clone)]
pub(crate) struct Hidden(Vec<Zeroizing<String>>);

impl Hidden {
    fn of(repository: &str) -> Hidden {
        let address = repository.strip_prefix("rest:").unwrap_or(repository);
        let url = Url::parse(address).ok();
        let Some(token) = url.as_ref().and_then(|url| url.password()) else {
            // e.g. a folder
            return Hidden(Vec::new());
        };
        // a + is one, it is no space as in a form
        let form = Zeroizing::new(format!("token={}", token.replace('+', "%2B")));
        let plain = url::form_urlencoded::parse(form.as_bytes()).next();
        let mut forms = vec![Zeroizing::new(token.to_string())];
        forms.extend(plain.map(|(_, plain)| Zeroizing::new(plain.into_owned())));
        forms.retain(|form| !form.is_empty());
        Hidden(forms)
    }

    pub fn hide(&self, said: &str) -> String {
        self.0.iter().fold(said.to_string(), |said, token| {
            said.replace(token.as_str(), "***")
        })
    }
}

impl Restic<'_> {
    /// what hides the token of the repository, for what is read line by line
    pub fn hidden(&self) -> Hidden {
        Hidden::of(self.repository)
    }

    /// what restic wrote, as text without the token of the repository: the one way to read it
    pub fn said(&self, output: &[u8]) -> String {
        self.hidden().hide(&String::from_utf8_lossy(output))
    }

    /// restic with the repository and the password in its environment, and none of the other ways
    /// to give them, which would win over them; without the session of the command line
    pub fn command(&self) -> Command {
        let mut command = without_session(Command::new(self.program));
        for variable in removed_variables(std::env::vars_os().map(|(name, _)| name)) {
            command.env_remove(variable);
        }
        command
            .env("RESTIC_REPOSITORY", self.repository)
            .env("RESTIC_PASSWORD", self.password)
            // restic tells its progress up to 60 times a second, a run passes on one a second
            // (`Pace`); more than one a second, so that one is ready each time
            .env("RESTIC_PROGRESS_FPS", PROGRESS_FPS)
            .stdin(Stdio::null());
        let own_group = OWN_GROUP.load(Ordering::SeqCst);
        #[cfg(unix)]
        if own_group {
            std::os::unix::process::CommandExt::process_group(&mut command, 0);
        }
        let console = cfg!(feature = "console");
        set_creation_flags(&mut command, creation_flags(own_group, console));
        command
    }

    /// creates the repository with the password
    pub fn init(&self) -> Result<(), RunError> {
        let output = self.command().arg("init").output().map_err(failed)?;
        if output.status.success() {
            Ok(())
        } else {
            Err(error_of(&self.said(&output.stderr)))
        }
    }

    /// whether the repository takes the password; changes nothing, not even a lock. `output` runs the
    /// command, e.g. so that a cancel stops it
    pub fn check(
        &self,
        output: impl FnOnce(&mut Command) -> Result<Output, RunError>,
    ) -> Result<(), RunError> {
        let output = output(self.command().args(["cat", "config", "--no-lock"]))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(error_of(&self.said(&output.stderr)))
        }
    }

    /// removes the lock of a restic that was stopped (DA-62). restic does not do it itself, not even
    /// for SIGINT (0.16.4), and without it nothing can be removed from the repository any more. Only
    /// once that restic is waited for: a lock counts as in use while its process is there. The locks
    /// in use stay, so never with `--remove-all`. At most `UNLOCK_WAIT`, e.g. without a network; a
    /// lock that stays is said by what it stops (`RunError::Locked`)
    pub fn unlock(&self) {
        let unlock = self
            .command()
            .arg("unlock")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut unlock) = unlock else { return };
        let started = Instant::now();
        while matches!(unlock.try_wait(), Ok(None)) {
            if started.elapsed() >= UNLOCK_WAIT {
                let _ = unlock.kill();
                let _ = unlock.wait();
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// restores the snapshot below `target`; restic writes every path below it as the snapshot has
    /// it, so `/` puts them back where they were. The files it could not write, each with why, e.g.
    /// a read-only one it would overwrite; it restored the others
    /// With `folder` only what is below this folder of the root of the snapshot, without the folder
    /// itself, and with `only` (`only_name`) only these of it. restic says nothing when `only` names
    /// nothing that is there. `run` runs the command, so that a cancel stops it
    pub fn restore(
        &self,
        snapshot: &str,
        folder: Option<&str>,
        only: &[String],
        target: &Path,
        run: RunTaking,
    ) -> Result<Skipped, RunError> {
        let from = match folder {
            Some(folder) => format!("{snapshot}:/{folder}"),
            None => snapshot.to_string(),
        };
        self.unlocked(|| {
            let mut command = self.command();
            command.args(["restore", &from, "--target"]).arg(target);
            for only in only {
                command.args(["--include", only]);
            }
            let (hidden, mut skipped) = (self.hidden(), Skipped::default());
            let output = run(&mut command, &mut |line| {
                let file = skipped_file(line);
                if let Some(file) = file {
                    skipped.push(hidden.hide(file));
                }
                file.is_some()
            })?;
            let stderr = self.said(&output.stderr);
            // restic ends with "There were <n> errors" when it skipped files
            if output.status.success() || (!skipped.is_empty() && stderr.contains("There were")) {
                return Ok(skipped);
            }
            if stderr.contains("no snapshot found") || stderr.contains("no matching ID found") {
                return Err(RunError::NoSnapshot);
            }
            Err(error_of(&stderr))
        })
    }

    /// `attempt`, and once more after `unlock` when restic found the repository locked by a lock
    /// older than `LEFT_LOCK_AGE`: the one a killed restic left, e.g. after a shutdown or a power cut
    /// (DA-83). A younger one stays and is said: restic takes the lock of a process of the same host
    /// name that is not running here for one left, also when it runs on another computer of that
    /// name (BK-12), and that one may prune while this one backs up
    pub fn unlocked<T>(
        &self,
        mut attempt: impl FnMut() -> Result<T, RunError>,
    ) -> Result<T, RunError> {
        match attempt() {
            Err(RunError::Locked { age: Some(age), .. }) if age >= LEFT_LOCK_AGE => {
                self.unlock();
                attempt()
            }
            done => done,
        }
    }
}

/// the files a run skipped, each with why: the first `SHOWN`, then only how many more (BK-14)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Skipped {
    pub first: Vec<String>,
    pub more: usize,
}

impl Skipped {
    /// as many as the window lists (ui/run.js: MAX_SKIPPED)
    pub const SHOWN: usize = 1000;

    pub fn push(&mut self, file: String) {
        match self.first.len() < Self::SHOWN {
            true => self.first.push(file),
            false => self.more += 1,
        }
    }

    pub fn extend(&mut self, other: Skipped) {
        for file in other.first {
            self.push(file);
        }
        self.more += other.more;
    }

    pub fn count(&self) -> usize {
        self.first.len() + self.more
    }

    pub fn is_empty(&self) -> bool {
        self.count() == 0
    }
}

/// the backup plan a run of restic is for: its snapshots have its tag, so a run and a restore
/// never take the snapshots of another plan, whatever paths or host name they share (BACKUP-8)
pub(crate) struct Plan<'a> {
    pub id: u64,
    pub host: &'a str,
    pub paths: &'a [String],
    /// what a run leaves out
    pub excludes: &'a crate::core::excludes::Excludes,
}

impl Plan<'_> {
    /// the tag of the snapshots of the plan
    pub fn tag(&self) -> String {
        format!("{PLAN_TAG}{}", self.id)
    }
}

/// the tag of every snapshot sakbackup makes, next to the one of its plan: it tells them from the
/// ones made by hand (`restic snapshots --tag sak`). Those made before this tag have the one of the
/// plan only
pub(crate) const SAK_TAG: &str = "sak";

/// what the tag of the snapshots of a backup plan starts with, its id follows
pub(crate) const PLAN_TAG: &str = "sak-plan-";

/// the file a restore skipped, with why, of a line of its standard error
fn skipped_file(line: &str) -> Option<&str> {
    line.strip_prefix("ignoring error for ")
}

/// how many of the last, daily, weekly, monthly and yearly snapshots of a backup plan a run keeps;
/// none keeps them all (BACKUP-8)
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keep {
    pub last: Option<u64>,
    pub daily: Option<u64>,
    pub weekly: Option<u64>,
    pub monthly: Option<u64>,
    pub yearly: Option<u64>,
}

impl Keep {
    /// the setting of a backup plan of the api
    pub fn of(plan: &serde_json::Value) -> Keep {
        let number = |name: &str| plan[name].as_u64();
        Keep {
            last: number("keepLast"),
            daily: number("keepDaily"),
            weekly: number("keepWeekly"),
            monthly: number("keepMonthly"),
            yearly: number("keepYearly"),
        }
    }

    /// the options of `restic forget`; none when every snapshot stays
    pub fn options(&self) -> Vec<String> {
        [
            ("--keep-last", self.last),
            ("--keep-daily", self.daily),
            ("--keep-weekly", self.weekly),
            ("--keep-monthly", self.monthly),
            ("--keep-yearly", self.yearly),
        ]
        .into_iter()
        .filter_map(|(option, count)| count.map(|count| format!("{option}={count}")))
        .collect()
    }
}

impl Restic<'_> {
    /// removes the snapshots of the plan `keep` no longer keeps, then the data no snapshot needs;
    /// how many snapshots it removed. Only snapshots with the tag of the plan are looked at, as one
    /// group whatever paths and other tags they have (`--group-by ""`: grouped by their tags, the
    /// ones from before `SAK_TAG` would be a group of their own, which keeps its newest for ever):
    /// those of other plans, of other computers and the ones without a tag stay
    /// `run` runs each command and gives its output, e.g. one that a cancel stops (`run::Run`)
    pub fn expire(
        &self,
        plan: &Plan,
        keep: &Keep,
        run: &dyn Fn(&mut Command) -> Result<Output, RunError>,
    ) -> Result<usize, RunError> {
        let options = keep.options();
        if options.is_empty() {
            return Ok(0);
        }
        let succeeded = |command: &mut Command| {
            self.unlocked(|| {
                let output = run(command)?;
                match output.status.success() {
                    true => Ok(output),
                    false => Err(error_of(&self.said(&output.stderr))),
                }
            })
        };
        let output = succeeded(
            self.command()
                .args(["forget", "--json", "--group-by", "", "--tag"])
                .arg(plan.tag())
                .args(&options),
        )?;
        let removed = removed(&self.said(&output.stdout));
        if removed > 0 {
            succeeded(self.command().arg("prune"))?;
        }
        Ok(removed)
    }
}

/// how many snapshots `restic forget --json` removed, of all its groups
fn removed(json: &str) -> usize {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|groups| {
            groups.as_array().map(|groups| {
                groups
                    .iter()
                    .filter_map(|group| group["remove"].as_array())
                    .map(Vec::len)
                    .sum()
            })
        })
        .unwrap_or(0)
}

/// whether the repository takes a password (`Restic::check`); `output` runs the command
pub(crate) fn check(
    program: PathBuf,
    repository: String,
    output: impl Fn(&mut Command) -> Result<Output, RunError> + Send + Sync + 'static,
) -> crate::core::passwords::Check {
    std::sync::Arc::new(move |password| {
        Restic {
            program: &program,
            repository: &repository,
            password,
        }
        .check(&output)
    })
}

/// what restic wrote to its standard error as text: since 0.18 a command with `--json` gives its
/// last error as json too (`exit_error`). What it says of a file (`unread`) is not why it ended
fn text_of(stderr: &str) -> String {
    let mut text = String::new();
    for line in stderr.lines() {
        match serde_json::from_str::<serde_json::Value>(line) {
            Ok(json) if json["message_type"] == "exit_error" => {
                text.push_str(json["message"].as_str().unwrap_or_default());
            }
            Ok(json) if json["message_type"] == "error" => continue,
            _ => text.push_str(line),
        }
        text.push('\n');
    }
    text
}

/// what a line of the standard error of `restic backup --json` says that it left out: a path that is
/// not there (as text), or a file or a folder it could not read (as json). Each is said once: what
/// the scan before the backup could not read, the backup can not read either
pub(crate) fn unread(line: &str) -> Option<String> {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(line) else {
        let left_out = line.ends_with(", skipping") || line.starts_with("error:");
        return left_out.then(|| line.to_string());
    };
    if json["message_type"] != "error" || json["during"] == "scan" {
        return None;
    }
    let path = json["item"].as_str().unwrap_or_default();
    // none before 0.17
    let reason = json["error"]["message"].as_str().unwrap_or_default();
    Some(match (path.is_empty(), reason.is_empty()) {
        (_, true) => rust_i18n::t!("common.run.not_read", path = path).to_string(),
        (false, false) if !reason.contains(path) => format!("{path}: {reason}"),
        _ => reason.to_string(),
    })
}

/// the warning of a backup that could not read everything (exit code 3), as restic says it
pub(crate) fn warning_of(stderr: &str) -> String {
    let text = text_of(stderr);
    let warning = text.lines().rev().find(|line| !line.trim().is_empty());
    warning.unwrap_or("restic: exit code 3").to_string()
}

/// the error restic gave, from what it wrote to its standard error
pub(crate) fn error_of(stderr: &str) -> RunError {
    let stderr = &text_of(stderr);
    // only what restic itself says of the password: a path it names may hold the words too
    if stderr
        .lines()
        .any(|line| line.starts_with("Fatal: wrong password"))
    {
        return RunError::WrongPassword;
    }
    if let Some(by) = stderr.lines().find_map(locked_by) {
        let age = stderr.lines().find_map(lock_age);
        return RunError::Locked { by, age };
    }
    // a crash of restic ends with the stack trace of go, whose last line is a file of its runtime:
    // the reason is before it, else the line of the panic (DA-87)
    let (before, trace) = match stderr.lines().position(starts_trace) {
        Some(at) => (
            stderr.lines().take(at).collect::<Vec<_>>(),
            stderr.lines().nth(at),
        ),
        None => (stderr.lines().collect(), None),
    };
    // a hint may follow the reason
    let lines = || before.iter().rev().map(|line| line.trim());
    let reason = lines()
        .find(|line| line.starts_with("Fatal: ") || line.starts_with("unable to "))
        .or_else(|| lines().find(|line| !line.is_empty()))
        .or(trace.map(str::trim))
        .unwrap_or("restic failed");
    failed(reason.trim_start_matches("Fatal: "))
}

/// whether the line starts the report of a crash of go: `panic: …`, `fatal error: …` or the
/// first goroutine
fn starts_trace(line: &str) -> bool {
    line.starts_with("panic: ")
        || line.starts_with("fatal error: ")
        || (line.starts_with("goroutine ") && line.trim_end().ends_with(':'))
}

/// the age of a lock from which on nobody uses it: restic renews a lock in use every 5 minutes, the
/// rest is room for clocks that differ between computers
pub(crate) const LEFT_LOCK_AGE: Duration = Duration::from_secs(15 * 60);

/// since when the lock restic could not get was made or renewed, from the line that says so:
/// `lock was created at 2026-11-30 13:01:00 (1h2m3.5s ago)`, a duration as go writes it
fn lock_age(line: &str) -> Option<Duration> {
    let rest = line.trim().strip_prefix("lock was created at ")?;
    let duration = rest.rsplit_once('(')?.1.strip_suffix(" ago)")?;
    go_duration(duration)
}

/// a duration as go writes it, e.g. `1h2m3.048590414s`, `490ms` or `0s`
pub(crate) fn go_duration(text: &str) -> Option<Duration> {
    let mut total = 0f64;
    let mut rest = text;
    while !rest.is_empty() {
        let number_end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
        let number: f64 = rest[..number_end].parse().ok()?;
        rest = &rest[number_end..];
        let unit_end = rest
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(rest.len());
        let seconds = match &rest[..unit_end] {
            "h" => 3600.0,
            "m" => 60.0,
            "s" => 1.0,
            "ms" => 1e-3,
            "us" | "µs" => 1e-6,
            "ns" => 1e-9,
            _ => return None,
        };
        total += number * seconds;
        rest = &rest[unit_end..];
    }
    Some(Duration::from_secs_f64(total))
}

/// the process that has the lock restic could not get, `PID 7 on laptop`, from the line that says
/// so; none of another line, e.g. one with a path that holds the words
fn locked_by(line: &str) -> Option<String> {
    let line = line.trim_start_matches("Fatal: ");
    let (lock, by) = line.split_once("repository is already locked")?;
    if !lock.starts_with("unable to create lock") {
        return None;
    }
    let by = by.trim_start().trim_start_matches("exclusively ");
    let by = by.strip_prefix("by ").unwrap_or("restic");
    // without the user, `by anna (UID 1000, GID 1000)`
    Some(by.split(" by ").next().unwrap_or(by).trim().to_string())
}

/// a repository of the user as restic reaches it
pub(crate) struct Access {
    pub id: u64,
    /// its REST backend, without a login
    pub base: Url,
    pub token: String,
}

impl Access {
    /// what the kept password of the repository is named by: the address of its REST backend
    pub fn account(&self) -> String {
        self.base.to_string()
    }

    /// what restic takes as the repository: the REST backend with the token as the password of the
    /// user named like the repository (BACKUP-2)
    pub fn url(&self) -> String {
        let mut url = self.base.clone();
        let _ = url.set_username(&self.id.to_string());
        let _ = url.set_password(Some(&self.token));
        format!("rest:{url}")
    }

    /// whether the repository has its config, so restic initialized it
    pub async fn initialized(&self) -> Result<bool, RunError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(failed)?;
        let response = client
            .head(self.base.join("config").map_err(failed)?)
            .basic_auth(self.id, Some(&self.token))
            .send()
            .await
            .map_err(|error| {
                failed(sak_desktop_shared::errors::with_causes(
                    &error.without_url(),
                ))
            })?;
        match response.status() {
            reqwest::StatusCode::OK => Ok(true),
            reqwest::StatusCode::NOT_FOUND => Ok(false),
            status => Err(failed(status)),
        }
    }
}

/// the repository `id` of the user, with its token from the api
pub(crate) async fn access(sessions: &SessionManager, id: u64) -> Result<Access, RunError> {
    let token = api::call(
        sessions,
        reqwest::Method::GET,
        &format!("{REPOSITORIES}/{id}/token"),
        None,
    )
    .await?;
    let token = token["token"]
        .as_str()
        .filter(|token| !token.is_empty())
        .ok_or_else(|| failed("the SAK instance answered no token of the repository"))?;
    Ok(Access {
        id,
        base: base(sessions, id)?,
        token: token.to_string(),
    })
}

/// the REST backend of the repository `id`, below the api of the session
pub(crate) fn base(sessions: &SessionManager, id: u64) -> Result<Url, RunError> {
    rest_base(&sessions.session_api().unwrap_or_default(), id).ok_or_else(|| failed("no api"))
}

/// the REST backend of a repository: below the origin of the api (SERVER-7)
fn rest_base(api: &str, repository: u64) -> Option<Url> {
    let api = Url::parse(api).ok()?;
    api.join(&format!("/restic/{repository}/")).ok()
}

/// lines in a file only the user reads; it goes when it is dropped
pub(crate) struct PrivateFile(PathBuf);

impl PrivateFile {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for PrivateFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// gives `paths` to restic, one a line (`--files-from-verbatim -`), on a thread: restic may not read
/// them all before it writes. The end of the input is the end of the list, so one that was not
/// given as a whole must fail the run: its snapshot would miss the rest, and the expiry could then
/// remove the last ones that have it
pub(crate) fn give_paths(
    mut stdin: impl Write + Send + 'static,
    paths: &[String],
) -> std::thread::JoinHandle<std::io::Result<()>> {
    let mut lines = String::new();
    for path in paths {
        lines.push_str(path);
        lines.push('\n');
    }
    std::thread::spawn(move || {
        stdin.write_all(lines.as_bytes())?;
        stdin.flush()
    })
}

/// the excludes of a plan as the file restic reads them from, only the user reads it, restic takes
/// them from no standard input; none without a pattern
pub(crate) fn exclude_file(
    excludes: &crate::core::excludes::Excludes,
) -> std::io::Result<Option<PrivateFile>> {
    if excludes.lines().is_empty() {
        return Ok(None);
    }
    let lines: Vec<String> = excludes.patterns.lines().map(String::from).collect();
    private_file("excludes", &lines).map(Some)
}

/// lines in a file of the temporary folder only the user reads; it goes when it is dropped
fn private_file(kind: &str, lines: &[String]) -> std::io::Result<PrivateFile> {
    let name = random_hex::<16>().map_err(std::io::Error::other)?;
    let path = std::env::temp_dir().join(format!("sak-backup-{name}.{kind}"));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path)?;
    let files = PrivateFile(path);
    for line in lines {
        writeln!(file, "{line}")?;
    }
    file.sync_all()?;
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restic_gets_no_session_of_the_command_line() {
        let restic = Restic {
            program: Path::new("restic"),
            repository: "rest:https://7:t@api.example.org/restic/7/",
            password: "t",
        };
        let command = restic.command();
        let removed: Vec<_> = command
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect();
        for variable in [ADDRESS_VARIABLE, SESSION_VARIABLE] {
            assert!(
                removed.iter().any(|name| name == variable),
                "{variable} is passed on"
            );
        }
    }

    #[test]
    fn restic_gets_no_variable_of_restic_of_the_user_but_those_that_tune_it() {
        let names = [
            "RESTIC_HOST",
            "RESTIC_PASSWORD_FILE",
            "RESTIC_REPOSITORY_FILE",
            "RESTIC_PASSWORD_COMMAND",
            "RESTIC_REST_USERNAME",
            "restic_cacert",
            "RESTIC_CACHE_DIR",
            "RESTIC_COMPRESSION",
            "RESTIC_PACK_SIZE",
            "RESTIC_READ_CONCURRENCY",
            "HOME",
            "HTTPS_PROXY",
        ];
        let removed = removed_variables(names.iter().map(std::ffi::OsString::from));
        assert_eq!(
            removed,
            [
                "RESTIC_HOST",
                "RESTIC_PASSWORD_FILE",
                "RESTIC_REPOSITORY_FILE",
                "RESTIC_PASSWORD_COMMAND",
                "RESTIC_REST_USERNAME",
                "restic_cacert",
            ]
        );
    }

    #[test]
    fn restic_tells_its_progress_a_few_times_a_second() {
        let restic = Restic {
            program: Path::new("restic"),
            repository: "rest:https://7:t@api.example.org/restic/7/",
            password: "t",
        };
        let command = restic.command();
        let fps = command
            .get_envs()
            .find(|(name, _)| *name == "RESTIC_PROGRESS_FPS")
            .and_then(|(_, value)| value);
        assert_eq!(fps, Some(std::ffi::OsStr::new(PROGRESS_FPS)));
    }

    // the relative path is built for unix, a path of windows has a drive of its own
    #[cfg(unix)]
    #[test]
    fn restic_is_found_in_an_absolute_directory_of_the_path_only() {
        let name = "restic";
        let dir = std::env::temp_dir().join(format!("sakbackup-path-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join(name);
        std::fs::write(&program, "").unwrap();
        // the same directory, relative to the current one
        let current = std::env::current_dir().unwrap();
        let up = current.components().count() - 1;
        let relative: PathBuf =
            std::iter::repeat_n(std::path::Component::ParentDir.as_os_str(), up)
                .chain(dir.components().skip(1).map(|part| part.as_os_str()))
                .collect();
        assert!(relative.is_relative() && current.join(&relative).join(name).is_file());

        let found = find_program(Some(std::env::join_paths([&dir]).unwrap()));
        let relative_found = find_program(Some(std::env::join_paths([&relative]).unwrap()));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, Some(program));
        // at most the one of a package
        assert!(
            relative_found
                .as_deref()
                .is_none_or(|found| found.is_absolute() && !found.starts_with(&dir)),
            "{relative_found:?}"
        );
    }

    #[test]
    fn restic_has_no_window_and_still_its_group_on_windows() {
        for (own_group, console, flags) in [
            (false, false, 0x0800_0000),
            (true, false, 0x0800_0200),
            (false, true, 0),
            (true, true, 0x200),
        ] {
            assert_eq!(creation_flags(own_group, console), flags);
        }
    }

    #[test]
    fn the_token_is_hidden_as_it_is_and_in_an_address() {
        let hidden = Hidden::of("rest:https://7:a%2Fb+c%26@api.example.org/restic/7/");
        assert_eq!(
            hidden.hide("at https://7:a%2Fb+c%26@api.example.org: a/b+c& is refused"),
            "at https://7:***@api.example.org: *** is refused"
        );
        for none in [
            "/home/anna/repository",
            "rest:https://api.example.org/",
            "rest:https://7:@x/",
        ] {
            assert_eq!(Hidden::of(none).hide("as it is"), "as it is", "{none}");
        }
    }

    /// a restic that says the token in all it writes, also as json: nothing that sakbackup shows or
    /// hands on has it, whatever the command
    #[cfg(unix)]
    #[test]
    fn no_command_of_restic_tells_the_token() {
        use crate::core::run::{RunEvent, run_restic};
        use crate::core::runs::Runs;
        use std::os::unix::fs::PermissionsExt;
        use std::sync::{Arc, Mutex};
        const TOKEN: &str = "s3cret-Token_1";
        let work = std::env::temp_dir().join(format!("sak-hidden-{}", std::process::id()));
        std::fs::create_dir_all(&work).unwrap();
        let program = work.join("restic");
        let script = r#"#!/bin/sh
cat >/dev/null
address="$RESTIC_REPOSITORY"
echo "{\"message_type\":\"status\",\"percent_done\":0.5,\"current_files\":[\"$address\"]}"
echo "{\"message_type\":\"error\",\"error\":{\"message\":\"unread $address\"},\"item\":\"/a\"}" >&2
echo "error: $address, skipping" >&2
echo "{\"message_type\":\"exit_error\",\"message\":\"Fatal: json $address\"}" >&2
echo "Fatal: cannot open $address" >&2
exit 1
"#;
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let repository = format!("rest:https://7:{TOKEN}@api.example.org/restic/7/");
        let restic = Restic {
            program: &program,
            repository: &repository,
            password: "x",
        };
        let paths = ["/a".to_string()];
        let plan = Plan {
            id: 7,
            host: "laptop",
            paths: &paths,
            excludes: &crate::core::excludes::NO_EXCLUDES,
        };
        let keep = Keep {
            last: Some(1),
            ..Keep::default()
        };
        let events = Arc::new(Mutex::new(Vec::new()));
        let seen = events.clone();
        let backup = run_restic(&Runs::default(), &restic, &plan, false, move |event| {
            seen.lock().unwrap().push(event)
        });
        let mut said = vec![
            format!("backup {:?}", backup.unwrap_err()),
            format!("init {:?}", restic.init().unwrap_err()),
            format!("check {:?}", restic.check(uncancelled).unwrap_err()),
            format!(
                "restore {:?}",
                restic
                    .restore("f7dfa4f1", None, &[], &work, &uncancelled_taking)
                    .unwrap_err()
            ),
            format!(
                "expire {:?}",
                restic.expire(&plan, &keep, &uncancelled).unwrap_err()
            ),
            format!(
                "list {:?}",
                crate::core::snapshots::list(&restic, &uncancelled).unwrap_err()
            ),
        ];
        let events = events.lock().unwrap();
        let is_progress = |event: &RunEvent| matches!(event, RunEvent::Progress { .. });
        assert!(events.iter().any(is_progress), "{events:?}");
        assert!(events.len() >= 3, "{events:?}");
        said.extend(events.iter().map(|event| format!("{event:?}")));
        for line in &said {
            assert!(!line.contains(TOKEN), "{line}");
            assert!(line.contains("***"), "says nothing of the address: {line}");
        }
        std::fs::remove_dir_all(&work).unwrap();
    }

    #[test]
    fn the_repository_is_below_the_origin_of_the_api_with_the_token_as_its_password() {
        let base = rest_base("https://api.example.org/v1/", 7).unwrap();
        assert_eq!(base.as_str(), "https://api.example.org/restic/7/");
        let access = Access {
            id: 7,
            base,
            token: "tok-en_1".to_string(),
        };
        assert_eq!(
            access.url(),
            "rest:https://7:tok-en_1@api.example.org/restic/7/"
        );
        assert_eq!(access.account(), "https://api.example.org/restic/7/");
        // local:run: the dev server hands /restic on to the backend
        assert_eq!(
            rest_base("http://localhost:4200/api/v1/", 3)
                .unwrap()
                .as_str(),
            "http://localhost:4200/restic/3/"
        );
    }

    #[test]
    fn the_files_a_restore_skipped_are_read() {
        let stderr = "restoring <Snapshot 47159aa1 of [/home/anna/x] by anna@h> to /\n\
            ignoring error for /home/anna/x/.git/objects/ab/cd: open /home/anna/x/.git/objects/ab/cd: permission denied\n\
            Summary: Restored 10 files/dirs (4 B) in 0:00\nFatal: There were 1 errors\n";
        let skipped: Vec<&str> = stderr.lines().filter_map(skipped_file).collect();
        assert_eq!(
            skipped,
            [
                "/home/anna/x/.git/objects/ab/cd: open /home/anna/x/.git/objects/ab/cd: permission denied"
            ]
        );
        assert_eq!(skipped_file("Fatal: wrong password"), None);
    }

    #[test]
    fn a_keep_setting_is_read_from_the_plan_and_given_to_restic() {
        let plan = serde_json::json!({ "keepDaily": 7, "keepMonthly": 12, "keepLast": null });
        let keep = Keep::of(&plan);
        assert_eq!(keep.options(), ["--keep-daily=7", "--keep-monthly=12"]);
        assert!(Keep::of(&serde_json::json!({})).options().is_empty());
        assert_eq!(
            removed(
                r#"[{"host":"h","keep":[{}],"remove":[{},{}]},{"remove":null},{"remove":[{}]}]"#
            ),
            3
        );
        assert_eq!(removed("not json"), 0);
    }

    #[test]
    fn the_age_of_a_lock_is_read_as_go_writes_it() {
        let line = |age: &str| format!("lock was created at 2026-11-30 13:01:00 ({age} ago)");
        for (age, seconds) in [
            ("490ms", 0.49),
            ("3.048590414s", 3.048590414),
            ("2m3.5s", 123.5),
            ("1h2m0s", 3720.0),
            ("0s", 0.0),
        ] {
            let read = lock_age(&line(age)).unwrap();
            assert!(
                (read.as_secs_f64() - seconds).abs() < 1e-6,
                "{age}: {read:?}"
            );
        }
        assert_eq!(lock_age("lock was created at 2026-11-30 13:01:00"), None);
        assert_eq!(lock_age(&line("soon")), None);
        assert_eq!(lock_age("storage ID c00e5e35"), None);
        assert!(lock_age(&line("15m0s")).unwrap() >= LEFT_LOCK_AGE);
        assert!(lock_age(&line("14m59s")).unwrap() < LEFT_LOCK_AGE);
    }

    #[test]
    fn a_wrong_password_is_told_apart_from_other_errors() {
        assert_eq!(
            error_of("Fatal: wrong password or no key found"),
            RunError::WrongPassword
        );
        // the words in the name of a file are no wrong password
        assert_eq!(
            error_of(
                "ignoring error for /home/anna/wrong password.txt: permission denied\nFatal: There were 1 errors\n"
            ),
            RunError::Failed {
                message: "There were 1 errors".to_string()
            }
        );
        assert_eq!(
            error_of("some line\nFatal: unable to save snapshot: disk full\n"),
            RunError::Failed {
                message: "unable to save snapshot: disk full".to_string()
            }
        );
    }

    #[test]
    fn a_locked_repository_says_who_has_it_not_the_hint_to_unlock_it() {
        // as restic 0.16.4 says it
        let locked = |how: &str| {
            format!(
                "unable to create lock in backend: repository is already locked {how}by PID 201080 on fry by anna (UID 1000, GID 1000)\n\
                 lock was created at 2026-11-30 13:01:00 (3.048590414s ago)\n\
                 storage ID c00e5e35\n\
                 the `unlock` command can be used to remove stale locks\n"
            )
        };
        let expected = RunError::Locked {
            by: "PID 201080 on fry".to_string(),
            age: Some(Duration::from_nanos(3_048_590_414)),
        };
        for stderr in [
            locked(""),
            locked("exclusively "),
            format!("Fatal: {}", locked("")),
        ] {
            assert_eq!(error_of(&stderr), expected, "{stderr}");
        }
        // the words in the name of a file are no lock
        let file = "ignoring error for /a/repository is already locked by PID 1: denied\nFatal: There were 1 errors\n";
        assert_eq!(
            error_of(file),
            RunError::Failed {
                message: "There were 1 errors".to_string()
            }
        );
    }

    #[test]
    fn the_reason_is_said_not_the_hint_after_it() {
        for (stderr, reason) in [
            (
                "Fatal: unable to open config file: not found\nIs there a repository at the following location?\n/backups\n",
                "unable to open config file: not found",
            ),
            (
                "unable to load index: timeout\nsome hint\n\n",
                "unable to load index: timeout",
            ),
            // the last of them
            ("Fatal: first\nFatal: second\n", "second"),
            // none of them: the last line
            ("one\n  two  \n\n", "two"),
            ("\n", "restic failed"),
            // a crash: the error before the stack trace, not its last line (DA-87)
            (
                "failed to load snapshot 1a2b3c4d: ciphertext verification failed\npanic: runtime error: invalid memory address or nil pointer dereference\n[signal SIGSEGV: segmentation violation]\n\ngoroutine 1 [running]:\nmain.runRestore()\n\t/restic/cmd/restic/cmd_restore.go:180 +0x1d\nruntime.goexit()\n\truntime/asm_amd64.s:1695 +0x1\n",
                "failed to load snapshot 1a2b3c4d: ciphertext verification failed",
            ),
            // a crash with nothing before it: the panic
            (
                "panic: runtime error: index out of range [3] with length 3\n\ngoroutine 7 [running]:\nruntime.goexit()\n\truntime/asm_amd64.s:1695 +0x1\n",
                "panic: runtime error: index out of range [3] with length 3",
            ),
            (
                "Fatal: unable to load index: broken\nfatal error: concurrent map writes\n\ngoroutine 9 [running]:\n\truntime/asm_amd64.s:1695\n",
                "unable to load index: broken",
            ),
        ] {
            assert_eq!(
                error_of(stderr),
                RunError::Failed {
                    message: reason.to_string()
                }
            );
        }
    }

    #[test]
    fn the_excludes_are_in_a_file_only_the_user_reads_which_goes_when_dropped() {
        let files = private_file(
            "excludes",
            &[
                "/home/anna/Documents".to_string(),
                "/home/anna/a b".to_string(),
            ],
        )
        .unwrap();
        let path = files.path().to_path_buf();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "/home/anna/Documents\n/home/anna/a b\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        drop(files);
        assert!(!path.exists());
    }

    #[test]
    fn paths_that_are_not_given_as_a_whole_are_an_error() {
        /// takes `0` bytes, then fails, as a pipe whose reader is gone
        struct Breaks(usize);
        impl Write for Breaks {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if self.0 == 0 {
                    return Err(std::io::ErrorKind::BrokenPipe.into());
                }
                let taken = bytes.len().min(self.0);
                self.0 -= taken;
                Ok(taken)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let paths = ["/home/anna/a b".to_string(), "/etc".to_string()];
        assert!(give_paths(Breaks(100), &paths).join().unwrap().is_ok());
        let error = give_paths(Breaks(15), &paths).join().unwrap().unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn a_restic_older_than_the_minimum_is_refused_by_its_numbers() {
        for version in ["0.9.6", "0.15.2", "0.15.99", "0.15.2-dev", "0.15"] {
            assert!(!is_supported(version), "{version}");
        }
        for version in ["0.16.0", "0.16", "0.16.0-dev", "0.17.3", "0.100.0", "1.0.0"] {
            assert!(is_supported(version), "{version}");
        }
        // not understood
        for version in ["", "master", "0.x.1"] {
            assert!(is_supported(version), "{version}");
        }
    }

    /// as restic 0.16.0 to 0.18.0 say it
    #[test]
    fn what_a_backup_left_out_is_said_once_by_every_restic() {
        let said = |line| unread(line).unwrap_or_default();
        assert_eq!(
            said("/gone does not exist, skipping"),
            "/gone does not exist, skipping"
        );
        // 0.16 gives no reason as a text
        let old = r#"{"message_type":"error","error":{"Op":"open","Path":"/a/b.txt","Err":13},"during":"archival","item":"/a/b.txt"}"#;
        assert_eq!(said(old), "/a/b.txt could not be read");
        let empty = r#"{"message_type":"error","error":{},"during":"archival","item":"/a"}"#;
        assert_eq!(said(empty), "/a could not be read");
        let new = r#"{"message_type":"error","error":{"message":"open /a/b.txt: permission denied"},"during":"archival","item":"/a/b.txt"}"#;
        assert_eq!(said(new), "open /a/b.txt: permission denied");
        let other = r#"{"message_type":"error","error":{"message":"input/output error"},"during":"archival","item":"/a"}"#;
        assert_eq!(said(other), "/a: input/output error");
        // the scan says what the backup says again; a path that holds the word is none
        for nothing in [
            r#"{"message_type":"error","error":{},"during":"scan","item":"/a"}"#,
            r#"{"message_type":"exit_error","code":3,"message":"Warning: skipping"}"#,
            r#"{"message_type":"status","item":"/a, skipping"}"#,
            "Warning: at least one source file could not be read",
            "using parent snapshot of /skipping/files",
        ] {
            assert_eq!(unread(nothing), None, "{nothing}");
        }
        for warning in [
            "Warning: at least one source file could not be read\n",
            "{\"message_type\":\"exit_error\",\"code\":3,\"message\":\"Warning: at least one source file could not be read\"}",
        ] {
            let warned = warning_of(&format!("{new}\n{warning}"));
            assert_eq!(
                warned,
                "Warning: at least one source file could not be read"
            );
        }
        assert!(!warning_of("").is_empty());
    }

    #[test]
    fn an_error_as_json_is_understood_as_the_one_as_text() {
        let json = |message: &str| {
            let error =
                serde_json::json!({ "message_type": "exit_error", "code": 1, "message": message });
            format!("{error}\n")
        };
        for text in [
            "Fatal: wrong password or no key found",
            "unable to create lock in backend: repository is already locked by PID 7 on laptop by anna (UID 1000, GID 1000)\nlock was created at 2026-11-30 16:15:47 (490ms ago)\nstorage ID 40b1240d\nthe `unlock` command can be used to remove stale locks",
            "Fatal: all source directories/files do not exist",
        ] {
            assert_eq!(error_of(&json(text)), error_of(text), "{text}");
            assert!(!format!("{:?}", error_of(&json(text))).contains("message_type"));
        }
        assert_eq!(
            error_of(&json("Fatal: wrong password or no key found")),
            RunError::WrongPassword
        );
        // a file it could not read is not why it ended, whatever its name says
        let unread = r#"{"message_type":"error","error":{"message":"Fatal: wrong password"},"during":"archival","item":"/a"}"#;
        assert_eq!(
            error_of(&format!("{}{unread}", json("Fatal: disk full"))),
            failed("disk full")
        );
    }
}
