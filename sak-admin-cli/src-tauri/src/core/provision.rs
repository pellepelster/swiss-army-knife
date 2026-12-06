//! the provisioning of the server: ansible runs in the image of the tools, with the roles of the
//! pelle_io.sak collection.
//!
//! The private client key is never written: it goes through the standard input to an ssh-agent
//! in the container. The other files of a run go into a directory with a random name that only the
//! user can read, mounted read-only. It goes when the run ends, is interrupted or the window
//! closes; the next run removes one that a killed sakadmin left

use crate::core::container::{self, ContainerRuntime, Purpose, run_arguments};
use crate::core::events::{AnsibleEvent, EVENTS_PATH, EventServer, task_name};
use crate::core::runs::{RunDir, may_start, remove_container, stopped};
use crate::core::ssh::{CONNECTION, SshTarget};
use rust_i18n::t;
use std::io::Write;
use std::process::Stdio;
use std::sync::mpsc;
use zeroize::Zeroizing;

/// where the files of a run sit inside the container
const RUN_DIR: &str = "/run/sak";

pub const PLAYBOOK: &str = "pelle_io.sak.server";

/// a run takes some minutes; one that hangs (a server that does not answer a task) is stopped
const RUN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(45 * 60);

#[derive(Clone)]
pub struct ProvisionRun {
    /// the name of the deployment: the host in the inventory and `sak_name`
    pub name: String,
    pub dns_mode: crate::core::dns_mode::DnsMode,
    pub root_domain: String,
    /// `sak_api_public_key`: the public half of the api key sakadmin signs with, its p-384 point as base64
    pub api_public_key: String,
    /// the server, as every ssh of sakadmin reaches it; cloud-init installed its host key
    pub target: SshTarget,
    /// the block device of the data volume, `/dev/disk/by-id/scsi-0HC_Volume_<id>`
    pub storage_device: String,
    /// `sak_admin_email`, empty without one and for single user
    pub admin_email: String,
    /// none for the password login only
    pub smtp: Option<crate::core::smtp::Smtp>,
    /// `SAK_ADMIN_PASSWORD_HASH` of `backend.env`, the argon2id hash of the admin password
    pub admin_password_hash: String,
    /// `sak_acme_ca`: the acme directory caddy gets the certificates from, none for its default
    pub acme_ca: Option<String>,
}

impl ProvisionRun {
    /// the variables of the roles, each as a string (the roles take the flags with `| bool`); also
    /// the input of the fingerprints (`core::roles`)
    pub(crate) fn variables(&self) -> Vec<(&'static str, String)> {
        vec![
            ("storage_device", self.storage_device.clone()),
            ("sak_name", self.name.clone()),
            ("sak_dns_mode", self.dns_mode.to_string()),
            ("sak_root_domain", self.root_domain.clone()),
            ("sak_acme_ca", self.acme_ca.clone().unwrap_or_default()),
            ("sak_api_public_key", self.api_public_key.clone()),
            ("sak_admin_email", self.admin_email.clone()),
            ("sak_smtp_enabled", self.smtp.is_some().to_string()),
            // without starttls the connection is implicit tls (smtps), never plain text
            (
                "sak_smtp_tls",
                self.smtp
                    .as_ref()
                    .is_some_and(|smtp| !smtp.starttls)
                    .to_string(),
            ),
            (
                "sak_smtp_starttls",
                self.smtp
                    .as_ref()
                    .is_some_and(|smtp| smtp.starttls)
                    .to_string(),
            ),
            ("backend_env_src", format!("{RUN_DIR}/backend.env")),
            ("sak_version", crate::core::VERSION.to_string()),
            ("sak_image_tag", crate::core::image_tag().to_string()),
        ]
    }

    /// the inventory: the host, the variables, the fingerprints the last role writes as markers,
    /// and the images by the digests sakadmin verified (`pinned`, `core::images`). Every value is
    /// quoted as json, which yaml reads as a string. The images are no input of the fingerprints:
    /// the plan names them by their tags, without asking the registry
    fn inventory(&self, pinned: &[(&'static str, String)]) -> String {
        let quoted = |value: &str| serde_json::to_string(value).unwrap_or_default();
        let mut text = format!(
            "all:\n  hosts:\n    {name}:\n      ansible_host: {host}\n      ansible_user: root\n      \
             ansible_ssh_common_args: -F {dir}/ssh_config\n",
            name = self.name,
            host = self.target.host,
            dir = RUN_DIR,
        );
        for (name, value) in self.variables().iter().chain(pinned) {
            text.push_str(&format!("      {name}: {}\n", quoted(value)));
        }
        text.push_str("      sak_role_markers:\n");
        for (role, fingerprint) in crate::core::roles::fingerprints(self) {
            text.push_str(&format!("        {role}: {}\n", quoted(&fingerprint)));
        }
        text
    }

    /// `backend.env`, secret, written for the run only. The quadlet passes it to `podman run
    /// --env-file` (systemd never parses it), which takes what follows the first `=` as it is: no
    /// quotes, no escapes, nothing trimmed. So a value is written verbatim; only a line break,
    /// which `check_smtp` refuses, would break it
    /// Wiped when it goes, and long enough from the start: a text that grows leaves its copies
    pub(crate) fn backend_env(&self) -> Zeroizing<String> {
        use std::fmt::Write;
        let smtp = self.smtp.as_ref();
        let long = smtp.map_or(0, |smtp| smtp.username.len() + smtp.password.len());
        let mut env = Zeroizing::new(String::with_capacity(4096 + long));
        let ipv6 = self.target.host_ipv6.as_deref().unwrap_or_default();
        let mut line = |name: &str, value: &dyn std::fmt::Display| {
            // a text takes everything
            let _ = writeln!(env, "{name}={value}");
        };
        line("SAK_ADMIN_PASSWORD_HASH", &self.admin_password_hash);
        line("SAK_IPV4", &self.target.host);
        line("SAK_IPV6", &ipv6);
        if let Some(smtp) = smtp {
            line("SAK_SMTP_HOST", &smtp.host.trim());
            line("SAK_SMTP_PORT", &smtp.port);
            line("SAK_SMTP_USERNAME", &smtp.username);
            line("SAK_SMTP_PASSWORD", &smtp.password);
            line("SAK_SMTP_FROM", &smtp.sender(&self.root_domain));
        }
        env
    }

    /// ssh uses only the key of the agent that the public key file names
    fn ssh_config(&self) -> String {
        let mut config = format!(
            "Host *\n  IdentitiesOnly yes\n  IdentityFile {dir}/id_ecdsa.pub\n  UserKnownHostsFile {dir}/known_hosts\n",
            dir = RUN_DIR
        );
        for (option, value) in CONNECTION {
            config.push_str(&format!("  {option} {value}\n"));
        }
        config
    }
}

/// what a run hands its caller as it goes: a line ansible printed, or an event of its callback
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProvisionOutput {
    Line(String),
    Event(AnsibleEvent),
}

/// why a run failed: the task that stopped it when its events tell it, and the message
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProvisionFailure {
    pub task: Option<String>,
    pub message: String,
}

/// a failure that no task tells, e.g. a container that did not start
impl From<String> for ProvisionFailure {
    fn from(message: String) -> Self {
        ProvisionFailure {
            task: None,
            message,
        }
    }
}

/// the arguments of `run` and the host with which the container reaches the events endpoint on
/// the loopback. On linux the container shares the network of the machine; docker desktop and a
/// podman machine (macos, windows) give the machine a name
fn events_host(runtime: &str) -> (Vec<&'static str>, &'static str) {
    if cfg!(target_os = "linux") {
        (vec!["--network", "host"], "127.0.0.1")
    } else if runtime == "podman" {
        (Vec::new(), "host.containers.internal")
    } else {
        (Vec::new(), "host.docker.internal")
    }
}

/// manages the provisioning of servers: one run of the playbook for each call
pub struct ProvisionManager;

impl ProvisionManager {
    /// gives every line of ansible and every event of its callback to `on_output`, in order. The
    /// error names the failed task when the events tell it
    /// `since` is `stops()` from before the run was handed to its thread: a stop since then
    /// (`stop_runs`, e.g. a cancel while the images were verified, before the run was tracked)
    /// starts no container
    pub fn provision(
        &self,
        runtime: &ContainerRuntime,
        run: &ProvisionRun,
        since: u64,
        on_output: &mut dyn FnMut(ProvisionOutput),
    ) -> Result<(), ProvisionFailure> {
        let runtime = runtime.needed()?;
        // the server pulls the images by the digests whose signatures are verified here
        let pinned = [
            (
                "backend_image",
                crate::core::images::reference(crate::core::images::BACKEND)?,
            ),
            (
                "backend_ingress_image",
                crate::core::images::reference(crate::core::images::INGRESS)?,
            ),
        ];
        let dir = RunDir::create(runtime)?;
        dir.write_run(run, &pinned)?;

        // the lines and the events go into one channel, in the order they arrive
        let (sender, receiver) = mpsc::channel();
        let events = {
            let sender = sender.clone();
            EventServer::start(move |event| {
                let _ = sender.send(ProvisionOutput::Event(event));
            })?
        };
        dir.write("events_token", events.token())?;

        // a run stopped before its container is there starts none, also one stopped before it was
        // tracked (DA-28)
        if !may_start(&dir.container, since) {
            return Err(t!("common.provision.stopped").to_string().into());
        }
        let mut child = container_command(runtime, &dir, events.port())?
            .spawn()
            .map_err(|e| {
                t!("common.provision.not_started", runtime = runtime, error = e).to_string()
            })?;
        // the key, then the end of the input (the drop of `stdin`): ssh-add reads until there
        if let Some(mut stdin) = child.stdin.take() {
            let key = run.target.client_key.private_key();
            // the error is ignored: a container that stopped at once tells why in its output
            let _ = stdin.write_all(key.as_bytes());
        }
        let mut pumped = pump_output(
            &mut child,
            sender,
            &receiver,
            RUN_TIMEOUT,
            &|| stopped(&dir.container),
            &mut || {
                remove_container(runtime, &dir.container);
            },
            on_output,
        );
        let status = child.wait().map_err(|e| e.to_string())?;
        // a container created only after the stop is removed now
        if pumped.stopped {
            remove_container(runtime, &dir.container);
        }
        // stop the endpoint, then pass on the events it got after the last line
        drop(events);
        for output in receiver.try_iter() {
            pumped.pass(output, on_output);
        }
        drop(dir);
        outcome(status, pumped)
    }
}

/// the container of the run, as the user that owns its files; the private key comes through the
/// standard input
fn container_command(
    runtime: &str,
    dir: &RunDir,
    events_port: u16,
) -> Result<std::process::Command, String> {
    let (network, host) = events_host(runtime);
    let mut command = container::command(runtime);
    // a name of its own for `stop_runs`
    command
        .args(run_arguments(runtime, Purpose::Provisioning)?)
        .args(["-i", "--name", &dir.container]);
    // the files belong to the user, the container reads them as that user
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(&dir.path).map_err(|e| e.to_string())?;
        command.args(["--user", &format!("{}:{}", meta.uid(), meta.gid())]);
        if runtime == "podman" {
            command.args(["--userns=keep-id", "--security-opt", "label=disable"]);
        }
    }
    command
        .args(network)
        .args([
            "-e",
            "HOME=/tmp",
            "-e",
            "ANSIBLE_NOCOLOR=1",
            "-e",
            "PYTHONUNBUFFERED=1",
            "-e",
            "ANSIBLE_CALLBACKS_ENABLED=pelle_io.sak.http_notify",
            "-e",
            &format!("SAK_EVENTS_TOKEN_FILE={RUN_DIR}/events_token"),
            "-e",
            &format!("SAK_EVENTS_URL=http://{host}:{events_port}{EVENTS_PATH}"),
        ])
        .args(["-v", &format!("{}:{RUN_DIR}:ro", dir.path.display())])
        .arg(container::image())
        // the private key from the standard input into an agent, then ansible
        .args([
            "sh",
            "-c",
            "eval \"$(ssh-agent -s)\" >/dev/null && ssh-add -q - && exec ansible-playbook -i \"$0\" \"$1\"",
            &format!("{RUN_DIR}/inventory.yml"),
            PLAYBOOK,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(command)
}

/// what the output of a run told: the failed task, a timeout, a stop by `stop_runs`
#[derive(Default)]
struct Pumped {
    failed: Option<(String, Option<String>)>,
    timed_out: bool,
    stopped: bool,
}

impl Pumped {
    /// passes `output` on, the failure of a task kept
    fn pass(&mut self, output: ProvisionOutput, on_output: &mut dyn FnMut(ProvisionOutput)) {
        if let ProvisionOutput::Event(event) = &output {
            self.failed = self.failed.take().or_else(|| failure_of(event));
        }
        on_output(output);
    }
}

/// both output streams of `child` line by line into the channel, and everything of `receiver` to
/// `on_output`, until both streams end (the endpoint holds a sender, so the channel does not
/// close). A run longer than `timeout` or `stopped` is stopped with `stop` and a kill
fn pump_output(
    child: &mut std::process::Child,
    sender: mpsc::Sender<ProvisionOutput>,
    receiver: &mpsc::Receiver<ProvisionOutput>,
    timeout: std::time::Duration,
    stopped: &dyn Fn() -> bool,
    stop: &mut dyn FnMut(),
    on_output: &mut dyn FnMut(ProvisionOutput),
) -> Pumped {
    let mut readers = Vec::new();
    for stream in [
        child
            .stdout
            .take()
            .map(|out| Box::new(out) as Box<dyn std::io::Read + Send>),
        child
            .stderr
            .take()
            .map(|err| Box::new(err) as Box<dyn std::io::Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let sender = sender.clone();
        readers.push(std::thread::spawn(move || {
            for line in sak_desktop_shared::encoding::lines(stream) {
                if sender
                    .send(ProvisionOutput::Line(
                        sak_desktop_shared::encoding::printable(&line),
                    ))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }
    drop(sender);
    let mut pumped = Pumped::default();
    let started = std::time::Instant::now();
    let readers_done = std::thread::spawn(move || {
        for reader in readers {
            let _ = reader.join();
        }
    });
    loop {
        match receiver.recv_timeout(std::time::Duration::from_millis(100)) {
            Ok(output) => pumped.pass(output, on_output),
            Err(mpsc::RecvTimeoutError::Timeout) if !readers_done.is_finished() => {}
            Err(_) => break,
        }
        // a stop before the container was there removed nothing: it is removed here
        if !pumped.timed_out && !pumped.stopped {
            pumped.stopped = stopped();
            pumped.timed_out = !pumped.stopped && started.elapsed() > timeout;
            if pumped.stopped || pumped.timed_out {
                stop();
                let _ = child.kill();
            }
        }
    }
    pumped
}

/// a stop, else a timeout, else the first failed task, else the exit status
fn outcome(status: std::process::ExitStatus, pumped: Pumped) -> Result<(), ProvisionFailure> {
    let task = pumped.failed.as_ref().map(|(task, _)| task.clone());
    let message = if pumped.stopped {
        t!("common.provision.stopped")
    } else if pumped.timed_out {
        t!(
            "common.provision.timed_out",
            minutes = RUN_TIMEOUT.as_secs() / 60
        )
    } else {
        match (status.success(), pumped.failed) {
            (true, _) => return Ok(()),
            (false, Some((task, message))) => t!(
                "common.provision.task_failed",
                task = task,
                message = message.unwrap_or_default()
            ),
            (false, None) => t!(
                "common.provision.failed",
                status = status.code().unwrap_or(-1)
            ),
        }
    };
    Err(ProvisionFailure {
        task,
        message: message.to_string(),
    })
}

/// the task and message of a failure that stops the run; none for an ignored failure
fn failure_of(event: &AnsibleEvent) -> Option<(String, Option<String>)> {
    match event {
        AnsibleEvent::Failed {
            task,
            msg,
            ignore_errors: false,
            ..
        }
        | AnsibleEvent::Unreachable { task, msg, .. } => Some((task_name(task), msg.clone())),
        _ => None,
    }
}

impl RunDir {
    /// the token of the events endpoint follows once it runs
    fn write_run(
        &self,
        run: &ProvisionRun,
        pinned: &[(&'static str, String)],
    ) -> Result<(), String> {
        self.write("inventory.yml", &run.inventory(pinned))?;
        self.write("ssh_config", &run.ssh_config())?;
        self.write("known_hosts", &run.target.known_hosts())?;
        self.write("id_ecdsa.pub", &run.target.client_key.public_key())?;
        self.write("backend.env", &run.backend_env())
    }
}

#[cfg(test)]
pub(crate) mod tests;
