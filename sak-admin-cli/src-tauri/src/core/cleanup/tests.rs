use super::*;
use crate::core::instances::Instance;
use sak_desktop_shared::encoding::random_hex;

fn temp_dir() -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("sakadmin-cleanup-{}", random_hex::<16>().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    dir
}

/// a runtime with the containers of the file `containers`, one a line: `<instance> <id>`; it writes
/// what it is called with to `calls`, and fails while there is a file `fails`
#[cfg(unix)]
fn fake_runtime(dir: &Path) -> String {
    use std::os::unix::fs::PermissionsExt;
    let program = dir.join("runtime");
    let script = r#"#!/bin/sh
cd "$(dirname "$0")"
echo "$@" >> calls
[ -e fails ] && { echo "no answer" >&2; exit 1; }
if [ "$1" = ps ]; then
  for last; do :; done
  sed -n "s/^${last##*=} //p" containers
else
  sed -i.bak "/ $3\$/d" containers
fi
"#;
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    program.to_string_lossy().into_owned()
}

#[cfg(unix)]
#[test]
fn what_a_killed_sakadmin_left_goes_and_nothing_else() {
    let dir = temp_dir();
    let runtime = fake_runtime(&dir);
    let (locks, base, sak) = (dir.join("instances"), dir.join("run"), dir.join("sak"));
    let backups = sak.join("alpha").join("backups");
    std::fs::create_dir(&base).unwrap();
    std::fs::create_dir_all(&backups).unwrap();
    let (killed, running) = (
        Instance::register(&locks).unwrap(),
        Instance::register(&locks).unwrap(),
    );
    let (ended, running_id) = (killed.id.clone(), running.id.clone());
    for instance in [&killed, &running] {
        instance.uses(&runtime).unwrap();
        // nothing but the runtimes of sakadmin is run, whatever a file says
        instance.uses("/bin/false").unwrap();
    }
    // a third one is of another machine: there is no file of it here
    let elsewhere = "c".repeat(32);
    let containers = format!("{ended} one\n{ended} two\n{running_id} three\n{elsewhere} four\n");
    std::fs::write(dir.join("containers"), containers).unwrap();
    let left = |id: &str| {
        (
            base.join(format!("sakadmin-run-{id}-1")),
            backups.join(format!("alpha-20261029T080000Z.age.sak.{id}.partial")),
        )
    };
    for id in [&ended, &running_id, &elsewhere] {
        std::fs::create_dir(left(id).0).unwrap();
        std::fs::write(left(id).1, "data").unwrap();
    }
    let finished = backups.join("alpha-20261028T080000Z.age.sak");
    std::fs::write(&finished, "data").unwrap();
    drop(killed);
    let clean_up = || {
        clean_up_in(
            &locks,
            &[&runtime],
            std::slice::from_ref(&base),
            Some(sak.clone()),
        )
    };
    let lock = locks.join(format!("{ended}.lock"));

    // a runtime that does not answer keeps the containers and the lock for the next time
    std::fs::write(dir.join("fails"), "").unwrap();
    assert_eq!(clean_up(), ["no answer"]);
    assert!(lock.exists());
    assert!(!left(&ended).0.exists(), "its secrets go all the same");
    std::fs::remove_file(dir.join("fails")).unwrap();

    assert_eq!(clean_up(), Vec::<String>::new());
    let containers = std::fs::read_to_string(dir.join("containers")).unwrap();
    assert_eq!(
        containers,
        format!("{running_id} three\n{elsewhere} four\n")
    );
    assert!(!lock.exists());
    assert!(!left(&ended).0.exists() && !left(&ended).1.exists());
    for id in [&running_id, &elsewhere] {
        assert!(left(id).0.exists() && left(id).1.exists(), "{id}");
    }
    assert!(finished.exists());
    let calls = std::fs::read_to_string(dir.join("calls")).unwrap();
    assert!(
        !calls.contains(&running_id) && !calls.contains(&elsewhere),
        "{calls}"
    );
    assert!(
        calls.contains(&format!(
            "ps --all --quiet --no-trunc --filter label=sak.pelle.io/component=sakadmin \
             --filter label=sak.pelle.io/instance={ended}"
        )),
        "{calls}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// with the real runtimes, skipped without the image of the tools
/// (`mise run admin-cli:test:integration`)
#[cfg(unix)]
mod integration {
    use super::*;
    use crate::core::container::{Purpose, image, run_arguments};
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};

    const HELPER: &str = "SAK_TEST_HELPER";

    fn runtimes() -> Vec<&'static str> {
        let with_image = |runtime: &&&str| {
            Command::new(runtime)
                .args(["image", "inspect", image()])
                .output()
                .is_ok_and(|output| output.status.success())
        };
        let found: Vec<_> = RUNTIMES.iter().filter(with_image).copied().collect();
        if found.is_empty() {
            eprintln!("no runtime with {}, skipped", image());
        }
        found
    }

    /// another sakadmin: this test program, which runs only `sakadmin_of_a_test` with a container of
    /// `kind`; its id
    fn sakadmin(locks: &Path, runtime: &str, kind: &str) -> (Child, String) {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "--nocapture"])
            .arg("core::cleanup::tests::integration::sakadmin_of_a_test")
            .env("SAK_TEST_INSTANCES", locks)
            .env(HELPER, format!("{runtime} {kind}"))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let id = BufReader::new(child.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok)
            .find_map(|line| line.split_once("instance=").map(|(_, id)| id.to_string()));
        match id {
            Some(id) => (child, id),
            None => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the other sakadmin did not start its container");
            }
        }
    }

    /// no test of its own: what `sakadmin` runs
    #[test]
    fn sakadmin_of_a_test() {
        let Ok(helper) = std::env::var(HELPER) else {
            return;
        };
        let (runtime, kind) = helper.split_once(' ').unwrap();
        let _session = match kind {
            "session" => Some(crate::core::ssh::tests::start_agent(runtime)),
            // one that does not end with its sakadmin
            _ => {
                let status = Command::new(runtime)
                    .args(run_arguments(runtime, Purpose::Provisioning).unwrap())
                    .args(["-d", image(), "sleep", "300"])
                    .stdout(Stdio::null())
                    .status()
                    .unwrap();
                assert!(status.success());
                None
            }
        };
        println!("\ninstance={}", instances::id().unwrap());
        std::thread::sleep(Duration::from_secs(120));
    }

    fn containers(runtime: &str, id: &str) -> usize {
        container::of_instance(runtime, id).unwrap().len()
    }

    #[test]
    fn the_container_of_a_killed_sakadmin_goes_the_one_of_another_stays() {
        for runtime in runtimes() {
            let dir = temp_dir();
            let locks = dir.join("instances");
            let (mut killed, ended) = sakadmin(&locks, runtime, "other");
            let (mut running, other) = sakadmin(&locks, runtime, "other");
            let clean_up = || clean_up_in(&locks, RUNTIMES, &[], None);
            let mut seen = Vec::new();
            seen.push((
                clean_up(),
                containers(runtime, &ended),
                containers(runtime, &other),
            ));
            killed.kill().unwrap();
            killed.wait().unwrap();
            // it does not go by itself
            seen.push((
                Vec::new(),
                containers(runtime, &ended),
                containers(runtime, &other),
            ));
            seen.push((
                clean_up(),
                containers(runtime, &ended),
                containers(runtime, &other),
            ));
            running.kill().unwrap();
            running.wait().unwrap();
            seen.push((
                clean_up(),
                containers(runtime, &ended),
                containers(runtime, &other),
            ));
            let none = Vec::new;
            assert_eq!(
                seen,
                [
                    (none(), 1, 1),
                    (none(), 1, 1),
                    (none(), 0, 1),
                    (none(), 0, 0)
                ]
            );
            assert_eq!(std::fs::read_dir(&locks).unwrap().count(), 0);
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn the_container_of_a_session_ends_with_its_killed_sakadmin() {
        for runtime in runtimes() {
            let dir = temp_dir();
            let (mut killed, id) = sakadmin(&dir.join("instances"), runtime, "session");
            assert_eq!(containers(runtime, &id), 1);
            killed.kill().unwrap();
            killed.wait().unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            while containers(runtime, &id) > 0 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(100));
            }
            let left = containers(runtime, &id);
            // without a cleanup; this one only tidies up after a failure
            clean_up_in(&dir.join("instances"), RUNTIMES, &[], None);
            assert_eq!(left, 0);
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
}
