//! restic of this computer and the repositories of the instance it reaches (BACKUP-1, BACKUP-2): a
//! repository is the REST backend of the instance below the origin of the api of the session, with
//! the token of the repository as its login. The token and the password the user gives go to restic
//! in its environment, which only the user reads, never as arguments, which every user of the
//! computer sees; the paths go to its standard input, the excludes in a file only the user reads

use crate::core::api::REPOSITORIES;
use crate::core::run::{RunError, failed};
use sak_desktop_shared::api;
use sak_desktop_shared::session::SessionManager;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use url::Url;

/// restic of this computer: on the path, or where the packages of linux and macOS put it
pub(crate) fn program() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "restic.exe"
    } else {
        "restic"
    };
    std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .chain(["/usr/bin", "/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from))
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// whether restic starts in a process group of its own
static OWN_GROUP: AtomicBool = AtomicBool::new(false);

/// from now on Ctrl-C in the terminal goes to sakbackup only, which stops restic itself: else restic
/// ends first and leaves its lock before sakbackup knows why (DA-62). For a program that handles
/// the signals; without that, restic would go on after it
pub fn in_own_group() {
    OWN_GROUP.store(true, Ordering::SeqCst);
}

/// runs a command of restic that no cancel stops
pub(crate) fn uncancelled(command: &mut Command) -> Result<Output, RunError> {
    command.output().map_err(failed)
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

impl Restic<'_> {
    /// restic with the repository and the password in its environment, and none of the other ways
    /// to give them, which would win over them; without the session of the command line
    pub fn command(&self) -> Command {
        let mut command = without_session(Command::new(self.program));
        for variable in [
            "RESTIC_REPOSITORY_FILE",
            "RESTIC_PASSWORD_FILE",
            "RESTIC_PASSWORD_COMMAND",
        ] {
            command.env_remove(variable);
        }
        command
            .env("RESTIC_REPOSITORY", self.repository)
            .env("RESTIC_PASSWORD", self.password)
            .stdin(Stdio::null());
        if OWN_GROUP.load(Ordering::SeqCst) {
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(&mut command, 0);
            // CREATE_NEW_PROCESS_GROUP
            #[cfg(windows)]
            std::os::windows::process::CommandExt::creation_flags(&mut command, 0x200);
        }
        command
    }

    /// creates the repository with the password
    pub fn init(&self) -> Result<(), RunError> {
        let output = self.command().arg("init").output().map_err(failed)?;
        if output.status.success() {
            Ok(())
        } else {
            Err(error_of(&String::from_utf8_lossy(&output.stderr)))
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
            Err(error_of(&String::from_utf8_lossy(&output.stderr)))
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
    /// itself (restic 0.16 and later). `run` runs the command, so that a cancel stops it
    pub fn restore(
        &self,
        snapshot: &str,
        folder: Option<&str>,
        target: &Path,
        run: &dyn Fn(&mut Command) -> Result<Output, RunError>,
    ) -> Result<Vec<String>, RunError> {
        let from = match folder {
            Some(folder) => format!("{snapshot}:/{folder}"),
            None => snapshot.to_string(),
        };
        let output = run(self
            .command()
            .args(["restore", &from, "--target"])
            .arg(target))?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        let skipped = skipped(&stderr);
        // restic ends with "There were <n> errors" when it skipped files
        if output.status.success() || (!skipped.is_empty() && stderr.contains("There were")) {
            return Ok(skipped);
        }
        // an older restic takes the folder as a part of the id: the snapshot is there
        let no_snapshot =
            stderr.contains("no snapshot found") || stderr.contains("no matching ID found");
        if no_snapshot && folder.is_none() {
            return Err(RunError::NoSnapshot);
        }
        Err(error_of(&stderr))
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

/// the files a restore skipped, each with why, from what restic wrote to its standard error
fn skipped(stderr: &str) -> Vec<String> {
    stderr
        .lines()
        .filter_map(|line| line.strip_prefix("ignoring error for "))
        .map(String::from)
        .collect()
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
        let output = run(self
            .command()
            .args(["forget", "--json", "--group-by", "", "--tag"])
            .arg(plan.tag())
            .args(options))?;
        if !output.status.success() {
            return Err(error_of(&String::from_utf8_lossy(&output.stderr)));
        }
        let removed = removed(&String::from_utf8_lossy(&output.stdout));
        if removed > 0 {
            let output = run(self.command().arg("prune"))?;
            if !output.status.success() {
                return Err(error_of(&String::from_utf8_lossy(&output.stderr)));
            }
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

/// the error restic gave, from what it wrote to its standard error
pub(crate) fn error_of(stderr: &str) -> RunError {
    // only what restic itself says of the password: a path it names may hold the words too
    if stderr
        .lines()
        .any(|line| line.starts_with("Fatal: wrong password"))
    {
        return RunError::WrongPassword;
    }
    if let Some(by) = stderr.lines().find_map(locked_by) {
        return RunError::Locked { by };
    }
    // a hint may follow the reason
    let lines = || stderr.lines().rev().map(str::trim);
    let reason = lines()
        .find(|line| line.starts_with("Fatal: ") || line.starts_with("unable to "))
        .or_else(|| lines().find(|line| !line.is_empty()))
        .unwrap_or("restic failed");
    failed(reason.trim_start_matches("Fatal: "))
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
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
    let path =
        std::env::temp_dir().join(format!("sak-backup-{}.{kind}", u64::from_le_bytes(bytes)));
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
        assert_eq!(
            skipped(stderr),
            [
                "/home/anna/x/.git/objects/ab/cd: open /home/anna/x/.git/objects/ab/cd: permission denied"
            ]
        );
        assert!(skipped("Fatal: wrong password").is_empty());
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
}
