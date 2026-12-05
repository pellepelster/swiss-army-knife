//! the maintenance of the server of a deployment: reboot status, package update, restart of the
//! services on old libraries, coordinated reboot. `sak-backend` on the server does the work and
//! answers as json on stdout; each line of its stderr goes to the caller while it runs

use crate::core::deployments::DeploymentManager;
use crate::core::error::SakadminError;
use crate::core::i18n::Hint;
use crate::core::providers::Tokens;
use crate::core::sak_backend;
use crate::core::ssh::{SshTarget, limited};
use rust_i18n::t;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;

/// how long each command may take on the server. `sak-backend` waits up to 10 minutes for an apt
/// or dpkg that runs (`backend_apt_wait`) before an update or a reboot starts
const STATUS_TIMEOUT: Duration = Duration::from_secs(2 * 60);
const UPDATE_TIMEOUT: Duration = Duration::from_secs(45 * 60);
const RESTART_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const REBOOT_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// a package that changed: its version before (none for one installed new) and after
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PackageChange {
    pub package: String,
    #[serde(default)]
    pub from: Option<String>,
    pub to: String,
    /// when dpkg changed it, for the upgrades since the boot
    #[serde(default)]
    pub time: Option<String>,
}

/// why a reboot is pending, as `sak-backend` names it
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Reason {
    /// a newer kernel is installed than the one running
    Kernel,
    /// a package asked for it (`/run/reboot-required`)
    RebootRequired,
    /// one a newer script names, shown as it is
    #[serde(untagged)]
    Other(String),
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Kernel {
    pub running: String,
    pub installed: String,
}

/// `sak-backend reboot-pending`
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct RebootStatus {
    pub reboot_pending: bool,
    pub reasons: Vec<Reason>,
    pub kernel: Kernel,
    /// the services that still run old libraries
    pub services: Vec<String>,
    pub updates_since_boot: Vec<PackageChange>,
    pub booted_at: String,
}

/// `sak-backend update`
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct UpdateResult {
    pub upgraded: Vec<PackageChange>,
    pub installed: Vec<PackageChange>,
    pub reboot_pending: bool,
    pub reasons: Vec<Reason>,
}

/// `sak-backend restart-services`
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct RestartResult {
    pub restarted: Vec<String>,
    /// the services a restart would break, only a reboot renews them
    pub skipped: Vec<String>,
    pub failed: Vec<String>,
    /// the services still on old libraries afterwards
    pub services: Vec<String>,
    pub reboot_pending: bool,
    pub reasons: Vec<Reason>,
}

/// `sak-backend reboot`
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct RebootResult {
    pub rebooting: bool,
    /// when the server goes down
    #[serde(default)]
    pub at: Option<String>,
    pub reasons: Vec<Reason>,
}

/// whether a reboot of the server is pending, why, and what dpkg upgraded since its boot
fn status(
    runtime: &str,
    target: &SshTarget,
    on_line: &mut (dyn FnMut(String) + Send),
) -> Result<RebootStatus, String> {
    sak_backend::run_json(
        runtime,
        target,
        sak_backend::Command::RebootPending,
        on_line,
    )
}

/// upgrades all packages of the server, none is removed
fn update(
    runtime: &str,
    target: &SshTarget,
    on_line: &mut (dyn FnMut(String) + Send),
) -> Result<UpdateResult, String> {
    sak_backend::run_json(runtime, target, sak_backend::Command::Update, on_line)
}

/// restarts the services on old libraries: the deployment in order, ssh last, never the bus of the
/// system or the sessions of the users
fn restart_services(
    runtime: &str,
    target: &SshTarget,
    on_line: &mut (dyn FnMut(String) + Send),
) -> Result<RestartResult, String> {
    sak_backend::run_json(
        runtime,
        target,
        sak_backend::Command::RestartServices,
        on_line,
    )
}

/// stops the deployment in order and reboots the server; with `if_pending` only when a reboot
/// is pending
fn reboot(
    runtime: &str,
    target: &SshTarget,
    if_pending: bool,
    on_line: &mut (dyn FnMut(String) + Send),
) -> Result<RebootResult, String> {
    sak_backend::run_json(
        runtime,
        target,
        sak_backend::Command::Reboot { if_pending },
        on_line,
    )
}

/// what a maintenance does on the server of a deployment
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Status,
    /// afterwards with `reboot_server` a reboot when one is pending, waited for; else with
    /// `restart_services` a restart of the services on old libraries
    Update {
        restart_services: bool,
        reboot_server: bool,
    },
    RestartServices,
    /// `if_pending`: only when a reboot is pending; `wait`: until the deployment answers again
    Reboot {
        if_pending: bool,
        wait: bool,
    },
}

/// the answer of a maintenance as the server gave it
#[derive(Clone, Debug)]
pub enum Answer {
    Status(RebootStatus),
    /// `then`: the restart of the services or the reboot that followed the update; `failed`: why
    /// that failed, the update itself is done and stays told (DA-76)
    Update {
        update: UpdateResult,
        then: Option<Box<Answer>>,
        failed: Option<SakadminError>,
    },
    RestartServices(RestartResult),
    /// `back`: the deployment answered again after the reboot
    Reboot {
        reboot: RebootResult,
        back: bool,
    },
}

impl Answer {
    /// why the step after an update failed
    pub fn failed(&self) -> Option<&SakadminError> {
        match self {
            Answer::Update { failed, .. } => failed.as_ref(),
            _ => None,
        }
    }

    /// the answer as lines; a hint follows an update after which a reboot is pending, `hint_text`
    /// says it the way of the command line or of the window
    pub fn lines(&self, name: &str, hint_text: &dyn Fn(&Hint) -> String) -> Vec<Line> {
        let reboot = || {
            Line::warn(hint_text(&Hint::Reboot {
                name: name.to_string(),
            }))
        };
        match self {
            Answer::Status(status) => status_lines(name, status),
            Answer::Update { update, then, .. } => {
                let mut lines = update_lines(name, update);
                match then {
                    // what followed says itself whether a reboot is still pending
                    Some(then) => lines.extend(then.lines(name, hint_text)),
                    None if update.reboot_pending => lines.push(reboot()),
                    None => {}
                }
                lines
            }
            Answer::RestartServices(restart) => {
                let mut lines = restart_lines(restart);
                if restart.reboot_pending {
                    lines.push(reboot());
                }
                lines
            }
            // the reboot itself went by while the deployment was waited for
            Answer::Reboot { back: true, .. } => {
                vec![Line::info(t!("common.maintenance.back", name = name))]
            }
            Answer::Reboot { reboot, .. } => vec![reboot_line(name, reboot)],
        }
    }
}

/// the maintenance `action` on the server of the deployment `name`, its password checked first.
/// Each line of the server and each step goes to `on_line` while it runs; each command on the
/// server has its timeout (`limited`)
pub async fn perform(
    manager: &DeploymentManager,
    tokens: Tokens,
    container: &crate::core::container::ContainerRuntime,
    name: &str,
    password: &str,
    action: Action,
    on_line: impl FnMut(String) + Send + Clone + 'static,
) -> Result<Answer, SakadminError> {
    let target = Arc::new(manager.ssh_target(tokens.clone(), name, password).await?);
    let runtime = container.needed()?;
    let mut on_step = on_line.clone();
    on_step(
        t!(
            "common.maintenance.connecting",
            name = name,
            host = target.host.as_str()
        )
        .to_string(),
    );
    let server = Server {
        manager,
        tokens,
        runtime,
        target,
        name,
        password,
    };
    match action {
        Action::Status => Ok(Answer::Status(
            server.run(STATUS_TIMEOUT, on_line, status).await?,
        )),
        Action::Update {
            restart_services,
            reboot_server,
        } => {
            let update = server.run(UPDATE_TIMEOUT, on_line.clone(), update).await?;
            let then = if reboot_server && update.reboot_pending {
                Some(server.reboot(true, true, on_line).await)
            } else if restart_services {
                Some(server.restart(on_line).await)
            } else {
                None
            };
            // the packages are updated whatever follows: a failure of the step after it keeps them told
            let (then, failed) = match then {
                Some(Ok(then)) => (Some(Box::new(then)), None),
                Some(Err(error)) => (None, Some(error)),
                None => (None, None),
            };
            Ok(Answer::Update {
                update,
                then,
                failed,
            })
        }
        Action::RestartServices => server.restart(on_line).await,
        Action::Reboot { if_pending, wait } => server.reboot(if_pending, wait, on_line).await,
    }
}

/// the server of a maintenance, and what finds it again after a reboot
struct Server<'a> {
    manager: &'a DeploymentManager,
    tokens: Tokens,
    runtime: &'static str,
    target: Arc<SshTarget>,
    name: &'a str,
    password: &'a str,
}

impl Server<'_> {
    /// `command` on the server, at most for `limit` (`limited`)
    async fn run<T: Send + 'static>(
        &self,
        limit: Duration,
        mut on_line: impl FnMut(String) + Send + 'static,
        command: impl FnOnce(&str, &SshTarget, &mut (dyn FnMut(String) + Send)) -> Result<T, String>
        + Send
        + 'static,
    ) -> Result<T, String> {
        let (runtime, target) = (self.runtime, self.target.clone());
        limited(limit, move || command(runtime, &target, &mut on_line)).await
    }

    async fn restart(
        &self,
        on_line: impl FnMut(String) + Send + 'static,
    ) -> Result<Answer, SakadminError> {
        Ok(Answer::RestartServices(
            self.run(RESTART_TIMEOUT, on_line, restart_services).await?,
        ))
    }

    /// the reboot, with `if_pending` only when one is pending; with `wait` until the deployment
    /// answers again
    async fn reboot(
        self,
        if_pending: bool,
        wait: bool,
        on_line: impl FnMut(String) + Send + Clone + 'static,
    ) -> Result<Answer, SakadminError> {
        let command =
            move |runtime: &str, target: &SshTarget, on_line: &mut (dyn FnMut(String) + Send)| {
                reboot(runtime, target, if_pending, on_line)
            };
        let reboot = self.run(REBOOT_TIMEOUT, on_line.clone(), command).await?;
        if !(reboot.rebooting && wait) {
            return Ok(Answer::Reboot {
                reboot,
                back: false,
            });
        }
        // the wait takes minutes, what it waits for is said first
        let mut on_step = on_line;
        on_step(reboot_line(self.name, &reboot).text);
        wait_after_reboot(
            self.manager,
            self.tokens,
            self.name,
            self.password,
            &mut on_step,
        )
        .await?;
        Ok(Answer::Reboot { reboot, back: true })
    }
}

/// a line of an answer; `warn` for one that asks for something to be done
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Line {
    pub warn: bool,
    pub text: String,
}

impl Line {
    fn info(text: impl Into<String>) -> Self {
        Line {
            warn: false,
            text: text.into(),
        }
    }

    fn warn(text: impl Into<String>) -> Self {
        Line {
            warn: true,
            text: text.into(),
        }
    }
}

/// the answer of `status`: whether a reboot is pending and why, the services on old libraries,
/// the upgrades since the boot
fn status_lines(name: &str, status: &RebootStatus) -> Vec<Line> {
    let mut lines = Vec::new();
    if status.reboot_pending {
        let reasons: Vec<String> = status
            .reasons
            .iter()
            .map(|reason| match reason {
                Reason::Kernel => t!(
                    "common.maintenance.reason_kernel",
                    running = status.kernel.running.as_str(),
                    installed = status.kernel.installed.as_str()
                )
                .to_string(),
                Reason::RebootRequired => {
                    t!("common.maintenance.reason_reboot_required").to_string()
                }
                Reason::Other(other) => other.clone(),
            })
            .collect();
        lines.push(Line::warn(t!(
            "common.maintenance.pending",
            name = name,
            reasons = reasons.join(", ")
        )));
    } else {
        lines.push(Line::info(t!(
            "common.maintenance.not_pending",
            name = name
        )));
    }
    if !status.services.is_empty() {
        lines.push(Line::info(t!(
            "common.maintenance.services",
            services = status.services.join(", ")
        )));
    }
    if !status.updates_since_boot.is_empty() {
        lines.push(Line::info(t!(
            "common.maintenance.since_boot",
            time = status.booted_at.as_str()
        )));
        lines.extend(
            status
                .updates_since_boot
                .iter()
                .map(|change| Line::info(change_line(change))),
        );
    }
    lines
}

/// the answer of `update`: each package that changed and how many; what to do about a pending
/// reboot is up to the caller
fn update_lines(name: &str, update: &UpdateResult) -> Vec<Line> {
    let mut lines: Vec<Line> = update
        .upgraded
        .iter()
        .chain(&update.installed)
        .map(|change| Line::info(change_line(change)))
        .collect();
    lines.push(Line::info(if lines.is_empty() {
        t!("common.maintenance.up_to_date", name = name)
    } else {
        t!(
            "common.maintenance.updated",
            upgraded = update.upgraded.len(),
            installed = update.installed.len()
        )
    }));
    lines
}

/// the answer of `restart-services`: what was restarted, what failed, what only a reboot renews;
/// whether a reboot is pending is up to the caller
fn restart_lines(restart: &RestartResult) -> Vec<Line> {
    let mut lines = Vec::new();
    if restart.restarted.is_empty() && restart.failed.is_empty() && restart.skipped.is_empty() {
        lines.push(Line::info(t!("common.maintenance.no_restart")));
    }
    if !restart.restarted.is_empty() {
        lines.push(Line::info(t!(
            "common.maintenance.restarted",
            services = restart.restarted.join(", ")
        )));
    }
    if !restart.failed.is_empty() {
        lines.push(Line::warn(t!(
            "common.maintenance.restart_failed",
            services = restart.failed.join(", ")
        )));
    }
    if !restart.skipped.is_empty() {
        lines.push(Line::warn(t!(
            "common.maintenance.restart_skipped",
            services = restart.skipped.join(", ")
        )));
    }
    lines
}

/// the answer of `reboot`: when the server goes down, or that nothing was changed
fn reboot_line(name: &str, reboot: &RebootResult) -> Line {
    if reboot.rebooting {
        Line::info(t!(
            "common.maintenance.rebooting",
            name = name,
            at = reboot.at.as_deref().unwrap_or_default()
        ))
    } else {
        Line::info(t!("common.maintenance.reboot_not_pending", name = name))
    }
}

/// `openssl 3.5.1-1 → 3.5.4-1`, or `linux-image-6.12.41 6.12.41-1 (new)`
fn change_line(change: &PackageChange) -> String {
    match &change.from {
        Some(from) => format!("{} {from} → {}", change.package, change.to),
        None => t!(
            "common.maintenance.installed_new",
            package = change.package.as_str(),
            to = change.to.as_str()
        )
        .to_string(),
    }
}

/// waits until the deployment answers at its public endpoint again, after a reboot of its server;
/// the wait goes to `on_line`
async fn wait_after_reboot(
    manager: &DeploymentManager,
    tokens: Tokens,
    name: &str,
    password: &str,
    on_line: &mut (dyn FnMut(String) + Send),
) -> Result<(), SakadminError> {
    let endpoint = manager.public_endpoint(tokens, name, password).await?;
    // the server goes down some seconds after the answer; before that it answers no request,
    // the ingress stopped first
    tokio::time::sleep(Duration::from_secs(10)).await;
    on_line(
        t!(
            "common.deployments.waiting_for_api",
            url = endpoint.url.as_str()
        )
        .to_string(),
    );
    crate::core::config::wait_for_api(
        &endpoint.url,
        endpoint.address,
        endpoint.trust,
        crate::core::config::API_WAIT,
        Duration::from_secs(5),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answers_of_the_script_are_read() {
        let status: RebootStatus = serde_json::from_slice(br#"{"reboot_pending": true, "reasons": ["kernel"],
                 "kernel": {"running": "6.12.38+deb13-amd64", "installed": "6.12.41+deb13-amd64"},
                 "services": ["dbus.service"],
                 "updates_since_boot": [{"package": "openssl", "from": "3.5.1-1", "to": "3.5.4-1", "time": "2026-10-30T03:12:44Z"}],
                 "booted_at": "2026-10-21T04:00:12Z"}"#,
        )
        .unwrap();
        assert!(status.reboot_pending);
        assert_eq!(
            status.updates_since_boot[0].from.as_deref(),
            Some("3.5.1-1")
        );

        let update: UpdateResult = serde_json::from_slice(br#"{"upgraded": [], "installed": [{"package": "linux-image-6.12.41", "to": "6.12.41-1"}],
                 "reboot_pending": true, "reasons": ["kernel"]}"#,
        )
        .unwrap();
        assert_eq!(update.installed[0].from, None);

        let restart: RestartResult = serde_json::from_slice(
            br#"{"restarted": ["cron.service"], "skipped": ["dbus.service"], "failed": [],
                 "services": ["dbus.service"], "reboot_pending": false, "reasons": []}"#,
        )
        .unwrap();
        assert_eq!(restart.skipped, ["dbus.service"]);

        let reboot: RebootResult =
            serde_json::from_slice(br#"{"rebooting": false, "reasons": []}"#).unwrap();
        assert!(!reboot.rebooting);

        // the reasons by name, one the script names later as it is, and back to json the same
        let reasons: Vec<Reason> =
            serde_json::from_slice(br#"["kernel", "reboot-required", "firmware"]"#).unwrap();
        assert_eq!(
            reasons,
            [
                Reason::Kernel,
                Reason::RebootRequired,
                Reason::Other("firmware".to_string())
            ]
        );
        assert_eq!(
            serde_json::to_string(&reasons).unwrap(),
            r#"["kernel","reboot-required","firmware"]"#
        );
    }

    #[test]
    fn the_answers_read_as_lines_with_the_reasons_and_the_changes_of_packages() {
        let change = |package: &str, from: Option<&str>, to: &str| PackageChange {
            package: package.to_string(),
            from: from.map(String::from),
            to: to.to_string(),
            time: None,
        };
        let status = RebootStatus {
            reboot_pending: true,
            reasons: vec![Reason::Kernel],
            kernel: Kernel {
                running: "6.12.38".to_string(),
                installed: "6.12.41".to_string(),
            },
            services: vec!["dbus.service".to_string()],
            updates_since_boot: vec![change("openssl", Some("3.5.1-1"), "3.5.4-1")],
            booted_at: "2026-10-21T04:00:12Z".to_string(),
        };
        let lines: Vec<String> = Answer::Status(status)
            .lines("alpha", &|_| "HINT".to_string())
            .into_iter()
            .map(|line| line.text)
            .collect();
        assert_eq!(
            lines[0],
            "A reboot of alpha is pending: kernel 6.12.38 → 6.12.41."
        );
        assert_eq!(lines[1], "Services using old libraries: dbus.service");
        assert_eq!(lines.last().unwrap(), "openssl 3.5.1-1 → 3.5.4-1");

        let update = UpdateResult {
            upgraded: vec![change("openssl", Some("3.5.1-1"), "3.5.4-1")],
            installed: vec![change("linux-image-6.12.41", None, "6.12.41-1")],
            reboot_pending: true,
            reasons: vec![Reason::Kernel],
        };
        let lines: Vec<String> = Answer::Update {
            update: update.clone(),
            then: None,
            failed: None,
        }
        .lines("alpha", &|_| "HINT".to_string())
        .into_iter()
        .map(|line| line.text)
        .collect();
        assert_eq!(
            lines,
            [
                "openssl 3.5.1-1 → 3.5.4-1",
                "linux-image-6.12.41 6.12.41-1 (new)",
                "1 packages upgraded, 1 installed.",
                "HINT"
            ]
        );
        let nothing = UpdateResult {
            upgraded: vec![],
            installed: vec![],
            reboot_pending: false,
            reasons: vec![],
        };
        assert_eq!(
            Answer::Update {
                update: nothing,
                then: None,
                failed: None,
            }
            .lines("alpha", &|_| "HINT".to_string())[0]
                .text,
            "All packages of alpha are up-to-date."
        );

        // a restart of the services after the update: the hint follows the restart, not the update
        let restart = RestartResult {
            restarted: vec!["cron.service".to_string(), "ssh.service".to_string()],
            skipped: vec!["dbus.service".to_string()],
            failed: vec!["broken.service".to_string()],
            services: vec!["dbus.service".to_string(), "broken.service".to_string()],
            reboot_pending: true,
            reasons: vec![Reason::Kernel],
        };
        // a reboot after the update that failed: the update is told, and that the reboot is pending
        // still (DA-76)
        let rebooted = Answer::Update {
            update: update.clone(),
            then: None,
            failed: Some(SakadminError::from("the reboot failed".to_string())),
        };
        let texts: Vec<String> = rebooted
            .lines("alpha", &|_| "HINT".to_string())
            .into_iter()
            .map(|line| line.text)
            .collect();
        assert_eq!(texts[0], "openssl 3.5.1-1 → 3.5.4-1");
        assert_eq!(texts.last().unwrap(), "HINT");
        assert_eq!(
            rebooted.failed().map(|error| error.message.as_str()),
            Some("the reboot failed")
        );
        assert_eq!(
            Answer::Update {
                update: update.clone(),
                then: None,
                failed: None
            }
            .failed(),
            None
        );

        let lines: Vec<Line> = Answer::Update {
            update,
            then: Some(Box::new(Answer::RestartServices(restart))),
            failed: None,
        }
        .lines("alpha", &|_| "HINT".to_string());
        let texts: Vec<&str> = lines[3..].iter().map(|line| line.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Restarted: cron.service, ssh.service",
                "Failed to restart: broken.service",
                "Not restarted, only a reboot renews them: dbus.service",
                "HINT"
            ]
        );
        assert_eq!(lines.iter().filter(|line| line.text == "HINT").count(), 1);
        assert!(lines[4..].iter().all(|line| line.warn));
        let nothing_to_restart = RestartResult {
            restarted: vec![],
            skipped: vec![],
            failed: vec![],
            services: vec![],
            reboot_pending: false,
            reasons: vec![],
        };
        assert_eq!(
            Answer::RestartServices(nothing_to_restart).lines("alpha", &|_| "HINT".to_string())[0]
                .text,
            "No service runs old libraries, none was restarted."
        );

        // a reboot that was waited for ends with the deployment answering again; the reboot
        // itself went by as a step
        let reboot = RebootResult {
            rebooting: true,
            at: Some("2026-10-30T04:00:05Z".to_string()),
            reasons: vec![],
        };
        let waited = Answer::Reboot {
            reboot: reboot.clone(),
            back: true,
        };
        assert_eq!(
            waited.lines("alpha", &|_| "HINT".to_string())[0].text,
            "The SAK instance alpha answers again."
        );
        let not_waited = Answer::Reboot {
            reboot,
            back: false,
        };
        assert_eq!(
            not_waited.lines("alpha", &|_| "HINT".to_string())[0].text,
            "The SAK instance alpha is stopped, its server reboots at 2026-10-30T04:00:05Z."
        );
    }

    #[tokio::test]
    async fn a_command_ends_with_its_answer_or_at_its_timeout() {
        let answer = limited(Duration::from_secs(5), || Ok(7)).await;
        assert_eq!(answer, Ok(7));
        let failed = limited(Duration::from_secs(5), || {
            Err::<i32, _>("failed".to_string())
        })
        .await;
        assert_eq!(failed, Err("failed".to_string()));
        let late = limited(Duration::from_millis(50), || {
            std::thread::sleep(Duration::from_millis(500));
            Ok(7)
        })
        .await;
        assert_eq!(
            late,
            Err(t!("common.maintenance.timeout", minutes = 0).to_string())
        );
    }

    #[tokio::test]
    async fn a_timeout_stops_the_session_of_its_command_not_another_run() {
        use crate::core::runs::{stopped, track_container};
        // a provisioning at the same time
        track_container("true", "sakadmin-run-other");
        let (started, session) = std::sync::mpsc::channel();

        let late = limited(Duration::from_millis(50), move || {
            started
                .send(crate::core::ssh::tests::start_session("true"))
                .unwrap();
            std::thread::sleep(Duration::from_millis(500));
            Ok(())
        })
        .await;

        assert!(late.is_err());
        let session = session.recv().unwrap();
        assert!(stopped(&session));
        assert!(!stopped("sakadmin-run-other"));
    }
}
