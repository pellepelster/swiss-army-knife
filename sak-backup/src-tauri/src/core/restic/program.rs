//! restic of this computer: where it is, whether sakbackup works with its version, and the
//! environment and the process group it starts with

use crate::core::run::{RunError, failed};
use sak_desktop_shared::process::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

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

/// the oldest restic sakbackup works with: a restore in place needs `--overwrite if-changed` of
/// 0.17, which writes over a read-only file and leaves alone a file that did not change (BK-22)
pub(crate) const MINIMUM: &str = "0.17.0";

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
pub(super) fn removed_variables(
    names: impl Iterator<Item = std::ffi::OsString>,
) -> Vec<std::ffi::OsString> {
    names
        .filter(|name| {
            let name = name.to_string_lossy().to_ascii_uppercase();
            name.starts_with("RESTIC_") && !KEPT_VARIABLES.contains(&name.as_str())
        })
        .collect()
}

/// how often restic tells its progress, a second
pub(super) const PROGRESS_FPS: &str = "4";

/// whether restic starts in a process group of its own
pub(super) static OWN_GROUP: AtomicBool = AtomicBool::new(false);

/// from now on Ctrl-C in the terminal goes to sakbackup only, which stops restic itself: else restic
/// ends first and leaves its lock before sakbackup knows why (DA-62). For a program that handles
/// the signals; without that, restic would go on after it
pub fn in_own_group() {
    OWN_GROUP.store(true, Ordering::SeqCst);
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_restic_older_than_the_minimum_is_refused_by_its_numbers() {
        for version in [
            "0.9.6",
            "0.15.2",
            "0.16.0",
            "0.16.4",
            "0.16.99",
            "0.16.0-dev",
            "0.16",
        ] {
            assert!(!is_supported(version), "{version}");
        }
        for version in ["0.17.0", "0.17", "0.17.0-dev", "0.17.3", "0.100.0", "1.0.0"] {
            assert!(is_supported(version), "{version}");
        }
        // not understood
        for version in ["", "master", "0.x.1"] {
            assert!(is_supported(version), "{version}");
        }
    }
}
