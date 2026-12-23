//! the container runtime the tools run with, docker or podman, and the image of the tools

mod pull;

pub use pull::pull;

use rust_i18n::t;
use sak_desktop_shared::process::{CREATE_NO_WINDOW, set_creation_flags};
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

// tried in this order; sakadmin uses the first one that works
pub const RUNTIMES: &[&str] = &["docker", "podman"];
// a small image that shows that a runtime pulls and runs images (canary/Dockerfile), run by its
// verified digest (`core::images`); fully qualified, without a tty podman refuses a short name
fn canary_image() -> Result<String, String> {
    crate::core::images::reference(crate::core::images::CANARY)
}
const CANARY_ANSWER: &str = "sak-admin-cli-docker-canary";
// the image of the tools (Dockerfile) of the tag of sakadmin (`core::image_tag`), pulled on every
// start: by tag before the pull, by the digest the pull verified (`PINNED`) after it
pub fn image() -> &'static str {
    static TAGGED: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        crate::core::images::tagged(crate::core::images::TOOLS, crate::core::image_tag())
    });
    PINNED.get().map(String::as_str).unwrap_or(&TAGGED)
}
static PINNED: std::sync::OnceLock<String> = std::sync::OnceLock::new();
// the user of the image; only this image answers `id -un` with it
const IMAGE_USER: &str = "sak";
// the timeout of each request to the docker api (the pull is one request) and of each command
// line run of the checks
const API_TIMEOUT_SECONDS: u64 = 3600;

/// the component a container of SAK belongs to; `--filter label=sak.pelle.io/component` lists them
/// all. The containers of the server have it too (the role `backend`). No image has these labels:
/// each container of an image has those of the image
const COMPONENT_LABEL: &str = "sak.pelle.io/component=sakadmin";
/// what a container of sakadmin is for (`Purpose`)
const PURPOSE_LABEL: &str = "sak.pelle.io/purpose";
/// the sakadmin that started it (`core::instances`)
const INSTANCE_LABEL: &str = "sak.pelle.io/instance";

/// what a container of sakadmin is for
#[derive(Clone, Copy, Debug)]
pub(crate) enum Purpose {
    Canary,
    ImageCheck,
    Provisioning,
    Ssh,
}

impl Purpose {
    fn label(self) -> &'static str {
        match self {
            Purpose::Canary => "canary",
            Purpose::ImageCheck => "image-check",
            Purpose::Provisioning => "provisioning",
            Purpose::Ssh => "ssh",
        }
    }
}

/// `run` of a container that goes when it ends, with its labels: the one way sakadmin starts one.
/// `rm --force` of podman waits for the stop timeout of the container, 10 seconds unless set, before
/// it kills one that ignores the signal, longer than `runs` waits for the removal; docker kills at
/// once. Set here, as `rm --time` is new in podman 4
pub(crate) fn run_arguments(runtime: &str, purpose: Purpose) -> Result<Vec<String>, String> {
    let instance = crate::core::instances::id_for(runtime)?;
    let mut arguments = [
        "run",
        "--rm",
        "--label",
        COMPONENT_LABEL,
        "--label",
        &format!("{PURPOSE_LABEL}={}", purpose.label()),
        "--label",
        &format!("{INSTANCE_LABEL}={instance}"),
    ]
    .map(str::to_string)
    .to_vec();
    if runtime == "podman" {
        arguments.push("--stop-timeout=0".to_string());
    }
    Ok(arguments)
}

/// how long the runtime gets to list containers
const LIST_TIMEOUT: Duration = Duration::from_secs(30);

/// the ids of the containers that the sakadmin `instance` started, also those that do not run
pub(crate) fn of_instance(runtime: &str, instance: &str) -> Result<Vec<String>, String> {
    let listed = output_within(
        runtime,
        &[
            "ps",
            "--all",
            "--quiet",
            "--no-trunc",
            "--filter",
            &format!("label={COMPONENT_LABEL}"),
            "--filter",
            &format!("label={INSTANCE_LABEL}={instance}"),
        ],
        LIST_TIMEOUT,
    )?;
    Ok(listed.lines().map(str::to_string).collect())
}

/// the runtime found working on startup
#[derive(Debug, Default)]
pub struct ContainerRuntime(Mutex<Option<&'static str>>);

impl Clone for ContainerRuntime {
    fn clone(&self) -> Self {
        let runtime = ContainerRuntime::default();
        if let Some(found) = self.get() {
            runtime.set(found);
        }
        runtime
    }
}

impl ContainerRuntime {
    pub fn get(&self) -> Option<&'static str> {
        self.0.lock().ok().and_then(|runtime| *runtime)
    }

    /// the runtime, or why nothing can run without one
    pub fn needed(&self) -> Result<&'static str, String> {
        self.get()
            .ok_or_else(|| t!("common.provision.no_runtime").to_string())
    }

    pub fn set(&self, runtime: &'static str) {
        if let Ok(mut current) = self.0.lock() {
            *current = Some(runtime);
        }
    }
}

/// the first of `runtimes` that runs the canary, with its version
pub fn find(runtimes: &[&'static str]) -> Result<(&'static str, String), String> {
    let mut errors = Vec::new();
    for runtime in runtimes {
        match canary(runtime) {
            Ok(version) => return Ok((runtime, version)),
            Err(error) => errors.push(error),
        }
    }
    Err(format!(
        "{}\n\n{}",
        t!("common.checks.container_runtime.needed"),
        errors.join("\n")
    ))
}

// docker answers its version only when its daemon answers, podman has no daemon. The canary is
// pulled every time, so a runtime that cannot reach ghcr.io fails here and not at the image of the
// tools
fn canary(runtime: &str) -> Result<String, String> {
    let not_working = |error: String| {
        t!(
            "common.checks.container_runtime.not_working",
            runtime = runtime,
            error = error
        )
        .to_string()
    };
    let version =
        output(runtime, &["version", "--format", "{{.Client.Version}}"]).map_err(not_working)?;
    let canary = canary_image().map_err(not_working)?;
    let answer =
        run_output(runtime, Purpose::Canary, &["--pull=always", &canary]).map_err(not_working)?;
    if answer != CANARY_ANSWER {
        return Err(not_working(
            t!(
                "common.checks.container_runtime.wrong_answer",
                image = canary.as_str(),
                answer = answer,
                expected = CANARY_ANSWER
            )
            .to_string(),
        ));
    }
    Ok(version)
}

// the trimmed stdout of a run that succeeded, why it did not otherwise
fn output(runtime: &str, args: &[&str]) -> Result<String, String> {
    output_within(runtime, args, Duration::from_secs(API_TIMEOUT_SECONDS))
}

// `output` of a container for `purpose`
fn run_output(runtime: &str, purpose: Purpose, args: &[&str]) -> Result<String, String> {
    let run = run_arguments(runtime, purpose)?;
    let args: Vec<&str> = run
        .iter()
        .map(String::as_str)
        .chain(args.iter().copied())
        .collect();
    output(runtime, &args)
}

// as the api, the command line gets `limit` to answer; a runtime that accepts and never answers
// is stopped then
fn output_within(runtime: &str, args: &[&str], limit: Duration) -> Result<String, String> {
    let mut child = command(runtime)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    // read while it runs, a full pipe would block the child
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            String::from_utf8_lossy(&bytes).trim().to_string()
        })
    };
    let stdout = read(child.stdout.take().map(|pipe| Box::new(pipe) as _));
    let stderr = read(child.stderr.take().map(|pipe| Box::new(pipe) as _));
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(t!(
                "common.checks.container_runtime.no_answer",
                command = format!("{runtime} {}", args.join(" ")),
                seconds = limit.as_secs()
            )
            .to_string());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let stdout = stdout.join().unwrap_or_default();
    let stderr = stderr.join().unwrap_or_default();
    if !status.success() {
        return Err(stderr);
    }
    Ok(stdout)
}

pub(crate) fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    // no console window flashing up for every process the windows release build starts
    set_creation_flags(&mut command, CREATE_NO_WINDOW);
    command
}

/// the runtimes that work on this machine, for the integration tests, which need one at least: only
/// the one of SAK_CONTAINER_RUNTIME when that is set, as scripts/container takes it
#[cfg(test)]
pub(crate) fn working() -> Vec<&'static str> {
    let only = std::env::var("SAK_CONTAINER_RUNTIME").unwrap_or_default();
    let found: Vec<_> = RUNTIMES
        .iter()
        .copied()
        .filter(|runtime| only.is_empty() || only == *runtime)
        .filter(|runtime| succeeds(runtime, &["info"]))
        .collect();
    assert!(
        !found.is_empty(),
        "the integration tests need podman or docker"
    );
    found
}

/// `working`, each with the image of the tools
#[cfg(test)]
pub(crate) fn working_with_image() -> Vec<&'static str> {
    let runtimes = working();
    for runtime in &runtimes {
        assert!(
            succeeds(runtime, &["image", "inspect", image()])
                || succeeds(runtime, &["pull", image()]),
            "{runtime} could not pull {}",
            image()
        );
    }
    runtimes
}

#[cfg(test)]
fn succeeds(runtime: &str, args: &[&str]) -> bool {
    command(runtime)
        .args(args)
        .output()
        .is_ok_and(|output| output.status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_command_that_does_not_answer_in_time_is_stopped() {
        let started = Instant::now();
        let error = output_within("sh", &["-c", "sleep 30"], Duration::from_secs(1)).unwrap_err();
        assert_eq!(
            error,
            "`sh -c sleep 30` did not answer within 1 seconds and was stopped."
        );
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(
            output_within("sh", &["-c", "echo ' ok '"], Duration::from_secs(10)),
            Ok("ok".into())
        );
        assert_eq!(
            output_within(
                "sh",
                &["-c", "echo why >&2; exit 1"],
                Duration::from_secs(10)
            ),
            Err("why".into())
        );
    }

    #[test]
    fn each_container_has_its_labels_and_no_image_does() {
        let instance = crate::core::instances::id().unwrap();
        for (purpose, name) in [
            (Purpose::Canary, "canary"),
            (Purpose::ImageCheck, "image-check"),
            (Purpose::Provisioning, "provisioning"),
            (Purpose::Ssh, "ssh"),
        ] {
            let arguments = format!(
                "run --rm --label sak.pelle.io/component=sakadmin \
                 --label sak.pelle.io/purpose={name} --label sak.pelle.io/instance={instance}"
            );
            assert_eq!(
                run_arguments("docker", purpose).unwrap().join(" "),
                arguments
            );
            // else `rm --force` of podman waits 10 seconds
            assert_eq!(
                run_arguments("podman", purpose).unwrap().join(" "),
                format!("{arguments} --stop-timeout=0")
            );
        }
        for dockerfile in [
            include_str!("../../../../Dockerfile"),
            include_str!("../../../../canary/Dockerfile"),
        ] {
            assert!(!dockerfile.contains("sak.pelle.io/"));
        }
    }

    #[test]
    fn without_a_runtime_the_check_explains_what_is_needed() {
        let error = find(&["sakadmin-no-such-docker", "sakadmin-no-such-podman"]).unwrap_err();
        assert!(
            error.starts_with("sakadmin needs docker or podman"),
            "{error}"
        );
        assert!(
            error.contains("sakadmin-no-such-docker does not work"),
            "{error}"
        );
        assert!(
            error.contains("sakadmin-no-such-podman does not work"),
            "{error}"
        );
    }

    /// the integration tests (`mise run admin-cli:test:integration`): each runtime that works here;
    /// they pull the canary and the image from ghcr.io
    mod integration {
        use super::*;

        #[test]
        fn each_runtime_runs_the_canary() {
            for runtime in working() {
                assert!(canary(runtime).is_ok(), "{:?}", canary(runtime));
            }
        }

        // only docker reports progress, and only when the image is not pulled already
        #[test]
        fn each_runtime_pulls_the_image() {
            for runtime in working() {
                let updates = Mutex::new(Vec::new());
                let on_progress = |fraction: f64, text: &str| {
                    updates
                        .lock()
                        .unwrap()
                        .push(format!("{fraction:.3} {text}"));
                };
                assert_eq!(pull(runtime, &on_progress), Ok(()), "{runtime}");
                let updates = updates.into_inner().unwrap();
                eprintln!(
                    "{runtime}: {} updates, the last {:?}",
                    updates.len(),
                    updates.last()
                );
            }
        }

        #[test]
        fn the_next_runtime_is_tried_when_one_is_missing() {
            for works in working() {
                let (runtime, _) = find(&["sakadmin-no-such-runtime", works]).unwrap();
                assert_eq!(runtime, works);
            }
        }
    }
}
