//! what sakbackup needs of restic, with each release of `restic-versions.txt` and a local repository:
//! what it says and how it behaves changes between them. Through the functions of core that run
//! restic and read what it says; they run by `mise run backup:test:restic`, which gets the releases

use super::*;
use crate::core::excludes::Excludes;
use crate::core::restic::{MINIMUM, is_supported};
use crate::core::snapshots;
use std::path::Path;

/// a test of each release by its name, so that they run at the same time and a failure names its
/// release, and the list of them
macro_rules! versions {
    ($($test:ident = $version:literal),+ $(,)?) => {
        const VERSIONS: &[&str] = &[$($version),+];
        $(
            #[cfg(unix)]
            #[test]
            #[ignore = "needs the releases of restic, run by mise run backup:test:restic"]
            fn $test() {
                works_with($version);
            }
        )+
    };
}

versions!(
    restic_0_16_0 = "0.16.0",
    restic_0_16_4 = "0.16.4",
    restic_0_17_1 = "0.17.1",
    restic_0_18_0 = "0.18.0",
    restic_0_18_1 = "0.18.1",
    restic_0_19_1 = "0.19.1",
    restic_0_20_0 = "0.20.0",
);

/// in the unit tests: no release of the file is left out, and the minimum is one that is tested
#[test]
fn each_release_of_the_file_has_its_test_and_the_oldest_is_the_minimum() {
    let file = include_str!("../../../../restic-versions.txt");
    let listed: Vec<&str> = file
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let mut columns = line.splitn(3, ' ');
            let version = columns.next().unwrap();
            let checksum = columns.next().unwrap();
            assert!(checksum.len() == 64 && checksum.chars().all(|c| c.is_ascii_hexdigit()));
            assert!(!columns.next().unwrap().is_empty(), "{version}");
            version
        })
        .collect();
    assert_eq!(listed, VERSIONS);
    assert_eq!(VERSIONS[0], MINIMUM);
    assert!(VERSIONS.iter().all(|version| is_supported(version)));
}

/// a directory of its own that goes at the end, also with what it holds that can not be read
#[cfg(unix)]
struct Work(PathBuf);

#[cfg(unix)]
impl Drop for Work {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(unix)]
fn allow(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(unix)]
fn works_with(version: &str) {
    let releases = std::env::var("SAK_TEST_RESTIC").expect("run by mise run backup:test:restic");
    let program = Path::new(&releases).join(version).join("restic");
    // the release it is the test of, never the restic of the machine
    let found = crate::core::checks::version(&program);
    assert_eq!(found.as_deref(), Ok(version), "{}", program.display());

    let id = format!("sak-restic-{version}-{}", std::process::id());
    let work = Work(std::env::temp_dir().join(id));
    let _ = std::fs::remove_dir_all(&work.0);
    let source = work.0.join("source");
    std::fs::create_dir_all(source.join("C/Users")).unwrap();
    for (path, content) in [
        ("letter.txt", "first"),
        ("C/Users/photo.jpg", "photo"),
        ("a b *.txt", "star"),
        ("left-out.tmp", "no"),
    ] {
        std::fs::write(source.join(path), content).unwrap();
    }
    let repository = work.0.join("repository");
    let repository_url = repository.to_string_lossy().into_owned();
    let with = |password| Restic {
        program: &program,
        repository: &repository_url,
        password,
    };
    let (restic, wrong) = (with("a password"), with("wrong"));
    let excludes = Excludes {
        patterns: "# not these\n*.tmp\n".to_string(),
        caches: false,
    };
    let gone = work.0.join("gone");
    let paths = [&source, &gone].map(|path| path.to_string_lossy().into_owned());
    let plan = Plan {
        id: 7,
        host: "annas-laptop",
        paths: &paths,
        excludes: &excludes,
    };
    let skipped = Arc::new(Mutex::new(Vec::new()));
    let back_up = |restic: &Restic, plan: &Plan, init| {
        skipped.lock().unwrap().clear();
        let skipped = skipped.clone();
        run_restic(&Runs::default(), restic, plan, init, move |event| {
            if let RunEvent::Skipped { message } = event {
                skipped.lock().unwrap().push(message);
            }
        })
    };
    // each once, and nothing else
    let assert_skipped = |expected: &[&Path]| {
        let skipped = skipped.lock().unwrap();
        assert_eq!(skipped.len(), expected.len(), "{skipped:?}");
        for path in expected {
            let path = path.to_string_lossy();
            assert!(
                skipped.iter().any(|said| said.contains(&*path)),
                "{path}: {skipped:?}"
            );
        }
    };

    // a new repository, its first backup, without the excludes and a path that is not there
    let first = back_up(&restic, &plan, true).unwrap();
    assert_eq!((first.files_new, first.empty), (3, false));
    assert_eq!(first.snapshot_id.len(), 64);
    assert_skipped(&[&gone]);
    assert!(restic.init().is_err(), "never created again");

    // a file and a folder it can not read: a snapshot, and both are said
    std::fs::write(source.join("letter.txt"), "second").unwrap();
    let (secret, locked) = (source.join("secret.txt"), source.join("locked"));
    std::fs::write(&secret, "x").unwrap();
    std::fs::create_dir_all(&locked).unwrap();
    allow(&secret, 0o000);
    allow(&locked, 0o000);
    let second = back_up(&restic, &plan, false);
    allow(&secret, 0o600);
    allow(&locked, 0o700);
    let second = second.unwrap();
    assert_eq!((second.files_new, second.files_changed), (0, 1));
    assert_skipped(&[&gone, &secret, &locked]);

    // no snapshot of nothing, and why as a text, never as json
    let nothing = [gone.to_string_lossy().into_owned()];
    let of_nothing = Plan {
        paths: &nothing,
        ..plan
    };
    match back_up(&restic, &of_nothing, false) {
        Err(RunError::Failed { message }) => {
            assert!(message.contains("do not exist"), "{message}");
            assert!(!message.contains('{'), "{message}");
        }
        other => panic!("{other:?}"),
    }

    // a wrong password, by every command
    let keep = Keep {
        last: Some(1),
        ..Keep::default()
    };
    let refused = Err(RunError::WrongPassword);
    let target = work.0.join("refused");
    assert_eq!(back_up(&wrong, &plan, false).map(|_| ()), refused);
    assert_eq!(wrong.check(uncancelled), refused);
    assert_eq!(snapshots::list(&wrong, &uncancelled).map(|_| ()), refused);
    let restored = wrong.restore(&first.snapshot_id, None, &target, &uncancelled);
    assert_eq!(restored.map(|_| ()), refused);
    let forgotten = snapshots::forget(&wrong, &first.snapshot_id, &uncancelled);
    assert_eq!(forgotten, refused);
    let expired = wrong.expire(&plan, &keep, &uncancelled);
    assert_eq!(expired.map(|_| ()), refused);
    assert_eq!(restic.check(uncancelled), Ok(()));

    // the snapshots, the newest first
    let listed = snapshots::list(&restic, &uncancelled).unwrap();
    let ids = |listed: &[snapshots::Snapshot]| -> Vec<String> {
        listed.iter().map(|snapshot| snapshot.id.clone()).collect()
    };
    assert_eq!(ids(&listed), [&*second.snapshot_id, &*first.snapshot_id]);
    for snapshot in &listed {
        assert_eq!(snapshot.hostname, "annas-laptop");
        assert_eq!(snapshot.tags, ["sak", "sak-plan-7"]);
        assert_eq!(snapshot.paths, [source.to_string_lossy()]);
    }

    // a restore below a folder has the whole paths, the one of a folder only what is in it
    let below = work.0.join("below");
    let restored = restic.restore(&first.snapshot_id, None, &below, &uncancelled);
    assert_eq!(restored, Ok(vec![]));
    let inside = below.join(source.strip_prefix("/").unwrap());
    let read = |path: PathBuf| std::fs::read_to_string(path).unwrap();
    assert_eq!(read(inside.join("letter.txt")), "first");
    assert_eq!(read(inside.join("a b *.txt")), "star");
    assert!(!inside.join("left-out.tmp").exists());
    let drive = work.0.join("drive");
    let folder = format!("{}/C", source.strip_prefix("/").unwrap().display());
    let restored = restic.restore(&first.snapshot_id, Some(&folder), &drive, &uncancelled);
    assert_eq!(restored, Ok(vec![]));
    assert_eq!(read(drive.join("Users/photo.jpg")), "photo");
    assert_eq!(std::fs::read_dir(&drive).unwrap().count(), 1);

    // where the files were: what it can not write is said, the others are restored
    std::fs::write(source.join("a b *.txt"), "changed").unwrap();
    let letter = source.join("letter.txt");
    std::fs::remove_file(&letter).unwrap();
    std::fs::create_dir_all(letter.join("mine")).unwrap();
    let restored = restic.restore(&second.snapshot_id, None, Path::new("/"), &uncancelled);
    let not_written = restored.unwrap();
    assert!(!not_written.is_empty());
    let of_letter = |said: &String| said.contains("letter.txt");
    assert!(not_written.iter().all(of_letter), "{not_written:?}");
    assert_eq!(read(source.join("a b *.txt")), "star");
    allow(&letter, 0o700);
    assert!(letter.join("mine").is_dir());

    // a snapshot that is not there
    // a short id: restic looks for the file of a whole one, 0.16 for a minute
    let unknown = "01234567";
    let restored = restic.restore(unknown, None, &target, &uncancelled);
    assert_eq!(restored, Err(RunError::NoSnapshot));
    let forgotten = snapshots::forget(&restic, unknown, &uncancelled);
    assert_eq!(forgotten, Err(RunError::UnknownSnapshot));
    assert!(!target.exists());

    // the expiry of a plan removes only its own snapshots, also one from before the tag `sak`
    let other = Plan { id: 8, ..plan };
    let others = back_up(&restic, &other, false).unwrap();
    let mut before_the_tag = restic.command();
    before_the_tag.args(["backup", "--host", plan.host, "--tag", "sak-plan-7"]);
    let made = before_the_tag.arg(source.join("C")).output().unwrap();
    assert!(made.status.success());
    let third = back_up(&restic, &plan, false).unwrap();
    assert_eq!(restic.expire(&plan, &keep, &uncancelled), Ok(3));
    let left = snapshots::list(&restic, &uncancelled).unwrap();
    assert_eq!(ids(&left), [&*third.snapshot_id, &*others.snapshot_id]);
    let deleted = snapshots::forget(&restic, &others.snapshot_id, &uncancelled);
    assert_eq!(deleted, Ok(()));
    let left = snapshots::list(&restic, &uncancelled).unwrap();
    assert_eq!(ids(&left), [&*third.snapshot_id]);

    // a lock of a restic that works: said with its process, and `unlock` leaves it; the one it
    // leaves when it is killed goes
    let locks = repository.join("locks");
    let mut working = integration::working(&restic, &locks);
    let by_working = format!("PID {} on ", working.id());
    let is_locked = |result: Result<(), RunError>| match result {
        Err(RunError::Locked { by }) => assert!(by.starts_with(&by_working), "{by}"),
        other => panic!("{other:?}"),
    };
    back_up(&restic, &other, false).unwrap();
    is_locked(restic.expire(&other, &keep, &uncancelled).map(|_| ()));
    is_locked(snapshots::forget(&restic, &third.snapshot_id, &uncancelled));
    restic.unlock();
    assert_eq!(integration::count(&locks), 1);
    working.kill().unwrap();
    working.wait().unwrap();
    assert_eq!(integration::count(&locks), 1, "the killed one leaves it");
    restic.unlock();
    assert_eq!(integration::count(&locks), 0);
    let checked = uncancelled(restic.command().arg("check")).unwrap();
    let said = String::from_utf8_lossy(&checked.stderr);
    assert!(checked.status.success(), "{said}");
}
