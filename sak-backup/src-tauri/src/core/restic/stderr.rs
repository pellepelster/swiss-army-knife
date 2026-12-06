//! what restic says on its standard error: why it failed, what a backup left out and a restore
//! skipped, the lock it could not get

use crate::core::run::{RunError, failed};
use std::time::Duration;

/// the file a restore skipped, with why, of a line of its standard error
pub(super) fn skipped_file(line: &str) -> Option<&str> {
    line.strip_prefix("ignoring error for ")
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

#[cfg(test)]
mod tests {
    use super::*;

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
