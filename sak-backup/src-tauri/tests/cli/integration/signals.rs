//! Ctrl-C and the signals that end a program, with the restic of the machine made slow

use super::*;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;

/// an instance whose restic is slow: `backup` and `restore` by its own limits of the
/// network, `forget` waits and `init` starts late. Each start of it is a line of `calls`: its process and command
struct Slow {
    instance: Instance,
    documents: PathBuf,
}

impl Slow {
    fn new(test: &str) -> Slow {
        let instance = Instance::start(test);
        let documents = instance.work.join("documents");
        folder(&documents);
        instance.back_up("documents", "my-backups", &documents);
        // what the slow backup has to send
        let mut random = vec![0u8; 24 * 1024 * 1024];
        getrandom::fill(&mut random).unwrap();
        std::fs::write(documents.join("new.bin"), random).unwrap();
        instance.run(&["plan", "set", "documents", "--exclude", "left-out"]);

        let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join("restic"))
            .find(|program| program.is_file())
            .expect("restic on the path");
        let bin = instance.work.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(instance.work.join("tmp")).unwrap();
        let script = format!(
            "#!/bin/sh\necho \"$$ $1\" >> '{}'\ncase \"$1\" in\n\
                     backup|restore) exec '{real}' --limit-upload 64 --limit-download 64 \"$@\";;\n\
                     forget) exec sleep 60;;\ninit) sleep 2;;\nesac\nexec '{real}' \"$@\"\n",
            instance.work.join("calls").display(),
            real = real.display(),
        );
        let program = bin.join("restic");
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        Slow {
            instance,
            documents,
        }
    }

    /// sakbackup with the slow restic, in a process group of its own as a shell starts it;
    /// `ignoring` is a signal it is started to ignore, as nohup does
    fn start(&self, ignoring: Option<&str>, args: &[&str]) -> Child {
        let work = &self.instance.work;
        let port = self.instance.backend.as_ref().unwrap().port;
        let sakbackup = sakbackup_command(work, port, &self.instance.token, REPO_PASSWORD, args);
        let mut command = match ignoring {
            None => sakbackup,
            Some(signal) => {
                let mut shell = Command::new("sh");
                shell
                    .args(["-c", &format!("trap '' {signal}; exec \"$0\" \"$@\"")])
                    .arg(sakbackup.get_program())
                    .args(sakbackup.get_args());
                for (name, value) in sakbackup.get_envs() {
                    match value {
                        Some(value) => shell.env(name, value),
                        None => shell.env_remove(name),
                    };
                }
                shell
            }
        };
        let path = std::env::var("PATH").unwrap();
        command
            .env("PATH", format!("{}:{path}", work.join("bin").display()))
            .env("TMPDIR", work.join("tmp"))
            .env("LANG", "C")
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    fn calls(&self) -> Vec<(i32, String)> {
        std::fs::read_to_string(self.instance.work.join("calls"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let (process, command) = line.split_once(' ')?;
                Some((process.parse().ok()?, command.to_string()))
            })
            .collect()
    }

    fn locks(&self) -> usize {
        self.instance
            .restic_dirs()
            .iter()
            .filter_map(|dir| std::fs::read_dir(dir.join("locks")).ok())
            .flat_map(|locks| locks.filter_map(Result::ok))
            .filter(|lock| lock.file_name().len() == 64)
            .count()
    }

    fn excludes(&self) -> usize {
        std::fs::read_dir(self.instance.work.join("tmp"))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|file| file.file_name().to_string_lossy().ends_with(".excludes"))
            .count()
    }

    /// waits until restic runs `command`, a slow one with its lock
    fn wait_for(&self, command: &str) {
        until(&format!("restic {command}"), || {
            self.calls().iter().any(|(_, called)| called == command)
                && (!["backup", "restore"].contains(&command) || self.locks() > 0)
        });
    }

    /// nothing of the stopped run is left, and the next one works
    fn assert_clean(&self) {
        until("the end of every restic", || {
            self.calls().iter().all(|(process, _)| !alive(*process))
        });
        assert_eq!(self.locks(), 0);
        assert_eq!(self.excludes(), 0);
        std::fs::remove_file(self.documents.join("new.bin")).unwrap();
        self.instance.run(&["run", "documents"]);
    }
}

fn until(what: &str, reached: impl Fn() -> bool) {
    let started = Instant::now();
    while !reached() {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "not reached: {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn alive(process: i32) -> bool {
    signal("-0", process)
}

/// to one process, or to a whole process group for a negative one
fn signal(signal: &str, to: i32) -> bool {
    Command::new("kill")
        .args([signal, "--", &to.to_string()])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// as Ctrl-C of a terminal: to the whole process group
fn ctrl_c(child: &Child) {
    assert!(signal("-INT", -(child.id() as i32)));
}

/// how it ended, in less than `limit`: its exit code and its standard error
fn ended(mut child: Child, limit: u64) -> (Option<i32>, String) {
    let started = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if started.elapsed() > Duration::from_secs(limit) {
            let _ = child.kill();
            panic!("it did not end");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    (output.status.code(), said)
}

#[test]
fn ctrl_c_stops_a_backup_and_leaves_nothing_of_it() {
    let slow = Slow::new("ctrl-c-backup");
    let child = slow.start(None, &["run", "documents"]);
    slow.wait_for("backup");
    assert_eq!(slow.excludes(), 1);
    ctrl_c(&child);
    let (code, said) = ended(child, 20);
    assert_eq!(code, Some(130), "{said}");
    assert!(said.contains("The run was cancelled."), "{said}");
    // nothing after it but the removal of the lock
    let calls: Vec<String> = slow.calls().into_iter().map(|(_, call)| call).collect();
    let after = calls.iter().skip_while(|call| *call != "backup").skip(1);
    assert_eq!(after.collect::<Vec<_>>(), ["unlock"]);
    slow.assert_clean();
}

#[test]
fn ctrl_c_during_the_expiry_says_that_the_backup_is_done() {
    let slow = Slow::new("ctrl-c-expiry");
    std::fs::remove_file(slow.documents.join("new.bin")).unwrap();
    let child = slow.start(None, &["run", "documents"]);
    slow.wait_for("forget");
    ctrl_c(&child);
    let (code, said) = ended(child, 20);
    assert_eq!(code, Some(130), "{said}");
    assert!(
        said.contains("The backup is done, but deleting the older snapshots was cancelled."),
        "{said}"
    );
    assert!(!said.contains("The run was cancelled."), "{said}");
    // what `assert_clean` removes
    std::fs::write(slow.documents.join("new.bin"), "new").unwrap();
    slow.assert_clean();
}

#[test]
fn a_termination_stops_a_restore_which_says_that_files_may_be_restored() {
    let slow = Slow::new("term-restore");
    slow.instance.run(&["run", "documents"]);
    let target = slow.instance.work.join("target");
    let target = target.to_str().unwrap();
    let child = slow.start(None, &["restore", "documents", "--target", target]);
    slow.wait_for("restore");
    // to sakbackup only, as kill does
    assert!(signal("-TERM", child.id() as i32));
    let (code, said) = ended(child, 20);
    assert_eq!(code, Some(130), "{said}");
    assert!(
        said.contains("Some files may already have been restored."),
        "{said}"
    );
    slow.assert_clean();
}

#[test]
fn ctrl_c_stops_the_delete_of_a_snapshot() {
    let slow = Slow::new("ctrl-c-delete");
    let listed = slow
        .instance
        .run(&["snapshot", "list", "--repo", "my-backups"]);
    let id = listed.split('\t').next().unwrap();
    let args = ["snapshot", "delete", id, "--repo", "my-backups"];
    let child = slow.start(None, &args);
    slow.wait_for("forget");
    ctrl_c(&child);
    let (code, said) = ended(child, 20);
    assert_eq!(code, Some(130), "{said}");
    assert!(said.contains("It may already be deleted."), "{said}");
    slow.assert_clean();
}

#[test]
fn a_run_started_to_ignore_a_hangup_goes_on_after_it_and_ctrl_c_still_stops_it() {
    let slow = Slow::new("nohup");
    let mut child = slow.start(Some("HUP"), &["run", "documents"]);
    slow.wait_for("backup");
    assert!(signal("-HUP", -(child.id() as i32)));
    std::thread::sleep(Duration::from_secs(2));
    assert!(child.try_wait().unwrap().is_none(), "it ended");
    let calls = slow.calls();
    let (backup, _) = calls.iter().find(|(_, call)| call == "backup").unwrap();
    assert!(alive(*backup));
    ctrl_c(&child);
    assert_eq!(ended(child, 20).0, Some(130));
    slow.assert_clean();
}

/// half a repository would be neither a new one nor one with a password
#[test]
fn ctrl_c_lets_the_creation_of_a_repository_end_and_backs_up_nothing() {
    let slow = Slow::new("ctrl-c-init");
    let photos = slow.instance.work.join("photos");
    folder(&photos);
    let photos = photos.to_str().unwrap();
    slow.instance.run(&["repo", "create", "Photos"]);
    let plan = ["plan", "create", "photos", "--repo", "photos", photos];
    slow.instance.run(&plan);
    let child = slow.start(None, &["run", "photos", "--init"]);
    slow.wait_for("init");
    ctrl_c(&child);
    let (code, said) = ended(child, 20);
    assert_eq!(code, Some(130), "{said}");
    let created = slow
        .instance
        .restic_dirs()
        .iter()
        .filter(|dir| dir.join("config").is_file())
        .count();
    assert_eq!(created, 2, "{said}");
    assert!(!slow.calls().iter().any(|(_, call)| call == "backup"));
    // the next run takes it as it is
    slow.instance.run(&["run", "photos"]);
    slow.assert_clean();
}

#[test]
fn a_second_ctrl_c_ends_it_at_once() {
    let slow = Slow::new("twice");
    // the removal of the lock hangs
    let program = slow.instance.work.join("bin/restic");
    let script = std::fs::read_to_string(&program).unwrap();
    std::fs::write(&program, script.replace("forget)", "unlock|forget)")).unwrap();
    let child = slow.start(None, &["run", "documents"]);
    slow.wait_for("backup");
    ctrl_c(&child);
    slow.wait_for("unlock");
    ctrl_c(&child);
    assert_eq!(ended(child, 3).0, Some(130));
    for (process, _) in slow.calls() {
        signal("-KILL", process);
    }
}
