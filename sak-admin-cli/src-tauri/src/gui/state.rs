//! what the window keeps between its commands: the work that runs, the deploy the last check
//! planned and the settings of the deployment whose page is open

use crate::core::deployments::{DeploymentRequest, Detected, Seen};
use futures_util::future::{AbortHandle, Abortable};
use sak_desktop_shared::response::ErrorResponse;
use std::sync::Mutex;

/// the work of the window that runs, an apply or a maintenance: cancel stops it, a restart waits
/// for it
#[derive(Default)]
pub struct RunningWork(Mutex<Running>);

/// the works that run, each by its number, and the number of the next one
#[derive(Default)]
struct Running {
    next: u64,
    works: Vec<(u64, AbortHandle)>,
    /// the app quits or starts again: no work starts any more
    closing: bool,
}

impl RunningWork {
    pub fn is_running(&self) -> bool {
        self.0.lock().is_ok_and(|running| !running.works.is_empty())
    }

    /// `work` until it ends, or until cancel stops it: then the error says so.
    /// Each work removes only itself when it ends, so one that still runs stays known to cancel
    /// and to a restart
    pub async fn run<T, E: Into<ErrorResponse>>(
        &self,
        work: impl std::future::Future<Output = Result<T, E>>,
    ) -> Result<T, ErrorResponse> {
        let (abort, registration) = AbortHandle::new_pair();
        let number = match self.0.lock() {
            Ok(running) if running.closing => return Err(crate::gui::errors::cancelled()),
            Ok(mut running) => {
                running.next += 1;
                let number = running.next;
                running.works.push((number, abort));
                Some(number)
            }
            Err(_) => None,
        };
        let result = Abortable::new(work, registration).await;
        if let (Ok(mut running), Some(number)) = (self.0.lock(), number) {
            running.works.retain(|(work, _)| *work != number);
        }
        match result {
            Ok(ended) => ended.map_err(Into::into),
            Err(_) => Err(crate::gui::errors::cancelled()),
        }
    }

    /// for a restart: false while a work runs. Else none starts any more, in the same step, so the
    /// restart stops none that starts while it waits
    pub fn close_unless_running(&self) -> bool {
        self.0.lock().is_ok_and(|mut running| {
            running.closing |= running.works.is_empty();
            running.closing
        })
    }

    /// for a quit: stops every work that runs, none starts any more
    pub fn close(&self) {
        if let Ok(mut running) = self.0.lock() {
            running.closing = true;
        }
        self.cancel();
    }

    /// stops every work that runs
    pub fn cancel(&self) {
        let works = self
            .0
            .lock()
            .map(|mut running| std::mem::take(&mut running.works))
            .unwrap_or_default();
        for (_, abort) in works {
            abort.abort();
        }
    }
}

/// the deploy the last check of the page of a deployment planned, for `apply_checked`. Only the
/// newest check is kept and a deploy names its check, so a check that ends after a newer one (e.g.
/// of another deployment the user opened since) is never applied
#[derive(Default)]
pub struct CheckedDeployment(Mutex<Checks>);

#[derive(Default)]
struct Checks {
    /// the number of the newest check that started
    newest: u64,
    /// the newest check that ended, with its number and what its plan showed
    done: Option<(u64, DeploymentRequest, Seen)>,
}

impl CheckedDeployment {
    /// the number of a check that starts; what an older check kept goes
    pub(crate) fn start(&self) -> u64 {
        let mut checks = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        checks.newest += 1;
        checks.done = None;
        checks.newest
    }

    /// keeps the deploy of the check `number` and what its plan showed, unless a newer check
    /// started meanwhile
    pub(crate) fn done(&self, number: u64, deployment: DeploymentRequest, seen: Seen) {
        let mut checks = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if checks.newest == number {
            checks.done = Some((number, deployment, seen));
        }
    }

    /// the deploy of the check `number` and what its plan showed, once; none when it is not the
    /// newest check that ended
    pub(crate) fn take(&self, number: u64) -> Option<(DeploymentRequest, Seen)> {
        let mut checks = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match checks.done.take() {
            Some((done, deployment, seen)) if done == number => Some((deployment, seen)),
            other => {
                checks.done = other;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {

    #[tokio::test]
    async fn a_work_that_ends_leaves_the_one_that_still_runs_known() {
        let running = std::sync::Arc::new(RunningWork::default());
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let long = {
            let running = running.clone();
            tokio::spawn(async move {
                running
                    .run(async {
                        let _ = wait.await;
                        Ok::<_, ErrorResponse>(())
                    })
                    .await
            })
        };
        tokio::task::yield_now().await;
        assert!(running.is_running());
        // a second work starts and ends while the first still runs
        running
            .run(async { Ok::<_, ErrorResponse>(()) })
            .await
            .unwrap();
        assert!(running.is_running(), "the first work is still running");
        let _ = release.send(());
        long.await.unwrap().unwrap();
        assert!(!running.is_running());
    }

    use super::*;

    /// whether a work that ends at once starts
    async fn starts(running: &RunningWork) -> bool {
        let mut started = false;
        let work = async {
            started = true;
            Ok::<_, ErrorResponse>(())
        };
        let ended = running.run(work).await;
        assert_eq!(ended.is_ok(), started);
        started
    }

    #[tokio::test]
    async fn no_work_starts_once_a_restart_or_a_quit_began_and_a_refused_restart_stops_none() {
        let running = std::sync::Arc::new(RunningWork::default());
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let long = {
            let running = running.clone();
            tokio::spawn(async move {
                let work = async {
                    let _ = wait.await;
                    Ok::<_, ErrorResponse>(())
                };
                running.run(work).await
            })
        };
        tokio::task::yield_now().await;
        assert!(!running.close_unless_running());
        assert!(starts(&running).await, "a refused restart changes nothing");
        let _ = release.send(());
        long.await.unwrap().unwrap();
        assert!(running.close_unless_running());
        assert!(!starts(&running).await);

        let quits = RunningWork::default();
        // a cancel is no quit
        quits.cancel();
        assert!(starts(&quits).await);
        quits.close();
        assert!(!starts(&quits).await);
    }

    fn deployment(name: &str) -> DeploymentRequest {
        DeploymentRequest::as_it_is(name, "", sak_cloud::hetzner::api::Location::nbg1)
    }

    #[test]
    fn a_deploy_applies_only_the_newest_check_it_names() {
        let checked = CheckedDeployment::default();
        // the page of alpha checks, the user goes back and opens beta, which checks too
        let alpha = checked.start();
        let beta = checked.start();
        // beta ends first, alpha after it: alpha is not kept
        checked.done(beta, deployment("beta"), Vec::new());
        checked.done(alpha, deployment("alpha"), Vec::new());
        assert!(checked.take(alpha).is_none());
        assert_eq!(checked.take(beta).unwrap().0.name, "beta");
        // once
        assert!(checked.take(beta).is_none());

        // a deploy that names an older check leaves the newest one as it is
        let gamma = checked.start();
        checked.done(gamma, deployment("gamma"), Vec::new());
        assert!(checked.take(beta).is_none());
        assert_eq!(checked.take(gamma).unwrap().0.name, "gamma");

        // a check that starts drops what the one before kept
        let delta = checked.start();
        checked.done(delta, deployment("delta"), Vec::new());
        checked.start();
        assert!(checked.take(delta).is_none());
    }
}

/// the settings of the deployment whose page is open, read once when the page opened
/// (`deployment_settings`): its check, the config form and their deploys take them from
/// here instead of asking the deployment again
#[derive(Default)]
pub struct LoadedSettings(Mutex<Option<(String, Detected)>>);

impl LoadedSettings {
    pub fn set(&self, name: &str, detected: Detected) {
        if let Ok(mut loaded) = self.0.lock() {
            *loaded = Some((name.to_string(), detected));
        }
    }

    /// the settings of the deployment `name`, none when another one's page was opened last
    pub fn get(&self, name: &str) -> Option<Detected> {
        self.0.lock().ok().and_then(|loaded| {
            loaded
                .as_ref()
                .filter(|(loaded, _)| loaded == name)
                .map(|(_, detected)| detected.clone())
        })
    }
}
