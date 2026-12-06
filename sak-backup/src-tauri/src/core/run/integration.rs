//! with the restic of the machine (TEST-2), on a local repository: what the REST backend adds is in
//! the integration test of the backend (ResticRestIntegrationTest)

use super::*;
use crate::core::restic::uncancelled_taking;
use crate::core::runs::{cancel, lock_in};
use std::path::PathBuf;
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sak-backup-run-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// how many locks the repository has in `dir`, none without it. restic writes a lock as a temporary
/// file first (`<id>-tmp-<n>`), which locks nothing and which `restic unlock` leaves
pub(super) fn count(dir: &std::path::Path) -> usize {
    let is_lock = |name: &str| name.len() == 64 && name.chars().all(|c| c.is_ascii_hexdigit());
    std::fs::read_dir(dir).map_or(0, |files| {
        files
            .filter_map(|file| file.ok()?.file_name().into_string().ok())
            .filter(|name| is_lock(name))
            .count()
    })
}

/// a restic that has its lock until its input ends or it is killed
pub(super) fn working(restic: &Restic, locks: &std::path::Path) -> std::process::Child {
    let before = count(locks);
    let child = restic
        .command()
        .args(["backup", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    while count(locks) == before {
        assert!(started.elapsed() < Duration::from_secs(20), "no lock");
        std::thread::sleep(Duration::from_millis(50));
    }
    child
}

/// a snapshot as one of windows: the drives are folders of its root. A restore of the folder of a
/// drive at the root of the drive puts its files where they were, one of all would not
#[test]
fn the_folder_of_a_drive_is_restored_without_the_folder_itself() {
    let program = crate::core::restic::program().expect("restic on the path");
    let work = dir("drives");
    let repository = work.join("repository").to_string_lossy().into_owned();
    let restic = Restic {
        program: &program,
        repository: &repository,
        password: "a password",
    };
    restic.init().unwrap();
    let source = work.join("source");
    let letter = |drive: &str| source.join(drive).join("Users").join("letter.txt");
    for drive in ["C", "d"] {
        std::fs::create_dir_all(letter(drive).parent().unwrap()).unwrap();
        std::fs::write(letter(drive), drive).unwrap();
    }
    let output = restic
        .command()
        .current_dir(&source)
        .args(["backup", "C/Users", "d/Users"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let snapshot = crate::core::snapshots::list(&restic, &uncancelled)
        .unwrap()
        .remove(0);

    for drive in ["C", "d"] {
        let root = work.join(format!("root-{drive}"));
        // changed since: it gets its content back
        std::fs::create_dir_all(root.join("Users")).unwrap();
        std::fs::write(root.join("Users/letter.txt"), "changed").unwrap();
        assert_eq!(
            restic.restore(&snapshot.id, Some(drive), &[], &root, &uncancelled_taking),
            Ok(Skipped::default())
        );
        let restored = std::fs::read_to_string(root.join("Users/letter.txt"));
        assert_eq!(restored.unwrap(), drive);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
    }
    let root = work.join("all");
    assert_eq!(
        restic.restore(&snapshot.id, None, &[], &root, &uncancelled_taking),
        Ok(Skipped::default())
    );
    assert!(root.join("C/Users/letter.txt").exists());
    // a drive it does not have is no missing snapshot
    let missing = restic.restore(&snapshot.id, Some("E"), &[], &root, &uncancelled_taking);
    assert!(
        matches!(missing, Err(RunError::Failed { .. })),
        "{missing:?}"
    );
    std::fs::remove_dir_all(&work).unwrap();
}

#[test]
fn a_cancelled_expiry_removes_the_lock_that_was_left_and_none_in_use() {
    let program = crate::core::restic::program().expect("restic on the path");
    let work = dir("unlock");
    let repository = work.join("repository");
    let restic = Restic {
        program: &program,
        repository: &repository.to_string_lossy(),
        password: "a password",
    };
    restic.init().unwrap();
    let locks = repository.join("locks");
    let mut stopped = working(&restic, &locks);
    stopped.kill().unwrap();
    stopped.wait().unwrap();
    let mut other = working(&restic, &locks);
    let before = count(&locks);

    let paths = Vec::new();
    let plan = Plan {
        id: 7,
        host: "annas-laptop",
        paths: &paths,
        excludes: &crate::core::excludes::NO_EXCLUDES,
    };
    let keep = Keep {
        last: Some(1),
        ..Keep::default()
    };
    let runs = Runs::default();
    let run = runs.begin().unwrap();
    // before forget: it stopped no restic
    assert!(!cancel(&runs));
    let expired = expire(&run, &restic, &plan, &keep);
    let after = count(&locks);
    let still_works = other.try_wait().unwrap().is_none();
    drop(other.stdin.take());
    other.wait().unwrap();

    assert_eq!(expired, Err(RunError::Cancelled));
    assert_eq!((before, after, still_works), (2, 1, true));
    assert_eq!(count(&locks), 0);
    // now what needs the repository for itself works again
    drop(run);
    let run = runs.begin().unwrap();
    assert_eq!(expire(&run, &restic, &plan, &keep), Ok(0));
    std::fs::remove_dir_all(&work).unwrap();
}

#[test]
fn a_quit_waits_for_the_end_of_a_run_but_not_for_ever() {
    let runs = Runs::default();
    assert!(runs.wait(Duration::ZERO));
    let run = runs.begin().unwrap();
    assert!(!runs.wait(Duration::from_millis(100)));
    let ends = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        drop(run);
    });
    assert!(runs.wait(Duration::from_secs(10)));
    ends.join().unwrap();
}

#[test]
fn restic_initializes_the_repository_backs_up_and_refuses_a_wrong_password() {
    let program = crate::core::restic::program().expect("restic on the path");
    let work = dir("backup");
    let source = work.join("documents");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("letter.txt"), "Dear restic").unwrap();
    let repository = work.join("repository").to_string_lossy().into_owned();
    let paths = vec![
        source.to_string_lossy().into_owned(),
        work.join("gone").to_string_lossy().into_owned(),
    ];
    let runs = Runs::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    let seen = events.clone();
    let on_event = move |event: RunEvent| seen.lock().unwrap().push(event);
    let restic = |password| Restic {
        program: &program,
        repository: &repository,
        password,
    };
    let plan = Plan {
        id: 7,
        host: "annas-laptop",
        paths: &paths,
        excludes: &crate::core::excludes::NO_EXCLUDES,
    };

    let first = run_restic(&runs, &restic("a password"), &plan, true, on_event.clone()).unwrap();
    assert_eq!((first.files_new, first.files_changed), (1, 0));
    assert!(first.data_added > 0);
    assert_eq!(first.snapshot_id.len(), 64);
    {
        let events = events.lock().unwrap();
        assert!(matches!(events.first(), Some(RunEvent::Initializing)));
        assert!(events.iter().any(
            |event| matches!(event, RunEvent::Skipped { message } if message.contains("gone"))
        ));
    }

    std::fs::write(source.join("letter.txt"), "Dear restic, again").unwrap();
    let second = run_restic(&runs, &restic("a password"), &plan, false, on_event.clone()).unwrap();
    assert_eq!((second.files_new, second.files_changed), (0, 1));

    assert_eq!(
        run_restic(&runs, &restic("wrong"), &plan, false, on_event.clone()),
        Err(RunError::WrongPassword)
    );
    // the snapshots, the newest first, with the host and the paths
    let snapshots = crate::core::snapshots::list(&restic("a password"), &uncancelled).unwrap();
    assert_eq!(snapshots.len(), 2);
    assert_eq!(snapshots[0].id, second.snapshot_id);
    assert_eq!(snapshots[1].id, first.snapshot_id);
    assert_eq!(snapshots[0].hostname, "annas-laptop");
    // each has the tag of sakbackup and the one of its plan
    for snapshot in &snapshots {
        assert_eq!(snapshot.tags, ["sak", "sak-plan-7"]);
    }
    assert_eq!(
        snapshots[0].paths,
        vec![source.to_string_lossy().into_owned()]
    );
    assert_eq!(
        crate::core::snapshots::list(&restic("wrong"), &uncancelled),
        Err(RunError::WrongPassword)
    );
    // a snapshot deleted, the other stays; an unknown one is told apart
    crate::core::snapshots::forget(&restic("a password"), &first.snapshot_id, &uncancelled)
        .unwrap();
    let left = crate::core::snapshots::list(&restic("a password"), &uncancelled).unwrap();
    assert_eq!(
        left.iter().map(|snapshot| &snapshot.id).collect::<Vec<_>>(),
        [&second.snapshot_id]
    );
    assert_eq!(
        crate::core::snapshots::forget(&restic("a password"), &first.snapshot_id, &uncancelled),
        Err(RunError::UnknownSnapshot)
    );
    // that the file of the excludes goes is the_excludes_are_in_a_file_only_the_user_reads_which_goes_when_dropped
    std::fs::remove_dir_all(&work).unwrap();
}

// BK-1, BK-2 of the review: plans that share a path, one with the same paths, and a snapshot made
// by hand
#[test]
fn a_run_expires_and_a_restore_takes_only_the_snapshots_of_its_plan() {
    let program = crate::core::restic::program().expect("restic on the path");
    let work = dir("plans");
    let (a, b) = (work.join("a"), work.join("b"));
    for folder in [&a, &b] {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("file.txt"), "0").unwrap();
    }
    let repository = work.join("repository").to_string_lossy().into_owned();
    let restic = Restic {
        program: &program,
        repository: &repository,
        password: "a password",
    };
    let path = |folder: &PathBuf| folder.to_string_lossy().into_owned();
    let (only_a, a_and_b) = (vec![path(&a)], vec![path(&a), path(&b)]);
    let plan = |id, paths| Plan {
        id,
        host: "annas-laptop",
        paths,
        excludes: &crate::core::excludes::NO_EXCLUDES,
    };
    let (documents, everything, twin) = (plan(1, &only_a), plan(2, &a_and_b), plan(3, &only_a));
    let runs = Runs::default();
    restic.init().unwrap();
    let mut newest = String::new();
    for round in 1..=3 {
        std::fs::write(a.join("file.txt"), round.to_string()).unwrap();
        newest = run_restic(&runs, &restic, &documents, false, |_| {})
            .unwrap()
            .snapshot_id;
        // the others are newer than the newest of the plan
        for other in [&everything, &twin] {
            run_restic(&runs, &restic, other, false, |_| {}).unwrap();
        }
    }
    // one made by hand, of the computer and the path, without a tag
    let by_hand = restic
        .command()
        .args(["backup", "--host", "annas-laptop"])
        .arg(&a)
        .output()
        .unwrap();
    assert!(by_hand.status.success());

    let keep = Keep {
        last: Some(1),
        ..Keep::default()
    };
    assert_eq!(
        restic.expire(&documents, &keep, &|command| command
            .output()
            .map_err(failed)),
        Ok(2)
    );
    let snapshots = crate::core::snapshots::list(&restic, &uncancelled).unwrap();
    let of = |tag: &str| {
        snapshots
            .iter()
            .filter(|snapshot| snapshot.tags.iter().any(|each| each == tag))
            .count()
    };
    assert_eq!(
        (of("sak-plan-1"), of("sak-plan-2"), of("sak-plan-3")),
        (1, 3, 3)
    );
    assert_eq!(
        snapshots
            .iter()
            .filter(|snapshot| snapshot.tags.is_empty())
            .count(),
        1
    );
    // a second time there is nothing to remove
    assert_eq!(
        restic.expire(&documents, &keep, &|command| command
            .output()
            .map_err(failed)),
        Ok(0)
    );

    // a restore takes the newest of the plan, though the others are newer and have its path
    let chosen = crate::core::restore::newest_of(&snapshots, &documents).unwrap();
    assert_eq!(chosen.id, newest);
    let target = work.join("restored");
    assert_eq!(
        restic.restore(&chosen.id, None, &[], &target, &uncancelled_taking),
        Ok(Skipped::default())
    );
    let below = |folder: &PathBuf| target.join(folder.strip_prefix("/").unwrap());
    assert_eq!(
        std::fs::read_to_string(below(&a).join("file.txt")).unwrap(),
        "3"
    );
    assert!(!below(&b).exists());
    std::fs::remove_dir_all(&work).unwrap();
}

#[test]
fn a_run_expires_the_snapshots_from_before_the_tag_of_sakbackup_with_the_others() {
    let program = crate::core::restic::program().expect("restic on the path");
    let work = dir("tags");
    let source = work.join("documents");
    std::fs::create_dir_all(&source).unwrap();
    let repository = work.join("repository").to_string_lossy().into_owned();
    let restic = Restic {
        program: &program,
        repository: &repository,
        password: "a password",
    };
    restic.init().unwrap();
    let paths = vec![source.to_string_lossy().into_owned()];
    let plan = |id| Plan {
        id,
        host: "annas-laptop",
        paths: &paths,
        excludes: &crate::core::excludes::NO_EXCLUDES,
    };
    let write = |content: &str| std::fs::write(source.join("file.txt"), content).unwrap();
    // as sakbackup made them before: the tag of the plan only, one with a tag of the user too. A
    // plan whose id starts with the one of this plan is another one
    for (round, tags) in ["sak-plan-7", "sak-plan-7,mine", "sak-plan-77", "mine"]
        .iter()
        .enumerate()
    {
        write(&format!("before {round}"));
        let output = restic
            .command()
            .args(["backup", "--host", "annas-laptop", "--tag", tags])
            .arg(&source)
            .output()
            .unwrap();
        assert!(output.status.success());
    }
    let mut newest = String::new();
    for round in 1..=2 {
        write(&format!("now {round}"));
        newest = run_restic(&Runs::default(), &restic, &plan(7), false, |_| {})
            .unwrap()
            .snapshot_id;
    }

    let keep = Keep {
        last: Some(1),
        ..Keep::default()
    };
    let expired = restic.expire(&plan(7), &keep, &|command| command.output().map_err(failed));
    assert_eq!(expired, Ok(3));
    let left = crate::core::snapshots::list(&restic, &uncancelled).unwrap();
    let of = |tag: &str| {
        left.iter()
            .filter(|snapshot| snapshot.tags.iter().any(|each| each == tag))
            .map(|snapshot| snapshot.id.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(of("sak-plan-7"), [newest.as_str()]);
    assert_eq!(of("sak"), [newest.as_str()]);
    // the one of the other plan and the one made by hand stay
    assert_eq!((of("sak-plan-77").len(), of("mine").len()), (1, 1));
    assert_eq!(left.len(), 3);
    std::fs::remove_dir_all(&work).unwrap();
}

#[test]
fn a_repository_another_restic_works_on_is_said_to_be_locked_by_it() {
    let program = crate::core::restic::program().expect("restic on the path");
    let work = dir("locked");
    let repository = work.join("repository");
    let restic = Restic {
        program: &program,
        repository: &repository.to_string_lossy(),
        password: "a password",
    };
    restic.init().unwrap();
    let locks = repository.join("locks");
    let mut other = working(&restic, &locks);
    let paths = Vec::new();
    let plan = Plan {
        id: 7,
        host: "annas-laptop",
        paths: &paths,
        excludes: &crate::core::excludes::NO_EXCLUDES,
    };
    let keep = Keep {
        last: Some(1),
        ..Keep::default()
    };
    let expired = restic.expire(&plan, &keep, &|command| command.output().map_err(failed));
    let pid = other.id();
    // ended before anything is checked: its input ends, so it removes its lock
    drop(other.stdin.take());
    other.wait().unwrap();

    let Err(RunError::Locked { by, .. }) = expired else {
        panic!("{expired:?}");
    };
    assert!(by.starts_with(&format!("PID {pid} on ")), "{by}");
    assert!(!by.contains("UID"), "{by}");
    assert_eq!(count(&locks), 0);
    std::fs::remove_dir_all(&work).unwrap();
}

#[test]
fn a_cancelled_run_leaves_a_repository_that_the_next_run_and_a_check_take() {
    let program = crate::core::restic::program().expect("restic on the path");
    let work = dir("cancel");
    let source = work.join("documents");
    std::fs::create_dir_all(&source).unwrap();
    // random, so restic needs a while for it
    let mut random = vec![0u8; 256 * 1024 * 1024];
    getrandom::fill(&mut random).unwrap();
    std::fs::write(source.join("big.bin"), &random).unwrap();
    drop(random);
    let repository = work.join("repository").to_string_lossy().into_owned();
    let paths = vec![source.to_string_lossy().into_owned()];
    let restic = Restic {
        program: &program,
        repository: &repository,
        password: "a password",
    };
    // in no other test
    const EXCLUDED: &str = "only-excluded-by-the-cancelled-run";
    let excludes = Excludes {
        patterns: EXCLUDED.to_string(),
        caches: false,
    };
    let plan = Plan {
        id: 3,
        host: "annas-laptop",
        paths: &paths,
        excludes: &excludes,
    };
    let path_files = || -> std::collections::BTreeSet<PathBuf> {
        std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                let name = path.file_name().unwrap().to_string_lossy();
                name.starts_with("sak-backup-") && name.ends_with(".excludes")
            })
            .collect()
    };
    let before = path_files();

    let runs = Runs::default();
    // cancelled once restic has its lock, which it then leaves (DA-62)
    let locks = work.join("repository").join("locks");
    let canceller = std::thread::spawn({
        let (runs, locks) = (runs.clone(), locks.clone());
        move || {
            let backs_up = || runs.0.child.lock().unwrap().is_some() && count(&locks) > 0;
            while !backs_up() {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(cancel(&runs));
        }
    });
    assert_eq!(
        run_restic(&runs, &restic, &plan, true, |_| {}),
        Err(RunError::Cancelled)
    );
    canceller.join().unwrap();
    assert_eq!(count(&locks), 0);
    // the file of the excludes is gone with its run; another test may have one of its own meanwhile
    let left: Vec<_> = path_files()
        .difference(&before)
        .filter(|path| path.exists())
        .cloned()
        .collect();
    assert!(
        left.iter().all(|path| !std::fs::read_to_string(path)
            .unwrap_or_default()
            .contains(EXCLUDED)),
        "{left:?}"
    );

    // the next run backs up all of it, and restic finds the repository fine
    let summary = run_restic(&runs, &restic, &plan, false, |_| {}).unwrap();
    assert_eq!(summary.snapshot_id.len(), 64);
    let check = restic.command().arg("check").output().unwrap();
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn a_repository_is_locked_for_one_sakbackup_at_a_time() {
    let dir = std::env::temp_dir().join(format!(
        "sakbackup-locks-test-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    let account = "https://api.example.org/restic/3/";
    let held = lock_in(&dir, account).unwrap();
    // another sakbackup (another open of the file) is refused, another repository is not
    assert_eq!(
        lock_in(&dir, account).unwrap_err(),
        RunError::RunningElsewhere
    );
    let other = lock_in(&dir, "https://api.example.org/restic/4/").unwrap();
    // the run ends, its lock goes with it
    drop(held);
    let again = lock_in(&dir, account).unwrap();
    drop((other, again));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_cancel_before_restic_is_seen_and_the_run_is_one_until_it_ends() {
    let runs = Runs::default();
    let run = runs.begin().unwrap();
    // the instance is asked, no restic runs yet: a second one is refused, a cancel counts
    assert!(runs.is_running());
    assert!(matches!(runs.begin(), Err(RunError::Running)));
    cancel(&runs);
    assert!(run.cancelled());
    assert_eq!(
        run.output(&mut Command::new("true")).unwrap_err(),
        RunError::Cancelled
    );
    drop(run);
    assert!(!runs.is_running());
    // the next run begins without the cancel of the last one
    assert!(!runs.begin().unwrap().cancelled());
}

#[cfg(unix)]
#[test]
fn a_cancel_after_restic_made_its_snapshot_is_no_cancelled_backup_and_stops_the_expiry() {
    use std::os::unix::fs::PermissionsExt;
    let work = dir("late-cancel");
    let program = work.join("restic");
    let summary = r#"{"message_type":"summary","files_new":2,"total_files_processed":2,"snapshot_id":"abcd"}"#;
    // the page is told of the code 3 once restic ended: that is when it cancels
    let restic_of = |said: &str, code: i32| {
        let script = format!(
            "#!/bin/sh\necho $1 >> '{}'\ncat > /dev/null\n[ $1 = backup ] || exit 0\necho '{said}'\nexit {code}\n",
            work.join("calls").display()
        );
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let restic = Restic {
        program: &program,
        repository: "unused",
        password: "a password",
    };
    let paths = vec!["/home/anna".to_string()];
    let plan = Plan {
        id: 3,
        host: "annas-laptop",
        paths: &paths,
        excludes: &crate::core::excludes::NO_EXCLUDES,
    };
    let keep = Keep {
        last: Some(1),
        ..Keep::default()
    };
    let calls = || std::fs::read_to_string(work.join("calls")).unwrap_or_default();

    restic_of(summary, 3);
    let runs = Runs::default();
    let run = runs.begin().unwrap();
    let cancelling = runs.clone();
    let done = backup(&run, &restic, &plan, false, move |event| {
        assert!(matches!(event, RunEvent::Skipped { .. }));
        cancel(&cancelling);
    });
    assert!(run.cancelled());
    let done = done.unwrap();
    assert_eq!((done.snapshot_id.as_str(), done.files_new), ("abcd", 2));
    assert_eq!(calls(), "backup\n");
    // nothing starts after the cancel but the removal of a lock
    let expired = expire(&run, &restic, &plan, &keep);
    assert_eq!(expired, Err(RunError::Cancelled));
    assert_eq!(calls(), "backup\nunlock\n");
    drop(run);

    // without its snapshot it is cancelled as before
    restic_of("", 3);
    let run = runs.begin().unwrap();
    let cancelling = runs.clone();
    let none = backup(&run, &restic, &plan, false, move |_| {
        cancel(&cancelling);
    });
    assert_eq!(none, Err(RunError::Cancelled));
    drop(run);
    let _ = std::fs::remove_dir_all(&work);
}

#[cfg(unix)]
#[test]
fn the_output_of_restic_is_told_at_its_pace_and_its_summary_always() {
    let status = r#"{"message_type":"status","percent_done":0.5,"bytes_done":2048}"#;
    let summary = r#"{"message_type":"summary","snapshot_id":"abcd"}"#;
    // all at once, as restic says it up to 60 times a second
    let script = format!("for _ in $(seq 100); do echo '{status}'; done; echo '{summary}'");
    for (pace, expected) in [(Pace::once_a_second(), 1), (Pace::of_run(), 100)] {
        let mut child = Command::new("sh")
            .args(["-c", &script])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let told = std::cell::Cell::new(0);
        let stdout = child.stdout.take().unwrap();
        let restic = Restic {
            program: std::path::Path::new("restic"),
            repository: "unused",
            password: "unused",
        };
        let hidden = restic.hidden();
        let read = read_output(stdout, &hidden, pace, &|_| told.set(told.get() + 1));
        child.wait().unwrap();
        assert_eq!(read.unwrap().snapshot_id, "abcd");
        assert_eq!(told.get(), expected);
    }
}

#[cfg(unix)]
#[test]
fn a_cancel_stops_a_command_of_the_expiry() {
    let runs = Runs::default();
    let run = runs.begin().unwrap();
    let canceller = std::thread::spawn({
        let runs = runs.clone();
        move || {
            while runs.0.child.lock().unwrap().is_none() {
                std::thread::sleep(Duration::from_millis(10));
            }
            cancel(&runs);
        }
    });
    let started = Instant::now();
    let mut command = Command::new("sleep");
    command.arg("30");
    assert_eq!(run.output(&mut command).unwrap_err(), RunError::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(10));
    canceller.join().unwrap();
    assert!(runs.0.child.lock().unwrap().is_none());
    // without a cancel it gives the output of the command
    let runs = Runs::default();
    let run = runs.begin().unwrap();
    let mut command = Command::new("echo");
    command.arg("forgotten");
    let output = run.output(&mut command).unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "forgotten\n");
}

/// more of them than a pipe holds, with names restic must take as they are
#[test]
fn restic_gets_every_path_from_its_standard_input_as_it_is() {
    let program = crate::core::restic::program().expect("restic on the path");
    let work = dir("paths");
    let source = work.join("source");
    std::fs::create_dir_all(&source).unwrap();
    let mut paths = Vec::new();
    for name in ["a b", "#no comment", "ä", "$HOME"] {
        paths.push(source.join(name));
    }
    // windows has no file with a star
    if cfg!(unix) {
        paths.push(source.join("*"));
    }
    for number in 0..1500 {
        paths.push(source.join(format!("{}-{number}", "long".repeat(20))));
    }
    for path in &paths {
        std::fs::write(path, "x").unwrap();
    }
    // a star taken as a pattern would add it
    std::fs::write(source.join("not in the plan"), "x").unwrap();
    let paths: Vec<String> = paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    assert!(paths.iter().map(|path| path.len() + 1).sum::<usize>() > 128 * 1024);
    let repository = work.join("repository").to_string_lossy().into_owned();
    let restic = Restic {
        program: &program,
        repository: &repository,
        password: "a password",
    };
    let plan = Plan {
        id: 3,
        host: "annas-laptop",
        paths: &paths,
        excludes: &crate::core::excludes::NO_EXCLUDES,
    };
    let summary = run_restic(&Runs::default(), &restic, &plan, true, |_| {}).unwrap();
    assert_eq!(summary.files_new as usize, paths.len());
    let mut kept = crate::core::snapshots::list(&restic, &uncancelled)
        .unwrap()
        .remove(0)
        .paths;
    let mut paths = paths;
    kept.sort();
    paths.sort();
    assert_eq!(kept, paths);
    std::fs::remove_dir_all(&work).unwrap();
}

#[test]
fn a_stopped_restore_leaves_no_lock_and_starts_nothing_after_it() {
    let program = crate::core::restic::program().expect("restic on the path");
    let work = dir("stopped-restore");
    let source = work.join("source");
    std::fs::create_dir_all(&source).unwrap();
    let mut random = vec![0u8; 192 * 1024 * 1024];
    getrandom::fill(&mut random).unwrap();
    std::fs::write(source.join("big.bin"), &random).unwrap();
    drop(random);
    let repository = work.join("repository");
    let restic = Restic {
        program: &program,
        repository: &repository.to_string_lossy(),
        password: "a password",
    };
    let paths = vec![source.to_string_lossy().into_owned()];
    let plan = Plan {
        id: 3,
        host: "annas-laptop",
        paths: &paths,
        excludes: &crate::core::excludes::NO_EXCLUDES,
    };
    let runs = Runs::default();
    let snapshot = run_restic(&runs, &restic, &plan, true, |_| {})
        .unwrap()
        .snapshot_id;

    let run = runs.begin().unwrap();
    let locks = repository.join("locks");
    let canceller = std::thread::spawn({
        let (runs, locks) = (runs.clone(), locks.clone());
        move || {
            while !(runs.0.child.lock().unwrap().is_some() && count(&locks) > 0) {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(cancel(&runs));
        }
    });
    let (first, second) = (work.join("first"), work.join("second"));
    let output =
        |command: &mut Command, take: crate::core::restic::Take| run.output_taking(command, take);
    let stopped = run.stoppable(&restic, |_| {
        let first = restic.restore(&snapshot, None, &[], &first, &output);
        assert_eq!(first, Err(RunError::Cancelled));
        // the next drive of windows
        restic.restore(&snapshot, None, &[], &second, &output)
    });
    canceller.join().unwrap();
    assert_eq!(stopped, Err(RunError::Cancelled));
    assert!(!second.exists());
    assert_eq!(count(&locks), 0);
    // nothing of it starts at all once it is cancelled
    let nothing = run.stoppable(&restic, |_| -> Result<(), RunError> {
        panic!("started after the cancel")
    });
    assert_eq!(nothing, Err(RunError::Cancelled));
    std::fs::remove_dir_all(&work).unwrap();
}

#[test]
fn a_cancel_before_a_first_backup_creates_no_repository() {
    let work = dir("cancelled-first");
    let repository = work.join("repository");
    let program = crate::core::restic::program().expect("restic on the path");
    let restic = Restic {
        program: &program,
        repository: &repository.to_string_lossy(),
        password: "a password",
    };
    let plan = Plan {
        id: 3,
        host: "annas-laptop",
        paths: &[],
        excludes: &crate::core::excludes::NO_EXCLUDES,
    };
    let runs = Runs::default();
    let run = runs.begin().unwrap();
    cancel(&runs);
    let backed_up = backup(&run, &restic, &plan, true, |_| {});
    assert_eq!(backed_up, Err(RunError::Cancelled));
    assert!(!repository.exists());
    std::fs::remove_dir_all(&work).unwrap();
}

/// the password may still go to the keychain when restic and its run are over
#[test]
fn a_quit_waits_for_what_comes_after_restic_too() {
    let runs = Runs::default();
    let busy = runs.busy();
    assert!(!runs.wait(Duration::from_millis(100)));
    drop(busy);
    assert!(runs.wait(Duration::from_millis(100)));
}

/// a backup without them looked complete: restic says them as json, in every version
#[cfg(unix)]
#[test]
fn a_backup_says_each_file_and_folder_it_could_not_read_once() {
    use std::os::unix::fs::PermissionsExt;
    let program = crate::core::restic::program().expect("restic on the path");
    let work = dir("unread");
    let source = work.join("source");
    let (file, folder, gone) = (
        source.join("file"),
        source.join("folder"),
        work.join("gone"),
    );
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(&file, "x").unwrap();
    std::fs::write(source.join("readable"), "x").unwrap();
    let allow = |mode: u32| {
        for path in [&file, &folder] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    allow(0o000);
    let repository = work.join("repository").to_string_lossy().into_owned();
    let restic = Restic {
        program: &program,
        repository: &repository,
        password: "a password",
    };
    let paths = [&source, &gone].map(|path| path.to_string_lossy().into_owned());
    let plan = Plan {
        id: 3,
        host: "annas-laptop",
        paths: &paths,
        excludes: &crate::core::excludes::NO_EXCLUDES,
    };
    let skipped = Arc::new(Mutex::new(Vec::new()));
    let summary = run_restic(&Runs::default(), &restic, &plan, true, {
        let skipped = skipped.clone();
        move |event| {
            if let RunEvent::Skipped { message } = event {
                skipped.lock().unwrap().push(message);
            }
        }
    });
    allow(0o700);
    assert_eq!(summary.unwrap().files_new, 1);
    let skipped = skipped.lock().unwrap();
    assert_eq!(skipped.len(), 3, "{skipped:?}");
    for path in [&file, &folder, &gone] {
        let path = path.to_string_lossy();
        let said = skipped.iter().filter(|said| said.contains(&*path));
        assert_eq!(said.count(), 1, "{path} in {skipped:?}");
    }
    std::fs::remove_dir_all(&work).unwrap();
}

#[test]
fn one_run_at_a_time() {
    let runs = Runs::default();
    runs.0.starting.store(true, Ordering::SeqCst);
    assert_eq!(
        run_restic(
            &runs,
            &Restic {
                program: std::path::Path::new("restic"),
                repository: "/nowhere",
                password: "p",
            },
            &Plan {
                id: 1,
                host: "h",
                paths: &[],
                excludes: &crate::core::excludes::NO_EXCLUDES,
            },
            false,
            |_| {}
        ),
        Err(RunError::Running)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remembered_password_is_kept_before_restic_creates_backs_up_or_fails() {
    use crate::core::passwords::{Chosen, choose, run_with};
    use sak_desktop_shared::secrets::{Memory, Secrets};
    use zeroize::Zeroizing;

    const ACCOUNT: &str = "https://api.example.org/restic/7/";
    let work = dir("remember");
    let repository = work.join("repository").to_string_lossy().into_owned();
    let program = crate::core::restic::program().expect("restic on the path");
    let memory = Arc::new(Memory::default());
    let passwords = PasswordStore::new(Secrets::new(memory.clone()), |error| panic!("{error}"));
    let entries = || memory.tokens.lock().unwrap().clone();
    let check = crate::core::restic::check(program.clone(), repository.clone(), |command| {
        command.output().map_err(failed)
    });
    let typed = |password: &str| Chosen {
        password: Zeroizing::new(password.to_string()),
        source: Source::Typed,
    };

    // a new repository: kept as the new password when restic creates it, as the kept one after
    let init = {
        let (program, repository, memory) = (program.clone(), repository.clone(), memory.clone());
        move |password: &str| {
            let entries = memory.tokens.lock().unwrap().clone();
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[&format!("{ACCOUNT}#new")], password);
            let restic = Restic {
                program: &program,
                repository: &repository,
                password,
            };
            restic.init()
        }
    };
    let password = typed("a password").password;
    passwords
        .create(ACCOUNT, &password, || false, init, check.clone())
        .await
        .unwrap();
    assert_eq!(entries().len(), 1);
    assert_eq!(entries()[ACCOUNT], "a password");

    // restic refuses a wrong one: not kept, nothing starts
    let not_run = |_: &str| -> Result<(), RunError> { panic!("it ran") };
    let wrong = run_with(
        &passwords,
        ACCOUNT,
        typed("wrong"),
        true,
        check.clone(),
        not_run,
    );
    assert_eq!(wrong.await, Err(RunError::WrongPassword));
    assert_eq!(entries()[ACCOUNT], "a password");

    // a backup that fails after that: its password is kept
    memory.tokens.lock().unwrap().clear();
    let backup = {
        let (program, repository) = (program.clone(), repository.clone());
        let gone = vec![work.join("gone").to_string_lossy().into_owned()];
        move |password: &str| {
            let restic = Restic {
                program: &program,
                repository: &repository,
                password,
            };
            let plan = Plan {
                id: 7,
                host: "annas-laptop",
                paths: &gone,
                excludes: &crate::core::excludes::NO_EXCLUDES,
            };
            run_restic(&Runs::default(), &restic, &plan, false, |_| {})
        }
    };
    let failed_backup = run_with(
        &passwords,
        ACCOUNT,
        typed("a password"),
        true,
        check.clone(),
        backup,
    );
    let failure = failed_backup.await;
    assert!(
        matches!(failure, Err(RunError::Failed { .. })),
        "{failure:?}"
    );
    assert_eq!(entries()[ACCOUNT], "a password");

    // the app ended after the creation: the next use takes the new password and keeps it
    memory.tokens.lock().unwrap().clear();
    let new = format!("{ACCOUNT}#new");
    let left = ("a password", true);
    for (password, taken) in [("wrong", false), left] {
        // no lock held over the await
        memory
            .tokens
            .lock()
            .unwrap()
            .insert(new.clone(), password.to_string());
        let choice = choose(&passwords, ACCOUNT, None, Some(check.clone()))
            .await
            .unwrap();
        assert_eq!(choice.chosen.is_some(), taken, "{password}");
        assert_eq!(entries().contains_key(ACCOUNT), taken, "{password}");
        assert_eq!(entries().contains_key(&new), !taken, "{password}");
    }
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn a_lock_that_a_killed_restic_left_stays_while_it_is_young_and_unlock_removes_it() {
    let program = crate::core::restic::program().expect("restic on the path");
    let work = dir("stale-lock");
    let repository = work.join("repository");
    let restic = Restic {
        program: &program,
        repository: &repository.to_string_lossy(),
        password: "a password",
    };
    restic.init().unwrap();
    let locks = repository.join("locks");
    // as after a shutdown or a power cut: no cancel of sakbackup removed it
    let mut killed = working(&restic, &locks);
    killed.kill().unwrap();
    killed.wait().unwrap();
    assert_eq!(count(&locks), 1);

    let paths = Vec::new();
    let plan = Plan {
        id: 7,
        host: "annas-laptop",
        paths: &paths,
        excludes: &crate::core::excludes::NO_EXCLUDES,
    };
    let keep = Keep {
        last: Some(1),
        ..Keep::default()
    };
    let run = Runs::default().begin().unwrap();
    // young: it may be the lock of a computer of the same host name that prunes now (BK-12)
    let expired = expire(&run, &restic, &plan, &keep);
    let Err(RunError::Locked { age: Some(age), .. }) = expired else {
        panic!("{expired:?}");
    };
    assert!(age < crate::core::restic::LEFT_LOCK_AGE, "{age:?}");
    assert_eq!(count(&locks), 1);
    // restic removes the lock of a process of this host that is gone
    restic.unlock();
    assert_eq!(count(&locks), 0);
    assert_eq!(expire(&run, &restic, &plan, &keep), Ok(0));
    std::fs::remove_dir_all(&work).unwrap();
}

/// a restic whose repository is locked by a lock made `age` ago (as go writes a duration) until
/// `unlock` runs, which removes it only when it is `removable`; each command it got is a line of
/// `calls` in `work`
#[cfg(unix)]
fn locked_restic(work: &std::path::Path, age: &str, removable: bool) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::remove_file(work.join("unlocked"));
    let _ = std::fs::remove_file(work.join("calls"));
    let snapshots = r#"[{"id":"f7dfa4f1aa","short_id":"f7dfa4f1","time":"2026-11-30T10:00:00Z","hostname":"laptop","paths":["/a"],"tags":["sak-plan-7"]}]"#;
    let summary = r#"{"message_type":"summary","files_new":1,"total_files_processed":1,"snapshot_id":"abcd"}"#;
    let script = format!(
        "#!/bin/sh\ncd '{}' || exit 9\necho \"$1\" >> calls\n\
         if [ \"$1\" = unlock ]; then [ {} = 1 ] && touch unlocked; exit 0; fi\n\
         if [ ! -e unlocked ]; then\n\
           echo 'unable to create lock in backend: repository is already locked by PID 7 on laptop by anna (UID 1000, GID 1000)' >&2\n\
           echo 'lock was created at 2026-11-30 13:01:00 ({age} ago)' >&2\n\
           exit 1\nfi\n\
         case \"$1\" in\n\
           snapshots) echo '{snapshots}' ;;\n\
           forget) echo '[{{\"remove\":[{{}}]}}]' ;;\n\
           backup) cat > /dev/null; echo '{summary}' ;;\n\
         esac\n",
        work.display(),
        u8::from(removable)
    );
    let program = work.join("restic");
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    program
}

#[cfg(unix)]
#[test]
fn each_command_unlocks_once_and_tries_again_only_when_the_lock_is_old() {
    let work = dir("locked-once");
    let paths = vec!["/a".to_string()];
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
    let calls = || std::fs::read_to_string(work.join("calls")).unwrap_or_default();
    let target = work.join("target");
    // left: old and removed by unlock; another computer's: old, restic keeps it 30 minutes; young:
    // perhaps in use on a computer of the same host name (BK-12), no unlock
    for (case, age, removable) in [
        ("left", "20m0s", true),
        ("other", "20m0s", false),
        ("young", "2m3.5s", false),
    ] {
        let program = locked_restic(&work, age, removable);
        let restic = Restic {
            program: &program,
            repository: "unused",
            password: "a password",
        };
        // what each command ends with, and the calls of restic for it
        let mut ended: Vec<(String, String)> = Vec::new();
        let mut once = |name: &str, done: Result<(), RunError>| {
            ended.push((format!("{name}: {done:?}"), calls()));
            let _ = std::fs::remove_file(work.join("unlocked"));
            let _ = std::fs::remove_file(work.join("calls"));
        };
        let runs = Runs::default();
        let run = runs.begin().unwrap();
        once(
            "backup",
            backup(&run, &restic, &plan, false, |_| {}).map(|_| ()),
        );
        once("expire", expire(&run, &restic, &plan, &keep).map(|_| ()));
        once(
            "restore",
            crate::core::restore::restore_newest(&run, &restic, &plan, Some(&target)).map(|_| ()),
        );
        once(
            "list",
            crate::core::snapshots::list(&restic, &uncancelled).map(|_| ()),
        );
        drop(run);
        let run = runs.begin().unwrap();
        once(
            "delete",
            run.stoppable(&restic, |output| {
                crate::core::snapshots::forget(&restic, "f7dfa4f1", output)
            }),
        );
        let locked = Err::<(), _>(RunError::Locked {
            by: "PID 7 on laptop".to_string(),
            age: crate::core::restic::go_duration(age),
        });
        let expected: Vec<(String, String)> = match case {
            "left" => vec![
                ("backup: Ok(())", "backup\nunlock\nbackup\n"),
                ("expire: Ok(())", "forget\nunlock\nforget\nprune\n"),
                ("restore: Ok(())", "snapshots\nunlock\nsnapshots\nrestore\n"),
                ("list: Ok(())", "snapshots\nunlock\nsnapshots\n"),
                ("delete: Ok(())", "snapshots\nunlock\nsnapshots\nforget\n"),
            ]
            .into_iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
            // one unlock, which leaves it, and one more try
            "other" => [
                ("backup", "backup\nunlock\nbackup\n"),
                ("expire", "forget\nunlock\nforget\n"),
                ("restore", "snapshots\nunlock\nsnapshots\n"),
                ("list", "snapshots\nunlock\nsnapshots\n"),
                ("delete", "snapshots\nunlock\nsnapshots\n"),
            ]
            .into_iter()
            .map(|(name, said)| (format!("{name}: {locked:?}"), said.to_string()))
            .collect(),
            // no unlock, one try
            _ => [
                ("backup", "backup\n"),
                ("expire", "forget\n"),
                ("restore", "snapshots\n"),
                ("list", "snapshots\n"),
                ("delete", "snapshots\n"),
            ]
            .into_iter()
            .map(|(name, said)| (format!("{name}: {locked:?}"), said.to_string()))
            .collect(),
        };
        assert_eq!(ended, expected, "{case}");
    }
    std::fs::remove_dir_all(&work).unwrap();
}

#[cfg(unix)]
#[test]
fn a_restore_keeps_the_first_files_it_skipped_and_counts_the_others() {
    use std::os::unix::fs::PermissionsExt;
    let work = dir("many-skipped");
    let snapshots = r#"[{"id":"f7dfa4f1aa","short_id":"f7dfa4f1","time":"2026-11-30T10:00:00Z","hostname":"laptop","paths":["/a"],"tags":["sak-plan-7"]}]"#;
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = snapshots ]; then echo '{snapshots}'; exit 0; fi\n\
         i=0\nwhile [ $i -lt 5000 ]; do echo \"ignoring error for /a/$i: permission denied\" >&2; i=$((i+1)); done\n\
         echo 'Fatal: There were 5000 errors' >&2\nexit 1\n"
    );
    let program = work.join("restic");
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let restic = Restic {
        program: &program,
        repository: "unused",
        password: "a password",
    };
    let paths = vec!["/a".to_string()];
    let plan = Plan {
        id: 7,
        host: "laptop",
        paths: &paths,
        excludes: &crate::core::excludes::NO_EXCLUDES,
    };
    let run = Runs::default().begin().unwrap();
    let target = work.join("target");
    let skipped =
        crate::core::restore::restore_newest(&run, &restic, &plan, Some(&target)).unwrap();
    assert_eq!(skipped.first.len(), Skipped::SHOWN);
    assert_eq!(skipped.first[0], "/a/0: permission denied");
    assert_eq!(skipped.first[999], "/a/999: permission denied");
    assert_eq!((skipped.more, skipped.count()), (4000, 5000));
    std::fs::remove_dir_all(&work).unwrap();
}

#[cfg(unix)]
#[test]
fn a_backup_tells_each_path_it_skipped_and_the_window_only_the_first_ones() {
    use std::os::unix::fs::PermissionsExt;
    let work = dir("many-unread");
    let summary = r#"{"message_type":"summary","files_new":1,"total_files_processed":1,"snapshot_id":"abcd"}"#;
    let script = format!(
        "#!/bin/sh\ncat > /dev/null\n\
         i=0\nwhile [ $i -lt 3000 ]; do echo \"{{\\\"message_type\\\":\\\"error\\\",\\\"error\\\":{{\\\"message\\\":\\\"denied\\\"}},\\\"during\\\":\\\"archival\\\",\\\"item\\\":\\\"/a/$i\\\"}}\" >&2; i=$((i+1)); done\n\
         echo '{summary}'\nexit 3\n"
    );
    let program = work.join("restic");
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let restic = Restic {
        program: &program,
        repository: "unused",
        password: "a password",
    };
    let paths = vec!["/a".to_string()];
    let plan = Plan {
        id: 7,
        host: "laptop",
        paths: &paths,
        excludes: &crate::core::excludes::NO_EXCLUDES,
    };
    let (each, window) = (Arc::new(Mutex::new(0)), Arc::new(Mutex::new(Vec::new())));
    let limit = SkippedLimit::default();
    let done = run_restic(&Runs::default(), &restic, &plan, false, {
        let (each, window, limit) = (each.clone(), window.clone(), limit.clone());
        move |event| {
            if matches!(event, RunEvent::Skipped { .. }) {
                *each.lock().unwrap() += 1;
            }
            window.lock().unwrap().extend(limit.pass(event));
        }
    });
    assert_eq!(done.unwrap().snapshot_id, "abcd");
    // the command line says each one
    assert_eq!(*each.lock().unwrap(), 3000);
    let mut window = window.lock().unwrap();
    window.extend(limit.rest());
    let one_by_one = window
        .iter()
        .filter(|event| matches!(event, RunEvent::Skipped { .. }))
        .count();
    assert_eq!(one_by_one, Skipped::SHOWN);
    assert!(matches!(
        window.last(),
        Some(RunEvent::SkippedMore { count: 2000 })
    ));
    std::fs::remove_dir_all(&work).unwrap();
}
