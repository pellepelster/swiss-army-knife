//! an ssh session as root on the server of a deployment, in a container of its own of the image of
//! the tools. The private client key is not written here and is in no environment (only
//! `ssh_config` writes it, when the user asks, `SECURITY-2`): it goes to an
//! ssh-agent in the container through the stdin of `ssh-add`; the session is a second `exec`, so it
//! can have the terminal of sakadmin. The host key derived from the password is the only known host,
//! so the server is verified, not trusted on first use. The container goes afterwards, also on a
//! termination (`provision::stop_runs`) and when its `Sessions` are stopped. `run_streaming` runs
//! a command with a stream instead of the terminal (backup, restore)

use crate::core::container;
use crate::core::encoding::random_hex;
use crate::core::keys::DerivedKey;
use crate::core::provision::{
    remove_container, stop_container, stopped, track_container, untrack_container,
};
use rust_i18n::t;
use std::cell::RefCell;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

/// where the agent listens and the known hosts are, inside the container
const AGENT_SOCKET: &str = "/tmp/sak-agent.sock";
const KNOWN_HOSTS: &str = "/tmp/sak-known-hosts";

/// what every ssh of sakadmin connects with: only the known host key, and a dropped connection ends
/// it after a minute (an ask every 15 seconds, 4 without an answer), not after the hours of the tcp
/// keepalive, which a backup or a provisioning would wait for
pub(crate) const CONNECTION: [(&str, &str); 4] = [
    ("StrictHostKeyChecking", "yes"),
    ("ConnectTimeout", "30"),
    ("ServerAliveInterval", "15"),
    ("ServerAliveCountMax", "4"),
];

/// what ssh answers when it fails itself: the connection, the host key, the client key
pub const SSH_FAILED: i32 = 255;

/// the error of an ssh that failed itself, in its own words: the last line it wrote
pub fn failed(last_line: Option<&str>) -> String {
    t!("common.ssh.failed", error = last_line.unwrap_or_default()).to_string()
}

/// the server of a deployment and the keys to reach it
#[derive(Clone)]
pub struct SshTarget {
    /// the public ipv4 of the server, ssh connects to it
    pub host: String,
    /// the public ipv6 of the server, a known host too
    pub host_ipv6: Option<String>,
    pub client_key: DerivedKey,
    pub host_key: DerivedKey,
}

impl SshTarget {
    /// the host key for both addresses, as ssh reads a known hosts file
    pub(crate) fn known_hosts(&self) -> String {
        let key = self.host_key.public_key();
        std::iter::once(&self.host)
            .chain(self.host_ipv6.as_ref())
            .map(|address| format!("{address} {key}\n"))
            .collect()
    }
}

/// the arguments of `<runtime> exec` that write the known hosts (public, an argument) and run ssh
/// in the container: with a terminal for a session, `command` on the server when it is given
fn ssh_arguments(
    container: &str,
    host: &str,
    known_hosts: &str,
    terminal: bool,
    command: &[String],
) -> Vec<String> {
    let mut arguments = vec!["exec".to_string(), "-i".to_string()];
    if terminal {
        arguments.push("-t".to_string());
    }
    arguments.extend([
        "-e".to_string(),
        format!("SSH_AUTH_SOCK={AGENT_SOCKET}"),
        container.to_string(),
        "sh".to_string(),
        "-c".to_string(),
        format!("printf '%s' \"$0\" > {KNOWN_HOSTS} && exec \"$@\""),
        known_hosts.to_string(),
        "ssh".to_string(),
        "-o".to_string(),
        format!("UserKnownHostsFile={KNOWN_HOSTS}"),
    ]);
    for (option, value) in CONNECTION {
        arguments.extend(["-o".to_string(), format!("{option}={value}")]);
    }
    if terminal {
        arguments.push("-t".to_string());
    }
    arguments.push(format!("root@{host}"));
    arguments.extend(command.iter().cloned());
    arguments
}

/// runs `<runtime> exec -i <container> <arguments>` with `input` on its standard input
fn exec_with_input(
    runtime: &str,
    container: &str,
    arguments: &[&str],
    input: &str,
) -> Result<(), String> {
    let mut child = container::command(runtime)
        .args([
            "exec",
            "-i",
            "-e",
            &format!("SSH_AUTH_SOCK={AGENT_SOCKET}"),
            container,
        ])
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(input.as_bytes())
            .map_err(|error| error.to_string())?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

/// the sessions that one command starts on its thread, for another thread to stop them: what a
/// maintenance stops at its timeout, and nothing else that runs at the same time
#[derive(Clone, Default)]
pub(crate) struct Sessions(Arc<Mutex<Started>>);

/// the containers of the sessions going on, by runtime and name, and whether they are stopped
#[derive(Default)]
struct Started {
    stopped: bool,
    containers: Vec<(String, String)>,
}

thread_local! {
    /// the sessions that a session started on this thread belongs to, while `Sessions::run` runs
    static CURRENT: RefCell<Option<Sessions>> = const { RefCell::new(None) };
}

impl Sessions {
    /// runs `command`; each session it starts on this thread belongs to these sessions
    pub(crate) fn run<T>(&self, command: impl FnOnce() -> T) -> T {
        /// sets the sessions of the thread back, also when `command` panics
        struct Restore(Option<Sessions>);
        impl Drop for Restore {
            fn drop(&mut self) {
                let earlier = self.0.take();
                CURRENT.with(|current| *current.borrow_mut() = earlier);
            }
        }
        let _restore = Restore(CURRENT.with(|current| current.replace(Some(self.clone()))));
        command()
    }

    /// stops the sessions going on and removes their containers; one that starts afterwards
    /// starts none. It blocks while the containers go
    pub(crate) fn stop(&self) {
        let containers = self
            .0
            .lock()
            .map(|mut started| {
                started.stopped = true;
                std::mem::take(&mut started.containers)
            })
            .unwrap_or_default();
        for (runtime, name) in containers {
            stop_container(&runtime, &name);
        }
    }

    /// the container of a session that starts; it is stopped at once when these sessions are
    fn add(&self, runtime: &str, name: &str) {
        let stopped = self.0.lock().map_or(true, |mut started| {
            if !started.stopped {
                started
                    .containers
                    .push((runtime.to_string(), name.to_string()));
            }
            started.stopped
        });
        if stopped {
            stop_container(runtime, name);
        }
    }

    fn remove(&self, name: &str) {
        if let Ok(mut started) = self.0.lock() {
            started
                .containers
                .retain(|(_, container)| container != name);
        }
    }
}

/// registers the container of a session that starts on this thread: with the runs, and with the
/// sessions of the thread when there are any
fn track_session(runtime: &str, name: &str) -> Option<Sessions> {
    track_container(runtime, name);
    let sessions = CURRENT.with(|current| current.borrow().clone());
    if let Some(sessions) = &sessions {
        sessions.add(runtime, name);
    }
    sessions
}

/// the container of a session: started with an agent, removed when it is dropped
struct SessionContainer {
    runtime: String,
    name: String,
    /// the sessions it belongs to, which can stop it
    sessions: Option<Sessions>,
}

impl SessionContainer {
    fn start(runtime: &str) -> Result<Self, String> {
        let name = format!(
            "sakadmin-ssh-{}-{}",
            std::process::id(),
            random_hex::<16>()?
        );
        let sessions = track_session(runtime, &name);
        let container = SessionContainer {
            runtime: runtime.to_string(),
            name,
            sessions,
        };
        // a session stopped before its container is there starts none
        if stopped(&container.name) {
            return Err(t!("common.provision.stopped").to_string());
        }
        let status = container::command(runtime)
            .args([
                "run",
                "-d",
                "--rm",
                "--name",
                &container.name,
                container::image(),
            ])
            .args(["ssh-agent", "-D", "-a", AGENT_SOCKET])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status()
            .map_err(|error| {
                t!("common.ssh.not_started", runtime = runtime, error = error).to_string()
            })?;
        if !status.success() {
            return Err(
                t!("common.ssh.not_started", runtime = runtime, error = status).to_string(),
            );
        }
        // a stop while the container started removed nothing: the drop removes it
        if stopped(&container.name) {
            return Err(t!("common.provision.stopped").to_string());
        }
        // the agent listens a moment after the container started
        for _ in 0..50 {
            let ready = container::command(runtime)
                .args(["exec", &container.name, "test", "-S", AGENT_SOCKET])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success());
            if ready {
                return Ok(container);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Err(t!(
            "common.ssh.not_started",
            runtime = runtime,
            error = "ssh-agent"
        )
        .to_string())
    }
}

impl Drop for SessionContainer {
    fn drop(&mut self) {
        remove_container(&self.runtime, &self.name);
        untrack_container(&self.name);
        if let Some(sessions) = &self.sessions {
            sessions.remove(&self.name);
        }
    }
}

/// the terminal sakadmin runs in, also when its own input and output are pipes (a mise task, the dev
/// runner of the window); none in a script and off unix, where the session takes the input of sakadmin
fn controlling_terminal() -> Option<std::fs::File> {
    if cfg!(unix) {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .ok()
    } else {
        None
    }
}

/// a session as root on the server in the terminal sakadmin runs in, or `command` run on the server
/// with the input and output of sakadmin; the exit code of ssh
pub fn open_session(runtime: &str, target: &SshTarget, command: &[String]) -> Result<i32, String> {
    use std::io::IsTerminal;
    let container = SessionContainer::start(runtime)?;
    exec_with_input(
        runtime,
        &container.name,
        &["ssh-add", "-q", "-"],
        &target.client_key.private_key(),
    )?;
    let session = command.is_empty();
    let tty = session.then(controlling_terminal).flatten();
    let terminal = tty.is_some() || (session && std::io::stdin().is_terminal());
    // not container::command: the session has the console of sakadmin on windows
    let mut ssh = Command::new(runtime);
    ssh.args(ssh_arguments(
        &container.name,
        &target.host,
        &target.known_hosts(),
        terminal,
        command,
    ));
    // the session reads from and writes to the terminal itself, not to what sakadmin was given
    if let Some(tty) = tty {
        let clone = |file: &std::fs::File| file.try_clone().map_err(|error| error.to_string());
        ssh.stdin(clone(&tty)?).stdout(clone(&tty)?).stderr(tty);
    }
    let status = ssh.status().map_err(|error| error.to_string())?;
    Ok(status.code().unwrap_or(1))
}

/// the data of a command run with `run_streaming`: its standard output written to a writer, or
/// its standard input read from a reader
pub enum Stream<'a> {
    Out(&'a mut (dyn Write + Send)),
    In(&'a mut (dyn Read + Send)),
}

/// `command` on the server, without a terminal, its data through `stream`, each stderr line to
/// `on_line`; answers the exit code of ssh. ssh joins the words of `command` with spaces into one
/// shell line and quotes nothing: each word must need no quoting, or the whole command be one shell
/// line. A stream that fails on the side of sakadmin (a full disk, a backup that does not decrypt) is
/// the error, whatever the command answered
pub fn run_streaming(
    runtime: &str,
    target: &SshTarget,
    command: &[String],
    stream: Stream<'_>,
    on_line: &mut (dyn FnMut(String) + Send),
) -> Result<i32, String> {
    let session = SessionContainer::start(runtime)?;
    exec_with_input(
        runtime,
        &session.name,
        &["ssh-add", "-q", "-"],
        &target.client_key.private_key(),
    )?;
    let mut ssh = container::command(runtime);
    ssh.args(ssh_arguments(
        &session.name,
        &target.host,
        &target.known_hosts(),
        false,
        command,
    ))
    .stderr(Stdio::piped());
    match stream {
        Stream::Out(_) => ssh.stdin(Stdio::null()).stdout(Stdio::piped()),
        Stream::In(_) => ssh.stdin(Stdio::piped()).stdout(Stdio::null()),
    };
    let mut child = ssh.spawn().map_err(|error| error.to_string())?;
    let stderr = child.stderr.take();
    let copied = std::thread::scope(|scope| {
        if let Some(stderr) = stderr {
            scope.spawn(move || {
                for line in crate::core::encoding::lines(stderr) {
                    on_line(crate::core::encoding::printable(&line));
                }
            });
        }
        match stream {
            Stream::Out(writer) => match child.stdout.take() {
                Some(mut stdout) => std::io::copy(&mut stdout, writer).and_then(|_| writer.flush()),
                None => Ok(()),
            },
            Stream::In(reader) => match child.stdin.take() {
                // dropped at the end, the command reads the end of its input
                Some(mut stdin) => std::io::copy(reader, &mut stdin).map(|_| ()),
                None => Ok(()),
            },
        }
    });
    let status = child.wait().map_err(|error| error.to_string())?;
    let code = status.code().unwrap_or(1);
    match copied {
        // the command ended before it read everything, its exit code tells why
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe && code != 0 => Ok(code),
        Err(error) => Err(error.to_string()),
        Ok(()) => Ok(code),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::core::keys::{derive_host_key, derive_key};

    /// registers a session on this thread as `SessionContainer::start` does, without its
    /// container; its name
    pub(crate) fn start_session(runtime: &str) -> String {
        let name = format!("sakadmin-ssh-test-{}", random_hex::<8>().unwrap());
        track_session(runtime, &name);
        name
    }

    fn target() -> SshTarget {
        SshTarget {
            host: "203.0.113.1".to_string(),
            host_ipv6: Some("2001:db8::1".to_string()),
            client_key: derive_key("alpha", "a password of sixteen").unwrap(),
            host_key: derive_host_key("alpha", "a password of sixteen").unwrap(),
        }
    }

    #[test]
    fn the_server_is_known_by_its_derived_host_key_on_both_addresses() {
        let target = target();
        let key = target.host_key.public_key();
        assert_eq!(
            target.known_hosts(),
            format!("203.0.113.1 {key}\n2001:db8::1 {key}\n")
        );
    }

    #[test]
    fn ssh_runs_as_root_with_the_agent_checks_the_host_key_and_notices_a_dropped_connection() {
        let session = ssh_arguments("c", "203.0.113.1", "KNOWN", true, &[]);
        assert_eq!(
            &session[..6],
            [
                "exec",
                "-i",
                "-t",
                "-e",
                &format!("SSH_AUTH_SOCK={AGENT_SOCKET}"),
                "c"
            ]
        );
        // the known hosts written first, then ssh in their place
        assert_eq!(
            session[8],
            format!("printf '%s' \"$0\" > {KNOWN_HOSTS} && exec \"$@\"")
        );
        assert_eq!(session[9], "KNOWN");
        assert_eq!(
            session[10..].join(" "),
            format!(
                "ssh -o UserKnownHostsFile={KNOWN_HOSTS} -o StrictHostKeyChecking=yes -o ConnectTimeout=30 \
                 -o ServerAliveInterval=15 -o ServerAliveCountMax=4 -t root@203.0.113.1"
            )
        );
        // a command runs without a terminal, its arguments as given
        let command = ssh_arguments(
            "c",
            "203.0.113.1",
            "KNOWN",
            false,
            &["uptime".into(), "-p".into()],
        );
        assert!(!command.contains(&"-t".to_string()));
        assert_eq!(
            &command[command.len() - 3..],
            ["root@203.0.113.1", "uptime", "-p"]
        );
    }

    #[test]
    fn stopped_sessions_stop_the_sessions_of_their_command_and_no_other() {
        let sessions = Sessions::default();
        // a session of another command, and one outside any
        let other = Sessions::default();
        other.run(|| track_session("true", "sakadmin-ssh-other"));
        assert!(track_session("true", "sakadmin-ssh-outside").is_none());
        let mine = std::thread::scope(|scope| {
            scope
                .spawn(|| sessions.run(|| track_session("true", "sakadmin-ssh-mine")))
                .join()
                .unwrap()
        });
        assert!(mine.is_some());
        // the thread forgets the sessions once the command is done
        assert!(track_session("true", "sakadmin-ssh-after").is_none());

        sessions.stop();

        assert!(stopped("sakadmin-ssh-mine"));
        for name in [
            "sakadmin-ssh-other",
            "sakadmin-ssh-outside",
            "sakadmin-ssh-after",
        ] {
            assert!(!stopped(name), "{name}");
        }
        // a session that starts after the stop is stopped at once
        sessions.run(|| track_session("true", "sakadmin-ssh-late"));
        assert!(stopped("sakadmin-ssh-late"));
    }

    /// the integration tests (`mise run admin-cli:test:integration`), with docker and the image of the
    /// tools, skipped when the image is not there
    mod integration {
        use super::*;

        /// the agent of the container holds the client key, no file has it, and the container is
        /// gone afterwards
        #[test]
        fn the_agent_of_the_session_holds_the_key_and_the_container_goes() {
            let runtime = "docker";
            let image_there = container::command(runtime)
                .args(["image", "inspect", container::image()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success());
            if !image_there {
                eprintln!("no docker with {}, skipped", container::image());
                return;
            }
            let target = target();
            let name = {
                let container = SessionContainer::start(runtime).unwrap();
                exec_with_input(
                    runtime,
                    &container.name,
                    &["ssh-add", "-q", "-"],
                    &target.client_key.private_key(),
                )
                .unwrap();
                let listed = container::command(runtime)
                    .args([
                        "exec",
                        "-e",
                        &format!("SSH_AUTH_SOCK={AGENT_SOCKET}"),
                        &container.name,
                        "ssh-add",
                        "-L",
                    ])
                    .output()
                    .unwrap();
                let blob = target
                    .client_key
                    .public_key()
                    .split(' ')
                    .nth(1)
                    .unwrap()
                    .to_string();
                assert!(String::from_utf8_lossy(&listed.stdout).contains(&blob));
                container.name.clone()
            };
            let gone = container::command(runtime)
                .args(["inspect", &name])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| !status.success());
            assert!(gone, "the container {name} is still there");
        }
    }
}
