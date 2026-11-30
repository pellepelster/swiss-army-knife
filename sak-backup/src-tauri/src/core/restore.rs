//! restores the newest snapshot of a backup plan of this computer (BACKUP-3, BACKUP-5, BACKUP-8) with restic,
//! where its paths were or below another folder, with the password given as for a run: typed, from
//! SAK_BACKUP_REPO_PASSWORD or kept. restic writes the files of the snapshot back, a changed one with
//! the content of the snapshot; a file added since stays

use crate::core::passwords::{Given, PasswordStore, choose, name_entry, run_with};
use crate::core::restic::{Plan, Restic, only_name};
use crate::core::run::{RunError, failed, prepare};
use crate::core::runs::{Run, Runs};
use crate::core::snapshots::{Snapshot, list};
use sak_desktop_shared::session::SessionManager;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// restores the backup plan `id` below `target`, an absolute folder; none puts the files back where
/// they were (`parts`). The files restic could not write, each with why; it restored the others
pub async fn restore(
    sessions: &SessionManager,
    runs: &Runs,
    passwords: &PasswordStore,
    id: u64,
    target: Option<PathBuf>,
    given: Given,
) -> Result<Vec<String>, RunError> {
    // `/` is the place of the files on every system, as the command line has it
    let target = target.filter(|target| target != Path::new("/"));
    if let Some(target) = target.as_ref().filter(|target| !target.is_absolute()) {
        return Err(failed(target.display()));
    }
    // one run at a time, of this process and of every other sakbackup on the repository (DA-33)
    let run = runs.begin()?;
    let prepared = prepare(sessions, id).await?;
    if prepared.first {
        return Err(RunError::NoSnapshot);
    }
    let account = prepared.account.clone();
    run.lock(&account)?;
    let run = Arc::new(run);
    let check = prepared.check({
        let run = run.clone();
        move |command| run.output(command)
    });
    let repository_id = prepared.repository_id;
    name_entry(sessions, passwords, repository_id, &account, given.remember).await;
    let choice = choose(passwords, &account, given.typed, Some(check.clone())).await?;
    let chosen = choice.chosen.ok_or(RunError::NoPassword)?;
    run_with(
        passwords,
        &account,
        chosen,
        given.remember,
        check,
        move |password| {
            let restic = prepared.restic(password);
            restore_newest(&run, &restic, &prepared.plan(), target.as_deref())
        },
    )
    .await
    .map_err(|error| match error {
        RunError::Cancelled => RunError::RestoreStopped,
        error => error,
    })
}

/// `restore` from where restic starts: the newest snapshot of the plan (`newest_of`), below `target`
/// or, without one, where its files were (`in_place`). A cancel of the run stops it
pub(crate) fn restore_newest(
    run: &Run,
    restic: &Restic,
    plan: &Plan,
    target: Option<&Path>,
) -> Result<Vec<String>, RunError> {
    run.stoppable(restic, |output| {
        let snapshots = list(restic, output)?;
        let snapshot = newest_of(&snapshots, plan).ok_or(RunError::NoSnapshot)?;
        let parts = match target {
            Some(target) => vec![Part {
                folder: None,
                names: Vec::new(),
                target: target.to_path_buf(),
            }],
            None => in_place(&snapshot.paths, cfg!(windows))?,
        };
        let mut skipped = Vec::new();
        for part in parts {
            let only: Vec<String> = part.names.iter().map(|name| only_name(name)).collect();
            let folder = part.folder.as_deref();
            skipped.extend(restic.restore(&snapshot.id, folder, &only, &part.target, output)?);
            // restic does not say that it found none of a name
            for path in part.names.iter().map(|name| part.target.join(name)) {
                let path = path.to_string_lossy();
                if std::fs::symlink_metadata(&*path).is_err()
                    && !skipped.iter().any(|said| said.contains(&*path))
                {
                    skipped.push(path.into_owned());
                }
            }
        }
        Ok(skipped)
    })
}

/// what one restic restores at `target`: what is in `folder` of the snapshot, all without one, and
/// only `names` of it when there are any
#[derive(Debug, PartialEq)]
struct Part {
    folder: Option<String>,
    names: Vec<String>,
    target: PathBuf,
}

/// what puts the files of a snapshot with `paths` back where they were: each path from the folder it
/// is in, at this folder. Never the snapshot as a whole at the root: it has the folders above the
/// paths too, and restic 0.17 and later replaces a link there (`/home` to another disk) by a folder,
/// restores into that one and says nothing. These folders, also their permissions, are the ones of
/// the computer, not of the backup. restic has `C:\Users` of windows as `/C/Users`. A path with
/// another root is refused before anything is written, never guessed: a share of the network of
/// windows (`\\server\share`), or one of another system, e.g. when the computer of the name has two
fn in_place(paths: &[String], windows: bool) -> Result<Vec<Part>, RunError> {
    let mut parts: Vec<Part> = Vec::new();
    for path in paths {
        let part =
            part_of(path, windows).ok_or_else(|| RunError::NotInPlace { path: path.clone() })?;
        let same = parts
            .iter_mut()
            .find(|other| other.target == part.target && other.folder == part.folder);
        match same {
            // a root is restored as a whole, whatever else is named of it
            Some(other) if other.names.is_empty() || part.names.is_empty() => other.names.clear(),
            Some(other) => {
                for name in part.names {
                    if !other.names.contains(&name) {
                        other.names.push(name);
                    }
                }
            }
            None => parts.push(part),
        }
    }
    if parts.is_empty() {
        return Err(failed("the snapshot has no paths"));
    }
    Ok(parts)
}

/// the part of an absolute path; none of another one, also not of one with `.` or `..`
fn part_of(path: &str, windows: bool) -> Option<Part> {
    let (drive, root, below) = if windows {
        // restic keeps the case of the letter
        let drive = drive(path)?.to_string();
        (Some(drive.clone()), format!("{drive}:\\"), &path[3..])
    } else {
        (None, "/".to_string(), path.strip_prefix('/')?)
    };
    let is_separator = |c: char| c == '/' || (windows && c == '\\');
    let mut names: Vec<&str> = below
        .split(is_separator)
        .filter(|name| !name.is_empty())
        .collect();
    if names.iter().any(|name| [".", ".."].contains(name)) {
        return None;
    }
    let name = names.pop().map(String::from);
    let folder: Vec<&str> = drive.as_deref().into_iter().chain(names.clone()).collect();
    Some(Part {
        folder: (!folder.is_empty()).then(|| folder.join("/")),
        names: name.into_iter().collect(),
        target: PathBuf::from(root + &names.join(if windows { "\\" } else { "/" })),
    })
}

/// the letter of the drive of an absolute path of windows, `C` of `C:\Users`
fn drive(path: &str) -> Option<char> {
    let mut chars = path.chars();
    let letter = chars.next().filter(char::is_ascii_alphabetic)?;
    let root = chars.next() == Some(':') && matches!(chars.next(), Some('\\' | '/'));
    root.then_some(letter)
}

/// the snapshot a restore of the plan takes, of `snapshots` with the newest first: the newest one
/// with the tag of the plan; without one, the newest one of this computer and exactly the paths of
/// the plan that has the tag of no plan, made before the snapshots had tags. Never a snapshot of
/// another plan, whatever paths it shares (BACKUP-8)
pub(crate) fn newest_of<'a>(snapshots: &'a [Snapshot], plan: &Plan) -> Option<&'a Snapshot> {
    let tag = plan.tag();
    let before_tags = |snapshot: &&Snapshot| snapshot.may_be_of(plan.host, plan.paths);
    snapshots
        .iter()
        .find(|snapshot| snapshot.tags.contains(&tag))
        .or_else(|| snapshots.iter().find(before_tags))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(id: &str, host: &str, paths: &[&str], tags: &[&str]) -> Snapshot {
        Snapshot {
            id: id.to_string(),
            short_id: id.to_string(),
            time: String::new(),
            hostname: host.to_string(),
            paths: paths.iter().map(|path| path.to_string()).collect(),
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            summary: None,
            plan_id: None,
        }
    }

    #[test]
    fn a_restore_takes_the_newest_snapshot_of_its_plan_never_one_of_another() {
        let paths = vec!["/a".to_string()];
        let plan = Plan {
            id: 7,
            host: "laptop",
            paths: &paths,
            excludes: &crate::core::excludes::NO_EXCLUDES,
        };
        // the newest first, as restic is listed
        let snapshots = [
            // another plan with the path and more, and one with the same paths
            snapshot("b2", "laptop", &["/a", "/b"], &["sak-plan-8"]),
            snapshot("c1", "laptop", &["/a"], &["sak-plan-9"]),
            snapshot("a2", "laptop", &["/a"], &["sak-plan-7"]),
            snapshot("a1", "laptop", &["/a"], &["sak-plan-7"]),
            snapshot("old", "laptop", &["/a"], &[]),
        ];
        assert_eq!(newest_of(&snapshots, &plan).unwrap().id, "a2");

        // from before the tags: this computer and exactly the paths, no tag of a plan
        let before = [
            snapshot("more", "laptop", &["/a", "/b"], &[]),
            snapshot("other", "desktop", &["/a"], &[]),
            snapshot("c1", "laptop", &["/a"], &["sak-plan-9"]),
            snapshot("mine", "laptop", &["/a"], &["by-hand"]),
            snapshot("older", "laptop", &["/a"], &[]),
        ];
        assert_eq!(newest_of(&before, &plan).unwrap().id, "mine");
        // none of the plan
        assert!(newest_of(&before[..3], &plan).is_none());
        assert!(newest_of(&[], &plan).is_none());
    }

    #[test]
    fn each_path_is_put_back_from_the_folder_it_is_in_never_from_the_root() {
        let paths = |paths: &[&str]| {
            paths
                .iter()
                .map(|path| path.to_string())
                .collect::<Vec<_>>()
        };
        let part = |folder: &str, names: &[&str], target: &str| Part {
            folder: Some(folder.to_string()).filter(|folder| !folder.is_empty()),
            names: paths(names),
            target: PathBuf::from(target),
        };
        // the ones of a folder together, each once
        assert_eq!(
            in_place(
                &paths(&[
                    "/home/anna/docs",
                    "/etc",
                    "/home/anna/a:b",
                    "/home//anna/docs/"
                ]),
                false
            ),
            Ok(vec![
                part("home/anna", &["docs", "a:b"], "/home/anna"),
                part("", &["etc"], "/"),
            ])
        );
        // a name of unix can have a backslash
        assert_eq!(
            in_place(&paths(&["/home/a\\b"]), false),
            Ok(vec![part("home", &["a\\b"], "/home")])
        );
        // a drive in the case restic has it
        assert_eq!(
            in_place(
                &paths(&["C:\\Users\\anna\\docs", "d:/data", "C:\\Users/anna\\x"]),
                true
            ),
            Ok(vec![
                part("C/Users/anna", &["docs", "x"], "C:\\Users\\anna"),
                part("d", &["data"], "d:\\"),
            ])
        );
        // all of it, whatever else is named, in both orders
        for whole in [&["/", "/etc"], &["/etc", "/"]] {
            assert_eq!(in_place(&paths(whole), false), Ok(vec![part("", &[], "/")]));
        }
        assert_eq!(
            in_place(&paths(&["C:\\data", "C:\\"]), true),
            Ok(vec![part("C", &[], "C:\\")])
        );
        // nothing is restored when one of them has no known place: it is the last one here
        for (path, windows) in [
            ("\\\\server\\share\\data", true),
            ("\\\\?\\C:\\data", true),
            ("//server/share", true),
            // relative to the current folder of the drive, or of no drive
            ("C:data", true),
            ("C:", true),
            ("\\data", true),
            ("", true),
            ("C:\\Users\\..\\data", true),
            // of another system
            ("/home/anna", true),
            ("C:\\Users", false),
            ("data", false),
            ("", false),
            ("/home/../etc", false),
            ("/home/./anna", false),
        ] {
            let good = if windows { "C:\\Users" } else { "/home" };
            assert_eq!(
                in_place(&paths(&[good, path]), windows),
                Err(RunError::NotInPlace {
                    path: path.to_string()
                })
            );
        }
        assert!(in_place(&[], true).is_err() && in_place(&[], false).is_err());
    }

    #[test]
    fn a_name_is_no_pattern() {
        for (name, pattern) in [
            ("docs", "/docs"),
            ("[a]*b?", "/[[]a][*]b[?]"),
            ("a\\b", "/a\\\\b"),
            ("!$HOME {x} ä-^]", "/!$HOME {x} ä-^]"),
        ] {
            assert_eq!(only_name(name), pattern);
        }
    }
}
