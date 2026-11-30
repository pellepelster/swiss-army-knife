//! the provisioning of the server: ansible runs in the image of the tools, with the roles of the
//! pelle_io.sak collection.
//!
//! The private client key is never written: it goes through the standard input to an ssh-agent
//! in the container. The other files of a run go into a directory with a random name that only the
//! user can read, mounted read-only. It goes when the run ends, is interrupted or the window
//! closes; the next run removes one that a killed sakadmin left

use crate::core::container::{self, ContainerRuntime};
use crate::core::events::{AnsibleEvent, EVENTS_PATH, EventServer, task_name};
use crate::core::ssh::{CONNECTION, SshTarget};
use rust_i18n::t;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

/// where the files of a run sit inside the container
const RUN_DIR: &str = "/run/sak";

pub const PLAYBOOK: &str = "pelle_io.sak.server";

/// a run takes some minutes; one that hangs (a server that does not answer a task) is stopped
const RUN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(45 * 60);

#[derive(Clone)]
pub struct ProvisionRun {
    /// the name of the deployment: the host in the inventory and `sak_name`
    pub name: String,
    pub dns_mode: crate::core::deployments::model::DnsMode,
    pub root_domain: String,
    /// `sak_api_public_key`: the public half of the api key sakadmin signs with, 32 bytes as base64
    pub api_public_key: String,
    /// the server, as every ssh of sakadmin reaches it; cloud-init installed its host key
    pub target: SshTarget,
    /// the block device of the data volume, `/dev/disk/by-id/scsi-0HC_Volume_<id>`
    pub storage_device: String,
    /// `sak_admin_email`, empty without one and for single user
    pub admin_email: String,
    /// none for the password login only
    pub smtp: Option<crate::core::deployments::Smtp>,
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
    pub(crate) fn backend_env(&self) -> String {
        let mut lines = vec![
            format!("SAK_ADMIN_PASSWORD_HASH={}", self.admin_password_hash),
            format!("SAK_IPV4={}", self.target.host),
            format!(
                "SAK_IPV6={}",
                self.target.host_ipv6.clone().unwrap_or_default()
            ),
        ];
        if let Some(smtp) = &self.smtp {
            lines.push(format!("SAK_SMTP_HOST={}", smtp.host.trim()));
            lines.push(format!("SAK_SMTP_PORT={}", smtp.port));
            lines.push(format!("SAK_SMTP_USERNAME={}", smtp.username));
            lines.push(format!("SAK_SMTP_PASSWORD={}", smtp.password));
            lines.push(format!("SAK_SMTP_FROM={}", smtp.sender(&self.root_domain)));
        }
        lines.join("\n") + "\n"
    }

    /// ssh uses only the key of the agent that the public key file names
    fn ssh_config(&self) -> String {
        let mut config = format!(
            "Host *\n  IdentitiesOnly yes\n  IdentityFile {dir}/id_ed25519.pub\n  UserKnownHostsFile {dir}/known_hosts\n",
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
        let runtime = runtime
            .get()
            .ok_or_else(|| t!("common.provision.no_runtime").to_string())?;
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
    command.args(["run", "--rm", "-i", "--name", &dir.container]);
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
            for line in crate::core::encoding::lines(stream) {
                if sender
                    .send(ProvisionOutput::Line(crate::core::encoding::printable(
                        &line,
                    )))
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

/// a run going on, for `stop_runs`. It stays until its drop, so a container started after the
/// stop sees it is stopped
struct Run {
    path: PathBuf,
    runtime: String,
    container: String,
    stopped: bool,
}

static RUNS: Mutex<Vec<Run>> = Mutex::new(Vec::new());

/// registers a run of `container`; `path` is empty for a container without a directory
fn track(path: PathBuf, runtime: &str, container: &str) {
    if let Ok(mut runs) = RUNS.lock() {
        runs.push(Run {
            path,
            runtime: runtime.to_string(),
            container: container.to_string(),
            stopped: false,
        });
    }
}

/// whether `stop_runs` stopped the run of `container`: what is about to start it starts nothing,
/// what started it removes it
pub(crate) fn stopped(container: &str) -> bool {
    RUNS.lock().is_ok_and(|runs| {
        runs.iter()
            .any(|run| run.container == container && run.stopped)
    })
}

/// the directory of a run and the name of its container. Below the runtime directory of the user
/// (a tmpfs only the user reads), else below the temporary directory
struct RunDir {
    path: PathBuf,
    container: String,
}

impl RunDir {
    fn create(runtime: &str) -> Result<Self, String> {
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        remove_left_behind(&base);
        let name = format!(
            "{RUN_PREFIX}{}-{}",
            std::process::id(),
            crate::core::encoding::random_hex::<16>()?
        );
        Self::create_at(base.join(&name), runtime, name)
    }

    /// fails when anything exists at `path`, also a link of someone else; private from the start
    fn create_at(path: PathBuf, runtime: &str, name: String) -> Result<Self, String> {
        #[allow(unused_mut)]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path).map_err(|e| e.to_string())?;
        track(path.clone(), runtime, &name);
        Ok(RunDir {
            path,
            container: name,
        })
    }

    /// the token of the events endpoint follows once it runs
    fn write_run(
        &self,
        run: &ProvisionRun,
        pinned: &[(&'static str, String)],
    ) -> Result<(), String> {
        self.write("inventory.yml", &run.inventory(pinned))?;
        self.write("ssh_config", &run.ssh_config())?;
        self.write("known_hosts", &run.target.known_hosts())?;
        self.write("id_ed25519.pub", &run.target.client_key.public_key())?;
        self.write("backend.env", &run.backend_env())
    }

    /// a new file only the user can read; the container reads it as the user
    fn write(&self, name: &str, content: &str) -> Result<(), String> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o400);
        }
        let mut file = options
            .open(self.path.join(name))
            .map_err(|e| e.to_string())?;
        file.write_all(content.as_bytes())
            .map_err(|e| e.to_string())
    }
}

impl Drop for RunDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
        if let Ok(mut runs) = RUNS.lock() {
            runs.retain(|run| run.path != self.path);
        }
    }
}

/// the start of the name of a run directory; the process id of its sakadmin follows
const RUN_PREFIX: &str = "sakadmin-run-";

/// how often `stop_runs` ran: a provisioning compares it with the count from before it started,
/// so a stop that came before its run was tracked stops it too
static STOPS: AtomicU64 = AtomicU64::new(0);

pub fn stops() -> u64 {
    STOPS.load(Ordering::SeqCst)
}

/// whether the run of `container` may start it: neither it was stopped nor any run since `since`
fn may_start(container: &str, since: u64) -> bool {
    !stopped(container) && stops() == since
}

/// how long the runtime gets to remove a container. One that does not answer until then may leave
/// it; waiting for ever would remove nothing either
const REMOVE_TIMEOUT: Duration = Duration::from_secs(10);

/// `REMOVE_TIMEOUT`, shorter for the test with a runtime that never answers only: a real one may
/// need more
fn remove_timeout() -> Duration {
    #[cfg(test)]
    if let Some(short) = *SHORT_TIMEOUT.lock().unwrap() {
        return short;
    }
    REMOVE_TIMEOUT
}

#[cfg(test)]
static SHORT_TIMEOUT: Mutex<Option<Duration>> = Mutex::new(None);

/// the removals `begin_stop` started: the containers of the ones that go on, and of the ones that
/// took too long, which are not tried again
struct Removals {
    going: Vec<String>,
    gave_up: Vec<String>,
}

static REMOVALS: Mutex<Removals> = Mutex::new(Removals {
    going: Vec::new(),
    gave_up: Vec::new(),
});

/// told when a removal ends
static REMOVED: Condvar = Condvar::new();

/// stops the runs and waits until their containers are removed, for when no `Drop` runs any more
/// (a signal, the window closes). At most about `REMOVE_TIMEOUT`, also after a `begin_stop`
pub fn stop_runs() {
    begin_stop();
    wait_for_removals();
}

/// stops the runs: each is marked and its directory, which has secrets, is gone when this returns.
/// It does not wait for the runtime, so a run that starts afterwards is never stopped by it; all
/// the containers are removed at the same time meanwhile (`wait_for_removals`). A container not
/// there yet is removed once it starts, a run not tracked yet starts none (`stops`)
pub fn begin_stop() {
    STOPS.fetch_add(1, Ordering::SeqCst);
    let runs: Vec<(PathBuf, String, String)> = RUNS
        .lock()
        .map(|mut runs| {
            runs.iter_mut()
                .map(|run| {
                    run.stopped = true;
                    (run.path.clone(), run.runtime.clone(), run.container.clone())
                })
                .collect()
        })
        .unwrap_or_default();
    for (path, ..) in &runs {
        if !path.as_os_str().is_empty() {
            let _ = std::fs::remove_dir_all(path);
        }
    }
    for (_, runtime, container) in runs {
        begin_removal(runtime, container);
    }
}

/// removes the container on a thread of its own, unless that goes on already or took too long
/// before. One that ended is done again: the container may be there only since then
fn begin_removal(runtime: String, container: String) {
    {
        let mut removals = removals();
        if removals.going.contains(&container) || removals.gave_up.contains(&container) {
            return;
        }
        removals.going.push(container.clone());
    }
    let name = container.clone();
    let started = std::thread::Builder::new().spawn(move || {
        let answered = remove_container(&runtime, &container);
        removal_ended(&container, answered);
    });
    if started.is_err() {
        removal_ended(&name, true);
    }
}

fn removal_ended(container: &str, answered: bool) {
    let mut removals = removals();
    removals.going.retain(|going| going != container);
    if !answered {
        removals.gave_up.push(container.to_string());
    }
    REMOVED.notify_all();
}

fn removals() -> MutexGuard<'static, Removals> {
    REMOVALS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// waits until the removals that go on ended, with a second for their threads to say so
pub fn wait_for_removals() {
    let limit = remove_timeout() + Duration::from_secs(1);
    let _ = REMOVED.wait_timeout_while(removals(), limit, |removals| !removals.going.is_empty());
}

/// a container without a directory of its own that `stop_runs` removes too, e.g. the one of an ssh
/// session; `untrack_container` when it is gone
pub(crate) fn track_container(runtime: &str, name: &str) {
    track(PathBuf::new(), runtime, name);
}

/// stops the one container of `name` that `track_container` registered: its run is marked
/// stopped, what is about to start it starts nothing, and it is removed
pub(crate) fn stop_container(runtime: &str, name: &str) {
    if let Ok(mut runs) = RUNS.lock() {
        runs.iter_mut()
            .filter(|run| run.container == name)
            .for_each(|run| run.stopped = true);
    }
    remove_container(runtime, name);
}

pub(crate) fn untrack_container(name: &str) {
    if let Ok(mut runs) = RUNS.lock() {
        runs.retain(|run| run.container != name);
    }
}

/// whatever state the container is in; false when the runtime did not answer in time
/// (`REMOVE_TIMEOUT`) and its command was ended
pub(crate) fn remove_container(runtime: &str, name: &str) -> bool {
    let Ok(mut child) = container::command(runtime)
        .args(["rm", "--force", name])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return true;
    };
    let deadline = Instant::now() + remove_timeout();
    while let Ok(None) = child.try_wait() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

/// stops the runs on ctrl+c, a termination or a hangup (unix), then ends the process with
/// `EXIT_STOPPED`
pub fn stop_runs_on_signal() {
    // a runtime of its own: the listener lives as long as the process
    let Ok(listener) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    std::thread::spawn(move || {
        listener.block_on(async {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{SignalKind, signal};
                let (Ok(mut terminate), Ok(mut hangup)) = (
                    signal(SignalKind::terminate()),
                    signal(SignalKind::hangup()),
                ) else {
                    return;
                };
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = terminate.recv() => {}
                    _ = hangup.recv() => {}
                }
            }
            #[cfg(not(unix))]
            if tokio::signal::ctrl_c().await.is_err() {
                return;
            }
            stop_runs();
            std::process::exit(crate::core::error::EXIT_STOPPED);
        })
    });
}

/// removes the run directories that a killed sakadmin left: the process id in their name names no
/// live process. Only on unix; elsewhere every process counts as alive
fn remove_left_behind(base: &Path) {
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(pid) = name
            .strip_prefix(RUN_PREFIX)
            .and_then(|rest| rest.split_once('-'))
            .and_then(|(pid, _)| pid.parse::<u32>().ok())
        else {
            continue;
        };
        if pid != std::process::id() && !alive(pid) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// signal 0 checks without sending anything; a process of another user answers EPERM, and lives
#[cfg(unix)]
fn alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: kill with signal 0 sends no signal and touches no memory of this process
    let answer = unsafe { libc::kill(pid, 0) };
    answer == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(unix))]
fn alive(_pid: u32) -> bool {
    true
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::core::keys::{derive_host_key, derive_key};

    #[cfg(unix)]
    #[test]
    fn a_process_lives_also_when_it_belongs_to_another_user() {
        assert!(alive(std::process::id()));
        // the first process belongs to root: signal 0 is refused with EPERM, it lives
        assert!(alive(1));
        // no process has the largest id a pid_t can hold
        assert!(!alive(libc::pid_t::MAX as u32));
    }

    pub(crate) fn run() -> ProvisionRun {
        ProvisionRun {
            name: "alpha".to_string(),
            dns_mode: crate::core::deployments::model::DnsMode::Domain,
            root_domain: "pelle.io".to_string(),
            api_public_key: "PUBLIC+KEY/=".to_string(),
            target: SshTarget {
                host: "203.0.113.1".to_string(),
                host_ipv6: Some("2001:db8::1".to_string()),
                client_key: derive_key("alpha", "a password of sixteen").unwrap(),
                host_key: derive_host_key("alpha", "a password of sixteen").unwrap(),
            },
            storage_device: "/dev/disk/by-id/scsi-0HC_Volume_1".to_string(),
            admin_email: "admin@example.org".to_string(),
            smtp: Some(crate::core::deployments::Smtp {
                host: "smtp.example.org".to_string(),
                port: 465,
                username: "user".to_string(),
                password: "p@$$ w0rd#!".to_string(),
                starttls: false,
                from: String::new(),
            }),
            admin_password_hash: "$argon2id$v=19$m=19456,t=2,p=1$salt$hash".to_string(),
            acme_ca: Some("https://acme-staging-v02.api.letsencrypt.org/directory".to_string()),
        }
    }

    #[test]
    fn a_failure_that_stops_the_run_names_its_task() {
        let failed = |ignore_errors| AnsibleEvent::Failed {
            host: "alpha".into(),
            task: "Start the backend".into(),
            msg: Some("no".into()),
            ignore_errors,
        };
        assert_eq!(
            failure_of(&failed(false)),
            Some(("Start the backend".into(), Some("no".into())))
        );
        assert_eq!(failure_of(&failed(true)), None);
        assert!(
            failure_of(&AnsibleEvent::Unreachable {
                host: "alpha".into(),
                task: "Gathering Facts".into(),
                msg: None
            })
            .is_some()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_run_names_the_task_that_failed_first() {
        use std::os::unix::process::ExitStatusExt;
        let failed = std::process::ExitStatus::from_raw(2 << 8);
        let pumped = |timed_out| Pumped {
            failed: Some(("Start the backend".into(), Some("no".into()))),
            timed_out,
            ..Pumped::default()
        };
        let failure = outcome(failed, pumped(false)).unwrap_err();
        assert_eq!(failure.task.as_deref(), Some("Start the backend"));
        assert!(failure.message.contains("Start the backend"), "{failure:?}");
        // a timeout says so, the task stays
        let failure = outcome(failed, pumped(true)).unwrap_err();
        assert_eq!(failure.task.as_deref(), Some("Start the backend"));
        // a run that ends well has no failure, whatever its events told
        let ok = std::process::ExitStatus::from_raw(0);
        assert_eq!(outcome(ok, pumped(false)), Ok(()));
        // without a task the status tells
        let failure = outcome(failed, Pumped::default()).unwrap_err();
        assert_eq!(failure.task, None);
    }

    #[test]
    fn the_container_reaches_the_events_endpoint_on_the_loopback() {
        let (args, host) = events_host("docker");
        if cfg!(target_os = "linux") {
            assert_eq!((args, host), (vec!["--network", "host"], "127.0.0.1"));
        }
    }

    #[test]
    fn the_backend_gets_the_admin_password_hash_the_addresses_and_the_mail_server() {
        let env = run().backend_env();
        assert_eq!(
            env,
            "SAK_ADMIN_PASSWORD_HASH=$argon2id$v=19$m=19456,t=2,p=1$salt$hash\n\
             SAK_IPV4=203.0.113.1\nSAK_IPV6=2001:db8::1\n\
             SAK_SMTP_HOST=smtp.example.org\nSAK_SMTP_PORT=465\nSAK_SMTP_USERNAME=user\n\
             SAK_SMTP_PASSWORD=p@$$ w0rd#!\nSAK_SMTP_FROM=noreply@pelle.io\n"
        );
        // no key of a secret: the database is plain until it is encrypted as a whole
        assert!(!env.contains("SECRET_KEY"));

        let without_smtp = ProvisionRun {
            smtp: None,
            ..run()
        };
        assert!(!without_smtp.backend_env().contains("SAK_SMTP"));
    }

    #[test]
    fn the_inventory_tells_the_backend_role_the_admin_and_the_mail_server() {
        let inventory = run().inventory(&[]);
        assert!(inventory.contains("      sak_admin_email: \"admin@example.org\"\n"));
        assert!(inventory.contains(
            "      sak_acme_ca: \"https://acme-staging-v02.api.letsencrypt.org/directory\"\n"
        ));
        assert!(inventory.contains("      sak_smtp_enabled: \"true\"\n"));
        // without starttls implicit tls, never plain text
        assert!(
            inventory
                .contains("      sak_smtp_tls: \"true\"\n      sak_smtp_starttls: \"false\"\n")
        );
        assert!(inventory.contains("      backend_env_src: \"/run/sak/backend.env\"\n"));
        assert!(inventory.contains(&format!(
            "      sak_version: \"{}\"\n",
            crate::core::VERSION
        )));

        let mut given = run();
        if let Some(smtp) = given.smtp.as_mut() {
            smtp.starttls = true;
        }
        let inventory = given.inventory(&[]);
        assert!(
            inventory
                .contains("      sak_smtp_tls: \"false\"\n      sak_smtp_starttls: \"true\"\n")
        );

        let without_smtp = ProvisionRun {
            smtp: None,
            ..run()
        }
        .inventory(&[]);
        assert!(without_smtp.contains("      sak_smtp_enabled: \"false\"\n"));
    }

    #[test]
    fn the_inventory_hands_the_server_the_images_by_their_verified_digests() {
        let digest = format!("sha256:{}", "a".repeat(64));
        let pinned = [(
            "backend_image",
            format!("ghcr.io/pellepelster/sak-backend@{digest}"),
        )];
        let inventory = run().inventory(&pinned);
        assert!(inventory.contains(&format!(
            "      backend_image: \"ghcr.io/pellepelster/sak-backend@{digest}\"\n"
        )));
        // the plan names the images by their tags: the digests change no fingerprint
        let markers = |inventory: &str| {
            inventory
                .split("sak_role_markers:")
                .nth(1)
                .unwrap()
                .to_string()
        };
        assert_eq!(markers(&inventory), markers(&run().inventory(&[])));
    }

    #[test]
    fn the_inventory_names_the_host_its_key_and_its_volume() {
        let inventory = run().inventory(&[]);
        assert!(inventory.contains("    alpha:\n      ansible_host: 203.0.113.1\n"));
        // what the backend role writes into the configuration of the backend
        assert!(inventory.contains(
            "      sak_name: \"alpha\"\n      sak_dns_mode: \"domain\"\n      sak_root_domain: \"pelle.io\"\n      sak_acme_ca: \"https://acme-staging-v02.api.letsencrypt.org/directory\"\n      sak_api_public_key: \"PUBLIC+KEY/=\"\n"
        ));
        // no private key file, the key is in the agent of the container
        assert!(!inventory.contains("private_key_file"));
        assert!(
            run()
                .ssh_config()
                .contains("IdentityFile /run/sak/id_ed25519.pub\n")
        );
        assert!(inventory.contains("storage_device: \"/dev/disk/by-id/scsi-0HC_Volume_1\""));
    }

    #[test]
    fn the_known_hosts_hold_the_host_key_for_both_addresses() {
        let run = run();
        let known = run.target.known_hosts();
        let key = run.target.host_key.public_key();
        assert_eq!(known, format!("203.0.113.1 {key}\n2001:db8::1 {key}\n"));
        // and ansible notices a connection that is gone, as the other ssh do
        let config = run.ssh_config();
        for (option, value) in CONNECTION {
            assert!(
                config.contains(&format!("\n  {option} {value}\n")),
                "{config}"
            );
        }
        assert!(config.contains("StrictHostKeyChecking yes"));
        assert!(config.contains("ServerAliveInterval 15"));
    }

    #[test]
    fn the_run_dir_is_private_has_a_random_name_and_is_gone_afterwards() {
        let (path, other) = {
            let dir = RunDir::create("true").unwrap();
            let other = RunDir::create("true").unwrap();
            assert_ne!(dir.path, other.path);
            assert_ne!(dir.container, other.container);
            dir.write("backend.env", "secret").unwrap();
            // a file is written once, never through what is there
            assert!(dir.write("backend.env", "other").is_err());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode =
                    |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode(&dir.path), 0o700);
                assert_eq!(mode(&dir.path.join("backend.env")), 0o400);
            }
            (dir.path.clone(), other)
        };
        assert!(!path.exists());
        // what stop_runs removes when no drop runs any more
        assert!(other.path.exists());
        stop_runs();
        assert!(!other.path.exists());
    }

    #[test]
    fn a_stop_before_the_run_is_tracked_keeps_its_container_from_starting() {
        // the count from before the run went to its thread, then a cancel while the images are
        // verified: the run is tracked after it, not stopped, and still starts nothing
        let since = stops();
        stop_runs();
        let container = format!("{RUN_PREFIX}test-untracked-{}", std::process::id());
        track(PathBuf::new(), "podman-not-there", &container);
        assert!(!stopped(&container));
        assert!(!may_start(&container, since));
        // a run that began after the stop starts
        assert!(may_start(&container, stops()));
        if let Ok(mut runs) = RUNS.lock() {
            runs.retain(|run| run.container != container);
        }
    }

    /// a runtime that writes its arguments to the file it gives, then runs `then`
    #[cfg(unix)]
    fn fake_runtime(name: &str, then: &str) -> (PathBuf, String, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let id = format!("sakadmin-fake-{name}-{}", std::process::id());
        let dir = std::env::temp_dir().join(id);
        std::fs::create_dir_all(&dir).unwrap();
        let (program, calls) = (dir.join("runtime"), dir.join("calls"));
        let script = format!("#!/bin/sh\necho \"$@\" >> '{}'\n{then}\n", calls.display());
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir, program.to_string_lossy().into_owned(), calls)
    }

    #[cfg(unix)]
    #[test]
    fn a_runtime_that_hangs_holds_up_no_stop_and_an_exit_only_once_for_all_containers() {
        let limit = Duration::from_secs(2);
        *SHORT_TIMEOUT.lock().unwrap() = Some(limit);
        let (files, runtime, calls) = fake_runtime("hangs", "exec sleep 60");
        let dir = RunDir::create(&runtime).unwrap();
        dir.write("backend.env", "secret").unwrap();
        track_container(&runtime, "sakadmin-ssh-hangs-1");
        track_container(&runtime, "sakadmin-ssh-hangs-2");
        let began = Instant::now();
        begin_stop();
        assert!(began.elapsed() < Duration::from_secs(1));
        assert!(!dir.path.exists(), "its secrets are gone at once");
        assert!(stopped(&dir.container) && stopped("sakadmin-ssh-hangs-2"));
        // what starts now is not stopped, however long the removals take
        track_container(&runtime, "sakadmin-ssh-hangs-new");
        assert!(may_start("sakadmin-ssh-hangs-new", stops()));
        wait_for_removals();
        assert!(!stopped("sakadmin-ssh-hangs-new"));
        untrack_container("sakadmin-ssh-hangs-new");
        // all at the same time, not one after the other
        let waited = began.elapsed();
        assert!(waited >= limit, "{waited:?}");
        assert!(waited < limit * 2, "{waited:?}");
        assert!(removals().going.is_empty());
        // the exit after a quit stops again: what took too long is not tried again
        let again = Instant::now();
        stop_runs();
        assert!(again.elapsed() < Duration::from_secs(1));
        let calls = std::fs::read_to_string(&calls).unwrap();
        assert_eq!(calls.lines().count(), 3, "{calls}");
        untrack_container("sakadmin-ssh-hangs-1");
        untrack_container("sakadmin-ssh-hangs-2");
        std::fs::remove_dir_all(&files).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_exit_waits_for_the_removal_that_goes_on_also_when_its_run_is_over() {
        let (files, runtime, calls) = fake_runtime("slow", "sleep 0.5; touch \"$0.done\"");
        track_container(&runtime, "sakadmin-ssh-slow");
        begin_stop();
        begin_stop();
        untrack_container("sakadmin-ssh-slow");
        stop_runs();
        assert!(files.join("runtime.done").exists());
        // once, the second stop waited for the first
        let removed = || std::fs::read_to_string(&calls).unwrap();
        assert_eq!(removed(), "rm --force sakadmin-ssh-slow\n");
        // one that ended is done again: the container may have started since
        track_container(&runtime, "sakadmin-ssh-slow");
        stop_runs();
        assert_eq!(removed().lines().count(), 2);
        untrack_container("sakadmin-ssh-slow");
        std::fs::remove_dir_all(&files).unwrap();
    }

    #[test]
    fn a_run_stopped_before_its_container_is_there_is_marked_until_it_is_gone() {
        let dir = RunDir::create("true").unwrap();
        track_container("true", "sakadmin-ssh-test");
        assert!(!stopped(&dir.container));
        // what registered but has no container yet: the stop marks it
        stop_runs();
        assert!(stopped(&dir.container));
        assert!(stopped("sakadmin-ssh-test"));
        // a run that starts afterwards is not stopped
        let next = RunDir::create("true").unwrap();
        assert!(!stopped(&next.container));
        let container = dir.container.clone();
        drop(dir);
        untrack_container("sakadmin-ssh-test");
        assert!(!stopped(&container));
        assert!(!stopped("sakadmin-ssh-test"));
    }

    #[test]
    fn a_container_stopped_on_its_own_leaves_the_other_runs_going() {
        let dir = RunDir::create("true").unwrap();
        track_container("true", "sakadmin-ssh-one");
        track_container("true", "sakadmin-ssh-other");

        stop_container("true", "sakadmin-ssh-one");

        assert!(stopped("sakadmin-ssh-one"));
        assert!(!stopped("sakadmin-ssh-other"));
        assert!(!stopped(&dir.container));
        assert!(dir.path.exists());
        untrack_container("sakadmin-ssh-one");
        untrack_container("sakadmin-ssh-other");
    }

    #[cfg(unix)]
    #[test]
    fn a_stopped_run_is_stopped_while_it_runs_and_fails_as_stopped() {
        let start = |script: &str| {
            std::process::Command::new("sh")
                .args(["-c", script])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        };
        let pump = |child: &mut std::process::Child, stopped: bool| {
            let (sender, receiver) = mpsc::channel();
            let mut stops = 0;
            let mut lines = Vec::new();
            let pumped = pump_output(
                child,
                sender,
                &receiver,
                std::time::Duration::from_secs(60),
                &|| stopped,
                &mut || stops += 1,
                &mut |output| {
                    if let ProvisionOutput::Line(line) = output {
                        lines.push(line);
                    }
                },
            );
            (pumped, stops, lines)
        };

        // the container started after the stop: it is removed and killed, not waited for
        let started = std::time::Instant::now();
        let mut child = start("echo started; exec sleep 30");
        let (pumped, stops, _) = pump(&mut child, true);
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        assert!(pumped.stopped && !pumped.timed_out);
        assert_eq!(stops, 1);
        let failure = outcome(child.wait().unwrap(), pumped).unwrap_err();
        assert_eq!(failure.message, t!("common.provision.stopped"));

        // a run not stopped runs to its end
        let mut child = start("echo one; echo two");
        let (pumped, stops, lines) = pump(&mut child, false);
        assert!(!pumped.stopped && !pumped.timed_out);
        assert_eq!(
            (stops, lines),
            (0, vec!["one".to_string(), "two".to_string()])
        );
        assert!(outcome(child.wait().unwrap(), pumped).is_ok());
    }

    #[test]
    fn a_run_dir_is_never_created_where_something_is() {
        let base = std::env::temp_dir().join(format!(
            "sakadmin-test-{}",
            crate::core::encoding::random_hex::<16>().unwrap()
        ));
        std::fs::create_dir(&base).unwrap();
        let taken = base.join("taken");
        std::fs::create_dir(&taken).unwrap();
        assert!(RunDir::create_at(taken.clone(), "true", "taken".into()).is_err());
        // a link another user put there, to a directory of the victim
        #[cfg(unix)]
        {
            let link = base.join("link");
            std::os::unix::fs::symlink(&taken, &link).unwrap();
            assert!(RunDir::create_at(link, "true", "link".into()).is_err());
            assert_eq!(std::fs::read_dir(&taken).unwrap().count(), 0);
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_run_dir_a_killed_sakadmin_left_behind_goes_with_the_next_run() {
        let base = std::env::temp_dir().join(format!(
            "sakadmin-test-{}",
            crate::core::encoding::random_hex::<16>().unwrap()
        ));
        std::fs::create_dir(&base).unwrap();
        // no process has this id, pid_max is much lower
        let gone = base.join(format!("{RUN_PREFIX}4294967294-ab"));
        let running = base.join(format!("{RUN_PREFIX}{}-ab", std::process::id()));
        let foreign = base.join("other-1-ab");
        for dir in [&gone, &running, &foreign] {
            std::fs::create_dir(dir).unwrap();
        }
        remove_left_behind(&base);
        if cfg!(unix) {
            assert!(!gone.exists());
        }
        assert!(running.exists());
        assert!(foreign.exists());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
