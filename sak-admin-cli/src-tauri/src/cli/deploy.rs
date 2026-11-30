//! the commands about deployments as a whole: the list, and a create, deploy or destroy with its
//! plan

use super::*;
use crate::core::deployments::PlanResponse;

pub(super) async fn list(
    manager: &DeploymentManager,
    provider: &HetznerToken,
) -> Result<(), SakadminError> {
    let deployments = manager.list(provider.tokens()).await?;
    if deployments.is_empty() {
        log(Level::Info, t!("cli.deployments.empty"));
    }
    for deployment in deployments {
        let location = deployment
            .location
            .map(|location| location.to_string())
            .unwrap_or_default();
        log(
            Level::Info,
            format!(
                "{} {} {} {}",
                deployment.name,
                t!(format!(
                    "common.deployments.status.{}",
                    key(&deployment.status)
                )),
                location,
                deployment.provider.name
            )
            .trim_end(),
        );
        // where its users open the apps, known from the root domain of its resources
        if let Some(url) = &deployment.frontend_url {
            log(
                Level::Info,
                format!("{}: {url}", t!("common.deployments.address")),
            );
        }
        if let Some(error) = &deployment.error {
            log(
                Level::Warn,
                t!(
                    "common.deployments.not_compared",
                    name = deployment.name,
                    error = error
                ),
            );
        }
        for resource in deployment.resources {
            let resource_name = title(&key(&resource.kind), &resource.name);
            // its status, then its detail; a resource that was not compared shows its detail only
            let status = resource.status.map(ResourceStatus::of);
            let detail = resource
                .detail
                .filter(|_| status != Some(ResourceStatus::Missing));
            let line = match (status, detail) {
                (Some(status), Some(detail)) => {
                    format!("{resource_name} {}, {detail}", t!(status.text_key()))
                }
                (Some(status), None) => format!("{resource_name} {}", t!(status.text_key())),
                (None, detail) => format!("{resource_name} {}", detail.unwrap_or_default()),
            };
            log(Level::Info, line.trim_end());
            for change in resource.changes {
                log(Level::Warn, format!("{resource_name} {change}"));
            }
        }
    }
    Ok(())
}

/// a create, deploy or destroy: plans, prints the plan and applies it, as the plan page of the
/// window does; a plan that deletes or replaces resources asks first, unless --yes. Prints each
/// resource when it is done; the output of ansible only with --show-log
pub(super) async fn plan_and_apply(
    manager: &DeploymentManager,
    provider: &HetznerToken,
    deployment: &DeploymentRequest,
    runtime: &ContainerRuntime,
    args: &DeploymentArgs,
) -> Result<(), SakadminError> {
    let DeploymentArgs { show_log, yes, .. } = *args;
    // the project and the markers are read once, for the plan and the apply
    let prepared = manager.prepare(provider.tokens(), deployment).await?;
    let planned = manager.plan_prepared(prepared, runtime).await?;
    let plan = &planned.plan;
    let texts = PlanTexts::of(plan);
    print_plan(deployment.intent, plan, &texts);
    if plan.destroys() && !yes {
        confirm_plan(&plan.name)?;
    }

    let mut report = |event: DeploymentEvent| {
        if let Some((level, line)) = texts.line(event, show_log) {
            log(level, line);
        }
    };
    manager.apply(planned, runtime, &mut report).await?;
    let done = match deployment.intent {
        Intent::Destroy if deployment.delete_data => {
            t!("cli.destroyed_with_data", name = deployment.name)
        }
        Intent::Destroy => t!("cli.destroyed", name = deployment.name),
        _ => t!("cli.done", name = deployment.name),
    };
    log(Level::Info, done);
    Ok(())
}

/// the intro of a plan, then each resource with its changes
fn print_plan(intent: Intent, plan: &PlanResponse, texts: &PlanTexts) {
    let intro = match intent {
        Intent::Create => t!("common.plan.intro"),
        Intent::Deploy => t!("common.plan.intro_deploy"),
        Intent::Destroy => t!("common.plan.intro_destroy"),
    };
    log(Level::Info, format!("{intro} {}", plan.name));
    for resource in &plan.resources {
        let status = t!(resource.resource_status.text_key());
        let action = resource
            .action
            .map(|action| format!(", {}", t!(action.text_key())))
            .unwrap_or_default();
        let level = if resource.action == Some(PlanAction::WillDestroy) {
            Level::Warn
        } else {
            Level::Info
        };
        let title = texts.title(&resource.resource);
        log(level, format!("{title} {status}{action}"));
        for change in &resource.changes {
            log(Level::Warn, format!("{title} {change}"));
        }
    }
}

/// what the lines of an apply say of the resources of its plan
pub(super) struct PlanTexts {
    /// each resource by its kind and name in the language of the command line
    titles: HashMap<String, String>,
    /// what the apply does to a resource when it starts, from what the plan found
    working: HashMap<String, Working>,
}

impl PlanTexts {
    pub(super) fn of(plan: &PlanResponse) -> PlanTexts {
        let resources = || plan.resources.iter();
        PlanTexts {
            titles: resources()
                .map(|resource| {
                    (
                        resource.resource.clone(),
                        title(&key(&resource.kind), &resource.name),
                    )
                })
                .collect(),
            working: resources()
                .map(|resource| (resource.resource.clone(), resource.working))
                .collect(),
        }
    }

    fn title(&self, resource: &str) -> String {
        self.titles
            .get(resource)
            .cloned()
            .unwrap_or_else(|| resource.to_string())
    }

    /// the line of an event, none for one that says nothing: a resource, then what is done to it,
    /// with the texts of the window, `Server 'alpha': created`
    pub(super) fn line(&self, event: DeploymentEvent, show_log: bool) -> Option<(Level, String)> {
        Some(match event {
            DeploymentEvent::Started { resource } => {
                let working = self.working.get(&resource).copied();
                let text = t!(working.unwrap_or(Working::Create).text_key());
                (Level::Info, format!("{}: {text}", self.title(&resource)))
            }
            DeploymentEvent::Applied { resource, text }
            | DeploymentEvent::Destroyed { resource, text } => (
                Level::Info,
                format!("{}: {}", self.title(&resource), t!(text)),
            ),
            DeploymentEvent::Provisioning { message } => (Level::Info, message),
            // the log keeps the text of a line of ansible without its spaces and empty lines
            DeploymentEvent::Output { line } if show_log && !line.trim().is_empty() => {
                (Level::Info, format!("[ansible] {}", line.trim()))
            }
            DeploymentEvent::Output { .. } => return None,
            // one line for each task of the playbook when it ends
            DeploymentEvent::TaskDone {
                task,
                outcome,
                message,
                ..
            } => {
                let level = match outcome {
                    TaskOutcome::Failed | TaskOutcome::Unreachable => Level::Error,
                    TaskOutcome::Ignored => Level::Warn,
                    _ => Level::Info,
                };
                let text = t!(
                    format!("cli.task.{}", key(&outcome)),
                    task = task,
                    message = message.unwrap_or_default()
                );
                (level, text.to_string())
            }
            // the error of the run tells what failed, the command ends with it
            DeploymentEvent::TaskStarted { .. } | DeploymentEvent::ProvisionFailed { .. } => {
                return None;
            }
        })
    }
}
