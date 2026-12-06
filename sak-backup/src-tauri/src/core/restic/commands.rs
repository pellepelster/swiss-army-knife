//! restic with a repository and its password: its commands, with the token of the repository
//! hidden in all that restic says

use super::output::RunTaking;
use super::program::{OWN_GROUP, PROGRESS_FPS, creation_flags, removed_variables, without_session};
use super::stderr::{LEFT_LOCK_AGE, error_of, skipped_file};
use crate::core::run::{RunError, failed};
use sak_desktop_shared::process::set_creation_flags;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use url::Url;
use zeroize::Zeroizing;

/// how long the removal of the lock of a stopped restic may take (`Restic::unlock`)
pub(crate) const UNLOCK_WAIT: Duration = Duration::from_secs(15);

/// restic with a repository and its password
pub(crate) struct Restic<'a> {
    pub program: &'a Path,
    /// what restic takes as the repository, with its login
    pub repository: &'a str,
    pub password: &'a str,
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
            // a file that is there is written over when it differs, also a read-only one; one that
            // is the same stays as it is
            command
                .args(["restore", &from, "--overwrite", "if-changed", "--target"])
                .arg(target);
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
    /// as many as the window lists (ui/run-log.js: MAX_SKIPPED)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::restic::{
        ADDRESS_VARIABLE, Keep, Plan, SESSION_VARIABLE, uncancelled, uncancelled_taking,
    };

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
}
