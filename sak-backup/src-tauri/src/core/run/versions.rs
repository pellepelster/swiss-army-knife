//! what sakbackup needs of restic, with each release of `restic-versions.txt` and a local repository,
//! on linux, macOS and windows: what restic says and how it behaves changes between its releases and
//! the systems. Through the functions of core that run restic and read what it says, each feature a
//! test of its own for each release, so a failure names both. `mise run backup:test:restic` runs them,
//! they get the releases themselves (`releases`)

mod releases;

use super::*;
use crate::core::excludes::{Excludes, NO_EXCLUDES};
use crate::core::restic::{MINIMUM, is_supported, uncancelled_taking};
use crate::core::restore::restore_newest;
use crate::core::runs::cancel;
use crate::core::snapshots::{self, Snapshot};
use std::path::{Component, Path, PathBuf};
#[cfg(windows)]
use std::process::Command;

/// the tests of a release, each a feature
macro_rules! features {
    ($version:literal: $($feature:ident),+ $(,)?) => {
        $(
            #[test]
            #[ignore = "gets releases of restic from github, run by mise run backup:test:restic"]
            fn $feature() {
                super::$feature(&super::Local::new($version, stringify!($feature)));
            }
        )+
    };
}

/// the releases, each a module with its tests
macro_rules! versions {
    ($($release:ident = $version:literal),+ $(,)?) => {
        const VERSIONS: &[&str] = &[$($version),+];
        $(
            mod $release {
                features!(
                    $version: backs_up,
                    says_what_it_could_not_read,
                    leaves_out_caches_only_when_asked,
                    refuses_a_wrong_password,
                    lists_and_deletes_snapshots,
                    restores_below_a_folder,
                    restores_where_the_files_were,
                    keeps_a_link_above_the_files,
                    restores_only_what_the_plan_has,
                    says_what_it_could_not_write,
                    restores_a_folder_of_a_snapshot,
                    keeps_the_snapshots_of_each_rule,
                    expires_only_the_snapshots_of_the_plan,
                    says_who_has_the_lock_and_removes_only_one_that_was_left,
                    a_prune_of_another_computer_waits_for_a_backup,
                    a_backup_takes_no_parent_of_another_computer_of_the_name,
                    stops_a_backup,
                    stops_a_restore,
                    stops_a_delete,
                );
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

/// in the unit tests: each release of the file has its tests and its download for every system, and
/// the minimum is one that is tested
#[test]
fn each_release_of_the_file_has_its_tests_and_the_oldest_is_the_minimum() {
    let listed: Vec<(&str, &str)> = releases::all()
        .iter()
        .map(|release| (release.version, release.end))
        .collect();
    let expected: Vec<(&str, &str)> = VERSIONS
        .iter()
        .flat_map(|version| releases::SYSTEMS.map(|(.., end)| (*version, end)))
        .collect();
    assert_eq!(listed, expected);
    assert_eq!(VERSIONS[0], MINIMUM);
    assert!(VERSIONS.iter().all(|version| is_supported(version)));
}

const PASSWORD: &str = "a password";
const HOST: &str = "annas-laptop";

/// a release of restic with a directory of the test, for its repository and the files it backs up;
/// the directory goes at the end, but stays for a look at it when the test failed
struct Local {
    program: PathBuf,
    work: PathBuf,
    repository: String,
    source: PathBuf,
    /// the source as a plan has it
    paths: Vec<String>,
}

impl Drop for Local {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.work);
        }
    }
}

impl Local {
    fn new(version: &str, feature: &str) -> Local {
        let program = releases::program(version);
        // the release it is the test of, never the restic of the machine
        let found = crate::core::checks::version(&program);
        assert_eq!(found.as_deref(), Ok(version), "{}", program.display());

        let id = format!("sak-restic-{version}-{feature}-{}", std::process::id());
        let work = std::env::temp_dir().join(id);
        let _ = std::fs::remove_dir_all(&work);
        let source = work.join("source");
        std::fs::create_dir_all(&source).unwrap();
        Local {
            program,
            repository: text(&work.join("repository")),
            paths: vec![text(&source)],
            source,
            work,
        }
    }

    fn restic(&self) -> Restic<'_> {
        self.with(PASSWORD, &self.repository)
    }

    fn with<'a>(&'a self, password: &'a str, repository: &'a str) -> Restic<'a> {
        Restic {
            program: &self.program,
            repository,
            password,
        }
    }

    fn plan(&self, id: u64) -> Plan<'_> {
        Plan {
            id,
            host: HOST,
            paths: &self.paths,
            excludes: &NO_EXCLUDES,
        }
    }

    fn write(&self, path: &str, content: &str) -> PathBuf {
        let path = self.source.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        path
    }

    /// a backup that must be made, the first one creates the repository
    fn back_up(&self, plan: &Plan) -> RunSummary {
        let (summary, skipped) = self.try_to_back_up(&self.restic(), plan);
        assert_eq!(skipped, Vec::<String>::new());
        summary.unwrap()
    }

    /// how a backup ended, and what it said it left out
    fn try_to_back_up(
        &self,
        restic: &Restic,
        plan: &Plan,
    ) -> (Result<RunSummary, RunError>, Vec<String>) {
        let init = !Path::new(&self.repository).join("config").exists();
        let skipped = Arc::new(Mutex::new(Vec::new()));
        let summary = run_restic(&Runs::default(), restic, plan, init, {
            let skipped = skipped.clone();
            move |event| {
                if let RunEvent::Skipped { message } = event {
                    skipped.lock().unwrap().push(message);
                }
            }
        });
        let skipped = skipped.lock().unwrap().clone();
        (summary, skipped)
    }

    fn ids(&self) -> Vec<String> {
        let listed = snapshots::list(&self.restic(), &uncancelled).unwrap();
        listed.into_iter().map(|snapshot| snapshot.id).collect()
    }

    fn locks(&self) -> PathBuf {
        Path::new(&self.repository).join("locks")
    }

    /// nothing of a stopped run is left, restic finds the repository fine, and the next backup works
    fn assert_works_after_a_stop(&self) {
        assert_eq!(integration::count(&self.locks()), 0);
        let checked = uncancelled(self.restic().command().arg("check")).unwrap();
        let said = String::from_utf8_lossy(&checked.stderr);
        assert!(checked.status.success(), "{said}");
        let next = self.write("next.txt", "next");
        let paths = [text(&next)];
        let plan = Plan {
            paths: &paths,
            ..self.plan(9)
        };
        assert_eq!(self.back_up(&plan).files_new, 1);
    }

    /// `work` in a run that is cancelled once `working` says so, while restic runs
    fn stopped<T: std::fmt::Debug + PartialEq>(
        &self,
        working: impl Fn() -> bool + Send + Sync,
        work: impl FnOnce(&Run) -> Result<T, RunError>,
    ) {
        let runs = Runs::default();
        let run = runs.begin().unwrap();
        let ended = std::sync::atomic::AtomicBool::new(false);
        let result = std::thread::scope(|scope| {
            scope.spawn(|| {
                while !(runs.0.child.lock().unwrap().is_some() && working()) {
                    assert!(!ended.load(Ordering::SeqCst), "it ended before the cancel");
                    std::thread::sleep(Duration::from_millis(2));
                }
                assert!(cancel(&runs), "no restic was stopped");
            });
            let result = work(&run);
            ended.store(true, Ordering::SeqCst);
            result
        });
        assert_eq!(result, Err(RunError::Cancelled));
        assert!(runs.0.child.lock().unwrap().is_none());
        drop(run);
        self.assert_works_after_a_stop();
    }

    /// a file that restic needs a while for; its zeros take next to nothing in the repository
    fn write_long(&self) -> PathBuf {
        let path = self.source.join("long.bin");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(1024 * 1024 * 1024).unwrap();
        path
    }
}

fn text(path: &Path) -> String {
    path.to_str().expect("a path that is text").to_string()
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// the parts of a path in a snapshot: the ones of `C:\Users` are `C` and `Users`
fn parts(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|part| match part {
            Component::Prefix(drive) => Some(
                text(drive.as_os_str().as_ref())
                    .trim_end_matches(':')
                    .into(),
            ),
            Component::Normal(name) => Some(text(name.as_ref())),
            _ => None,
        })
        .collect()
}

/// where a restore below `target` writes `path`
fn below(target: &Path, path: &Path) -> PathBuf {
    parts(path)
        .iter()
        .fold(target.to_path_buf(), |below, part| below.join(part))
}

/// each of `paths` is said once, and nothing else is, but for what restic 0.17.1 says on macOS of the
/// attributes of a folder that it can not read either
fn assert_said(said: &[String], paths: &[&Path]) {
    let of_attributes = |said: &&String| said.starts_with("incomplete metadata for ");
    let said: Vec<&String> = said.iter().filter(|said| !of_attributes(said)).collect();
    assert_eq!(said.len(), paths.len(), "{said:?}");
    for path in paths {
        let path = text(path);
        assert!(
            said.iter().any(|said| said.contains(&path)),
            "{path}: {said:?}"
        );
    }
}

#[cfg(unix)]
fn allow(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn backs_up(local: &Local) {
    local.write("letter.txt", "first");
    local.write("nested/photo ä.jpg", "photo");
    // windows has no file of this name
    local.write(
        if cfg!(windows) {
            "a b.txt"
        } else {
            "a b *.txt"
        },
        "star",
    );
    local.write("left-out.tmp", "no");
    let excludes = Excludes {
        patterns: "# not these\n*.tmp\n".to_string(),
        caches: false,
    };
    let plan = Plan {
        excludes: &excludes,
        ..local.plan(7)
    };
    let first = local.back_up(&plan);
    assert_eq!((first.files_new, first.empty), (3, false));
    assert_eq!(first.snapshot_id.len(), 64);
    assert!(local.restic().init().is_err(), "never created again");

    local.write("letter.txt", "the second one");
    let second = local.back_up(&plan);
    assert_eq!((second.files_new, second.files_changed), (0, 1));
    assert_eq!(second.files_unmodified, 2);
    assert_eq!(local.ids(), [second.snapshot_id, first.snapshot_id]);
}

fn says_what_it_could_not_read(local: &Local) {
    local.write("readable.txt", "x");
    let secret = local.write("secret.txt", "x");
    let gone = local.work.join("gone");
    let paths = [text(&local.source), text(&gone)];
    let plan = Plan {
        paths: &paths,
        ..local.plan(7)
    };
    #[cfg(unix)]
    let (summary, skipped) = {
        let locked = local.source.join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        allow(&secret, 0o000);
        allow(&locked, 0o000);
        let (summary, skipped) = local.try_to_back_up(&local.restic(), &plan);
        allow(&secret, 0o600);
        allow(&locked, 0o700);
        assert_said(&skipped, &[&gone, &secret, &locked]);
        (summary, skipped)
    };
    // a file a program has a lock on, e.g. a database, and one it opened for itself only. restic
    // reads the second one all the same: it is said or it is in the snapshot, never neither
    #[cfg(windows)]
    let (summary, skipped) = {
        use std::os::windows::fs::OpenOptionsExt;
        let exclusive = local.write("exclusive.txt", "exclusive");
        let mut options = std::fs::OpenOptions::new();
        let locked = options.read(true).write(true).open(&secret).unwrap();
        locked.lock().unwrap();
        let mut options = std::fs::OpenOptions::new();
        let open = options.read(true).share_mode(0).open(&exclusive).unwrap();
        for path in [&secret, &exclusive] {
            assert!(std::fs::read(path).is_err(), "{path:?} can be read");
        }
        let (summary, mut skipped) = local.try_to_back_up(&local.restic(), &plan);
        drop((locked, open));
        let before = skipped.len();
        skipped.retain(|said| !said.contains("exclusive.txt"));
        let target = local.work.join("read");
        let run = Runs::default().begin().unwrap();
        let restored = restore_newest(&run, &local.restic(), &plan, Some(&target));
        assert_eq!(restored, Ok(Skipped::default()));
        let in_snapshot = below(&target, &exclusive);
        if skipped.len() == before {
            assert_eq!(read(&in_snapshot), "exclusive");
        } else {
            assert!(!in_snapshot.exists());
        }
        assert!(!below(&target, &secret).exists(), "{summary:?} {skipped:?}");
        assert_said(&skipped, &[&gone, &secret]);
        let others = u64::from(in_snapshot.exists());
        let summary = summary.map(|summary| RunSummary {
            files_new: summary.files_new - others,
            ..summary
        });
        (summary, skipped)
    };
    assert_eq!(summary.unwrap().files_new, 1, "{skipped:?}");

    // no snapshot of nothing, and why as a text, never as json
    let nothing = [text(&gone)];
    let plan = Plan {
        paths: &nothing,
        ..plan
    };
    match local.try_to_back_up(&local.restic(), &plan).0 {
        Err(RunError::Failed { message }) => {
            assert!(message.contains("do not exist"), "{message}");
            assert!(!message.contains('{'), "{message}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(local.ids().len(), 1);
}

fn leaves_out_caches_only_when_asked(local: &Local) {
    local.write("kept.txt", "x");
    let cached = local.write("cache/cached.bin", "x");
    let tag = "Signature: 8a477f597d28d172789f06886806bc55\n";
    local.write("cache/CACHEDIR.TAG", tag);
    for (caches, id) in [(false, 7), (true, 8)] {
        let excludes = Excludes {
            patterns: String::new(),
            caches,
        };
        let plan = Plan {
            excludes: &excludes,
            ..local.plan(id)
        };
        local.back_up(&plan);
        let target = local.work.join(format!("target-{id}"));
        let run = Runs::default().begin().unwrap();
        let restored = restore_newest(&run, &local.restic(), &plan, Some(&target));
        assert_eq!(restored, Ok(Skipped::default()));
        assert_eq!(read(&below(&target, &local.source.join("kept.txt"))), "x");
        assert_eq!(below(&target, &cached).exists(), !caches);
    }
}

fn refuses_a_wrong_password(local: &Local) {
    local.write("letter.txt", "x");
    let plan = local.plan(7);
    let id = local.back_up(&plan).snapshot_id;
    let wrong = local.with("wrong", &local.repository);
    let keep = Keep {
        last: Some(1),
        ..Keep::default()
    };
    let target = local.work.join("target");
    let refused = Err(RunError::WrongPassword);
    assert_eq!(local.try_to_back_up(&wrong, &plan).0.map(|_| ()), refused);
    assert_eq!(wrong.check(uncancelled), refused);
    assert_eq!(snapshots::list(&wrong, &uncancelled).map(|_| ()), refused);
    assert_eq!(snapshots::forget(&wrong, &id, &uncancelled), refused);
    let expired = wrong.expire(&plan, &keep, &uncancelled);
    assert_eq!(expired.map(|_| ()), refused);
    let restored = wrong.restore(&id, None, &[], &target, &uncancelled_taking);
    assert_eq!(restored.map(|_| ()), refused);
    let run = Runs::default().begin().unwrap();
    let restored = restore_newest(&run, &wrong, &plan, Some(&target));
    assert_eq!(restored.map(|_| ()), refused);
    assert!(!target.exists());
    assert_eq!(local.restic().check(uncancelled), Ok(()));
    assert_eq!(local.ids(), [id]);
}

fn lists_and_deletes_snapshots(local: &Local) {
    let restic = local.restic();
    local.write("letter.txt", "first");
    let first = local.back_up(&local.plan(7)).snapshot_id;
    local.write("letter.txt", "the second one");
    let second = local.back_up(&local.plan(7)).snapshot_id;
    let listed: Vec<Snapshot> = snapshots::list(&restic, &uncancelled).unwrap();
    for snapshot in &listed {
        assert_eq!(snapshot.hostname, HOST);
        assert_eq!(snapshot.tags, ["sak", "sak-plan-7"]);
        assert_eq!(snapshot.paths, local.paths);
        assert!(snapshot.id.starts_with(&snapshot.short_id));
    }
    // the newest first
    assert_eq!(local.ids(), [&*second, &*first]);

    // short ids: restic looks for the file of a whole one, 0.16 for a minute
    let unknown = "01234567";
    let forgotten = snapshots::forget(&restic, unknown, &uncancelled);
    assert_eq!(forgotten, Err(RunError::UnknownSnapshot));
    let target = local.work.join("target");
    let restored = restic.restore(unknown, None, &[], &target, &uncancelled_taking);
    assert_eq!(restored, Err(RunError::NoSnapshot));
    assert_eq!(snapshots::forget(&restic, &first, &uncancelled), Ok(()));
    assert_eq!(local.ids(), [second]);
}

/// the files of the plan 7 as its newest snapshot has them, and newer snapshots that a restore of it
/// must not take: one of another plan with the same paths and one made by hand
fn newest_of_the_plan(local: &Local) -> Vec<(PathBuf, &'static str)> {
    let files = [
        ("letter.txt", "newest"),
        ("nested/deep/photo ä.jpg", "photo"),
        ("a b.txt", "space"),
    ];
    local.write("letter.txt", "old");
    local.back_up(&local.plan(7));
    let written = files.map(|(path, content)| (local.write(path, content), content));
    local.back_up(&local.plan(7));
    local.write("letter.txt", "of another plan");
    local.back_up(&local.plan(8));
    local.write("letter.txt", "by hand");
    let mut by_hand = local.restic().command();
    by_hand.args(["backup", "--host", HOST]).arg(&local.source);
    assert!(uncancelled(&mut by_hand).unwrap().status.success());
    written.to_vec()
}

fn restores_below_a_folder(local: &Local) {
    let files = newest_of_the_plan(local);
    let target = local.work.join("a target");
    let run = Runs::default().begin().unwrap();
    let restored = restore_newest(&run, &local.restic(), &local.plan(7), Some(&target));
    assert_eq!(restored, Ok(Skipped::default()));
    for (path, content) in &files {
        assert_eq!(read(&below(&target, path)), *content);
    }
    assert_eq!(std::fs::read_dir(&target).unwrap().count(), 1);
    // the files themselves stay as they are
    assert_eq!(read(&files[0].0), "by hand");

    // a plan without a snapshot does not take the one by hand, of this computer and these paths
    let other = restore_newest(&run, &local.restic(), &local.plan(99), Some(&target));
    assert_eq!(other, Err(RunError::NoSnapshot));
    assert_eq!(read(&below(&target, &files[0].0)), files[0].1);
}

fn restores_where_the_files_were(local: &Local) {
    let files = newest_of_the_plan(local);
    let run = Runs::default().begin().unwrap();
    let restore = || restore_newest(&run, &local.restic(), &local.plan(7), None);
    // all of it was deleted, also the folders
    std::fs::remove_dir_all(&local.source).unwrap();
    assert_eq!(restore(), Ok(Skipped::default()));
    for (path, content) in &files {
        assert_eq!(read(path), *content);
    }

    // one is missing, one is changed, and one that the snapshot does not know stays
    std::fs::remove_file(&files[1].0).unwrap();
    std::fs::write(&files[0].0, "changed since, and longer").unwrap();
    let new = local.write("nested/new.txt", "new");
    assert_eq!(restore(), Ok(Skipped::default()));
    for (path, content) in &files {
        assert_eq!(read(path), *content);
    }
    assert_eq!(read(&new), "new");
    // nothing is written next to it, e.g. below a folder of the drive
    let drive = parts(&local.source)[0].clone();
    assert!(!cfg!(windows) || !Path::new(&format!("{drive}:\\{drive}")).exists());
}

/// a link to another folder, on windows a junction, which needs no rights
fn link(to: &Path, at: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).unwrap();
    #[cfg(windows)]
    {
        let made = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([at, to])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
}

/// restic 0.17 and later replaces it by a folder when the snapshot is restored as a whole, and
/// restores into that one: the files stay as they are, and nothing says so
fn keeps_a_link_above_the_files(local: &Local) {
    let (real, linked) = (local.work.join("real"), local.work.join("linked"));
    std::fs::create_dir_all(real.join("anna/docs")).unwrap();
    link(&real, &linked);
    let is_link = || std::fs::read_link(&linked).is_ok();
    assert!(is_link());
    let file = linked.join("anna/docs/a.txt");
    std::fs::write(&file, "original").unwrap();
    // as `/etc` next to `/home/anna`: the folder of the first one has the link too
    let next_to_it = local.work.join("next-to-it.txt");
    std::fs::write(&next_to_it, "original").unwrap();
    let paths = [&linked.join("anna").join("docs"), &next_to_it].map(|path| text(path));
    let plan = Plan {
        paths: &paths,
        ..local.plan(7)
    };
    local.back_up(&plan);
    let run = Runs::default().begin().unwrap();
    let restore = || restore_newest(&run, &local.restic(), &plan, None);

    std::fs::write(&file, "changed since").unwrap();
    std::fs::write(&next_to_it, "changed since").unwrap();
    assert_eq!(restore(), Ok(Skipped::default()));
    assert_eq!(read(&next_to_it), "original");
    assert!(is_link());
    assert_eq!(read(&real.join("anna/docs/a.txt")), "original");
    // also when only the link is left of it
    std::fs::remove_dir_all(real.join("anna")).unwrap();
    assert_eq!(restore(), Ok(Skipped::default()));
    assert!(is_link());
    assert_eq!(read(&real.join("anna/docs/a.txt")), "original");
}

/// a file, a folder, and names that would be patterns; what is next to them and the folder they are
/// in stay as they are
fn restores_only_what_the_plan_has(local: &Local) {
    // windows has no names with these
    let (name, like_it) = if cfg!(windows) {
        ("[a]b {c} !$HOME ä", "ab {c} !$HOME ä")
    } else {
        ("[a]*b?c\\d {e} !$HOME ä", "aXbYc\\d {e} !$HOME ä")
    };
    let single = local.write("single.txt", "single");
    let nested = local.write("docs/sub/nested.txt", "nested");
    let special = local.write(&format!("{name}/inner.txt"), "special");
    let others = [
        local.write("neighbour.txt", "before"),
        local.write("docs-too/other.txt", "before"),
        local.write(&format!("{like_it}/inner.txt"), "before"),
    ];
    let (docs, named) = (local.source.join("docs"), local.source.join(name));
    #[cfg(unix)]
    {
        allow(&docs, 0o751);
        allow(&local.source, 0o755);
    }
    let paths = [&single, &docs, &named].map(|path| text(path));
    let plan = Plan {
        paths: &paths,
        ..local.plan(7)
    };
    local.back_up(&plan);
    for other in &others {
        std::fs::write(other, "since").unwrap();
    }
    std::fs::write(&single, "changed").unwrap();
    std::fs::remove_dir_all(&docs).unwrap();
    std::fs::remove_dir_all(&named).unwrap();
    #[cfg(unix)]
    allow(&local.source, 0o700);

    let run = Runs::default().begin().unwrap();
    let restored = restore_newest(&run, &local.restic(), &plan, None);
    assert_eq!(restored, Ok(Skipped::default()));
    assert_eq!(read(&single), "single");
    assert_eq!(read(&nested), "nested");
    assert_eq!(read(&special), "special");
    for other in &others {
        assert_eq!(read(other), "since");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        // of what was deleted as it was, of the folder it is in as it is
        assert_eq!((mode(&docs), mode(&local.source)), (0o751, 0o700));
    }
}

fn says_what_it_could_not_write(local: &Local) {
    let letter = local.write("letter.txt", "letter");
    let other = local.write("other.txt", "other");
    local.back_up(&local.plan(7));
    // a folder with files where the file was, which no restic replaces
    std::fs::remove_file(&letter).unwrap();
    let mine = local.write("letter.txt/mine.txt", "mine");
    std::fs::write(&other, "changed").unwrap();
    let run = Runs::default().begin().unwrap();
    let restored = restore_newest(&run, &local.restic(), &local.plan(7), None);
    let not_written = restored.unwrap();
    assert!(!not_written.is_empty());
    let of_letter = |said: &String| said.contains("letter.txt");
    assert!(not_written.first.iter().all(of_letter), "{not_written:?}");
    assert_eq!(read(&other), "other");
    // restic gives the folder the permissions of the file, with which it can not be opened
    #[cfg(unix)]
    allow(&letter, 0o700);
    #[cfg(windows)]
    {
        let mut reset = Command::new("icacls");
        let reset = reset.arg(&letter).args(["/reset", "/T"]).output().unwrap();
        assert!(reset.status.success(), "{reset:?}");
    }
    assert_eq!(read(&mine), "mine");
}

/// as a restore where the files were does it for each drive of windows
fn restores_a_folder_of_a_snapshot(local: &Local) {
    local.write("C/Users/photo.jpg", "photo");
    local.write("d/data.txt", "data");
    let id = local.back_up(&local.plan(7)).snapshot_id;
    let source = parts(&local.source).join("/");
    for (drive, path, content) in [("C", "Users/photo.jpg", "photo"), ("d", "data.txt", "data")] {
        let target = local.work.join(format!("drive-{drive}"));
        let folder = format!("{source}/{drive}");
        let restored =
            local
                .restic()
                .restore(&id, Some(&folder), &[], &target, &uncancelled_taking);
        assert_eq!(restored, Ok(Skipped::default()));
        assert_eq!(read(&target.join(path)), content);
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 1);
    }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), &to).unwrap();
        }
    }
}

fn keeps_the_snapshots_of_each_rule(local: &Local) {
    local.write("letter.txt", "x");
    local.restic().init().unwrap();
    let times = [
        "2025-06-15 08:00:00",
        "2025-06-15 20:00:00",
        "2026-01-10 12:00:00",
        "2026-02-03 12:00:00",
        "2026-02-20 12:00:00",
        // a monday, a wednesday and a thursday of one week
        "2026-03-02 12:00:00",
        "2026-03-04 12:00:00",
        "2026-03-05 10:00:00",
        "2026-03-05 18:00:00",
    ];
    for time in times {
        let mut made = local.restic().command();
        made.args(["backup", "--host", HOST, "--tag", "sak-plan-7"]);
        made.args(["--time", time]).arg(&local.source);
        let made = uncancelled(&mut made).unwrap();
        let said = String::from_utf8_lossy(&made.stderr);
        assert!(made.status.success(), "{said}");
    }
    let keep = Keep::default;
    let newest = "2026-03-05T18";
    for (name, keep, kept) in [
        (
            "last",
            Keep {
                last: Some(2),
                ..keep()
            },
            vec![newest, "2026-03-05T10"],
        ),
        (
            "daily",
            Keep {
                daily: Some(2),
                ..keep()
            },
            vec![newest, "2026-03-04T12"],
        ),
        (
            "weekly",
            Keep {
                weekly: Some(2),
                ..keep()
            },
            vec![newest, "2026-02-20T12"],
        ),
        (
            "monthly",
            Keep {
                monthly: Some(3),
                ..keep()
            },
            vec![newest, "2026-02-20T12", "2026-01-10T12"],
        ),
        (
            "yearly",
            Keep {
                yearly: Some(2),
                ..keep()
            },
            vec![newest, "2025-06-15T20"],
        ),
        (
            "together",
            Keep {
                last: Some(2),
                monthly: Some(2),
                yearly: Some(2),
                ..keep()
            },
            vec![newest, "2026-03-05T10", "2026-02-20T12", "2025-06-15T20"],
        ),
        // more days than there are: also the oldest one, which a day that is over would not keep
        (
            "more",
            Keep {
                daily: Some(30),
                ..keep()
            },
            vec![
                newest,
                "2026-03-04T12",
                "2026-03-02T12",
                "2026-02-20T12",
                "2026-02-03T12",
                "2026-01-10T12",
                "2025-06-15T20",
                "2025-06-15T08",
            ],
        ),
    ] {
        let copied = local.work.join(name);
        copy(Path::new(&local.repository), &copied);
        let copied = text(&copied);
        let restic = local.with(PASSWORD, &copied);
        let removed = restic.expire(&local.plan(7), &keep, &uncancelled);
        assert_eq!(removed, Ok(times.len() - kept.len()), "{name}");
        let left = snapshots::list(&restic, &uncancelled).unwrap();
        let left: Vec<&str> = left.iter().map(|snapshot| &snapshot.time[..13]).collect();
        assert_eq!(left, kept, "{name}");
    }
}

fn expires_only_the_snapshots_of_the_plan(local: &Local) {
    let restic = local.restic();
    local.write("letter.txt", "x");
    let other = local.back_up(&local.plan(8)).snapshot_id;
    let mut by_hand = restic.command();
    by_hand.args(["backup", "--host", HOST]).arg(&local.source);
    assert!(uncancelled(&mut by_hand).unwrap().status.success());
    let by_hand = local.ids()[0].clone();
    // one from before the tag `sak`
    let mut before_the_tag = restic.command();
    before_the_tag.args(["backup", "--host", HOST, "--tag", "sak-plan-7"]);
    before_the_tag.arg(&local.source);
    assert!(uncancelled(&mut before_the_tag).unwrap().status.success());
    local.back_up(&local.plan(7));
    let newest = local.back_up(&local.plan(7)).snapshot_id;
    let keep = Keep {
        last: Some(1),
        ..Keep::default()
    };
    let expired = restic.expire(&local.plan(7), &keep, &uncancelled);
    assert_eq!(expired, Ok(2));
    assert_eq!(local.ids(), [newest, by_hand, other]);
    let expired = restic.expire(&local.plan(7), &keep, &uncancelled);
    assert_eq!(expired, Ok(0));
}

fn says_who_has_the_lock_and_removes_only_one_that_was_left(local: &Local) {
    let restic = local.restic();
    local.write("letter.txt", "x");
    let plan = local.plan(7);
    local.back_up(&plan);
    let id = local.back_up(&plan).snapshot_id;
    let keep = Keep {
        last: Some(1),
        ..Keep::default()
    };
    let mut working = integration::working(&restic, &local.locks());
    let by_working = format!("PID {} on ", working.id());
    for result in [
        restic.expire(&plan, &keep, &uncancelled).map(|_| ()),
        snapshots::forget(&restic, &id, &uncancelled),
    ] {
        match result {
            Err(RunError::Locked { by, .. }) => assert!(by.starts_with(&by_working), "{by}"),
            other => panic!("{other:?}"),
        }
    }
    restic.unlock();
    assert_eq!(
        integration::count(&local.locks()),
        1,
        "the one in use stays"
    );
    working.kill().unwrap();
    working.wait().unwrap();
    // windows has a process until nobody has a handle of it any more, also one that ended
    drop(working);
    assert_eq!(
        integration::count(&local.locks()),
        1,
        "the killed one left it"
    );
    restic.unlock();
    assert_eq!(integration::count(&local.locks()), 0);
    assert_eq!(restic.expire(&plan, &keep, &uncancelled), Ok(1));
}

/// `restic check` finds the repository whole
fn check(local: &Local) {
    let checked = uncancelled(local.restic().command().arg("check")).unwrap();
    let said = String::from_utf8_lossy(&checked.stderr);
    assert!(checked.status.success(), "{said}");
}

/// the expiry of another computer, with its prune, while a backup goes on (backup test 1): restic
/// locks it out, sakbackup does not take the young lock for one that was left (BK-12, DA-83), the
/// backup ends, and the repository is whole before and after the prune that follows
fn a_prune_of_another_computer_waits_for_a_backup(local: &Local) {
    let restic = local.restic();
    local.write("letter.txt", "x");
    let other = Plan {
        id: 8,
        host: "bens-desktop",
        ..local.plan(8)
    };
    local.back_up(&other);
    local.write("letter.txt", "y");
    local.back_up(&other);
    let before = local.ids();
    let keep = Keep {
        last: Some(1),
        ..Keep::default()
    };
    // long enough for an expiry next to it; zeros take next to nothing on the disk and in the repository
    let long = local.source.join("long.bin");
    std::fs::File::create(&long)
        .unwrap()
        .set_len(8 * 1024 * 1024 * 1024)
        .unwrap();
    let plan = local.plan(7);
    let (backed_up, expired) = std::thread::scope(|scope| {
        let backup = scope.spawn(|| run_restic(&Runs::default(), &restic, &plan, false, |_| {}));
        // the backup has its lock
        while integration::count(&local.locks()) == 0 {
            if backup.is_finished() {
                panic!("the backup ended before the prune: {:?}", backup.join());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let expired = restic.expire(&other, &keep, &uncancelled);
        (backup.join().unwrap(), expired)
    });
    match expired {
        Err(RunError::Locked { age: Some(age), .. }) => {
            assert!(age < crate::core::restic::LEFT_LOCK_AGE, "{age:?}")
        }
        other => panic!("{other:?}"),
    }
    let backed_up = backed_up.unwrap();
    let after = local.ids();
    assert_eq!(after.len(), before.len() + 1, "{after:?}");
    assert!(after.contains(&backed_up.snapshot_id));
    check(local);
    // after the backup the prune goes on, and keeps the snapshot of the backup
    assert_eq!(restic.expire(&other, &keep, &uncancelled), Ok(1));
    assert!(local.ids().contains(&backed_up.snapshot_id));
    check(local);
}

/// two computers of one host name with the same paths (BK-12): restic gets the host of each
/// (core/machine.rs: restic_host), so the backup of one never takes a snapshot of the other as its
/// parent, whose files it would take without reading them when they look the same
fn a_backup_takes_no_parent_of_another_computer_of_the_name(local: &Local) {
    use crate::core::machine::restic_host;
    local.write("letter.txt", "x");
    let host_a = restic_host("annas-laptop", "aaaaaaaa000000000000000000000000");
    let host_b = restic_host("annas-laptop", "bbbbbbbb000000000000000000000000");
    let computer = |id, host| Plan {
        id,
        host,
        ..local.plan(id)
    };
    let a1 = local.back_up(&computer(7, &host_a)).snapshot_id;
    let b1 = local.back_up(&computer(8, &host_b)).snapshot_id;
    let a2 = local.back_up(&computer(7, &host_a)).snapshot_id;
    let listed = uncancelled(local.restic().command().args(["snapshots", "--json"])).unwrap();
    let snapshots: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    let parent = |id: &str| {
        snapshots
            .as_array()
            .unwrap()
            .iter()
            .find(|snapshot| snapshot["id"] == id)
            .map(|snapshot| snapshot["parent"].as_str().map(String::from))
            .unwrap()
    };
    assert_eq!(
        parent(&b1),
        None,
        "the other computer took a1 as the parent of b1"
    );
    assert_eq!(parent(&a2), Some(a1.clone()), "a2 is no child of a1");
}

fn stops_a_backup(local: &Local) {
    local.write("letter.txt", "x");
    let first = local.back_up(&local.plan(7)).snapshot_id;
    // more than restic reads before it tells its progress (RESTIC_PROGRESS_FPS), also on a fast
    // computer; zeros take next to nothing on the disk and in the repository
    let long = local.write_long();
    std::fs::File::options()
        .write(true)
        .open(&long)
        .unwrap()
        .set_len(8 * 1024 * 1024 * 1024)
        .unwrap();
    // restic has read a part of the file
    let reads = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = reads.clone();
    local.stopped(
        || reads.load(Ordering::SeqCst),
        |run| {
            backup(run, &local.restic(), &local.plan(7), false, move |event| {
                if matches!(event, RunEvent::Progress { bytes_done, .. } if bytes_done > 1024) {
                    seen.store(true, Ordering::SeqCst);
                }
            })
        },
    );
    assert_eq!(local.ids().last(), Some(&first));
    assert_eq!(
        local.ids().len(),
        2,
        "the first one and the one after the stop"
    );
    assert!(long.exists());
}

fn stops_a_restore(local: &Local) {
    let long = local.write_long();
    local.back_up(&local.plan(7));
    let target = local.work.join("target");
    let restored = below(&target, &long);
    // restic writes the file
    local.stopped(
        || restored.exists(),
        |run| restore_newest(run, &local.restic(), &local.plan(7), Some(&target)),
    );
}

fn stops_a_delete(local: &Local) {
    let restic = local.restic();
    local.write("letter.txt", "x");
    let kept = local.back_up(&local.plan(7)).snapshot_id;
    local.write("letter.txt", "the second one");
    let deleted = local.back_up(&local.plan(7)).snapshot_id;
    // restic has its lock, which it checks for 200 ms before it removes anything
    local.stopped(
        || integration::count(&local.locks()) > 0,
        |run| {
            run.stoppable(&restic, |output| {
                snapshots::forget(&restic, &deleted, output)
            })
        },
    );
    assert!(local.ids().contains(&kept));
    // it may be gone already
    let again = snapshots::forget(&restic, &deleted, &uncancelled);
    assert!(
        matches!(again, Ok(()) | Err(RunError::UnknownSnapshot)),
        "{again:?}"
    );
    assert!(!local.ids().contains(&deleted));
}
