use super::Found;
use crate::core::{cleanup, container};
use rust_i18n::t;
use sak_desktop_shared::checks::Check;
use sak_desktop_shared::checks::{CheckResult, Progress};

/// docker or podman, proven by the canary; the one found is used by the checks after it
pub struct ContainerRuntimeCheck;

impl Check<Found> for ContainerRuntimeCheck {
    fn id(&self) -> &'static str {
        "container_runtime"
    }

    fn name(&self) -> String {
        t!("common.checks.container_runtime.name").to_string()
    }

    fn run(&self, found: &mut Found, _: &Progress) -> CheckResult {
        let (runtime, version) = container::find(container::RUNTIMES)?;
        found.runtime = Some(runtime);
        found.not_cleaned = cleanup::clean_up();
        Ok(t!(
            "common.checks.container_runtime.passed",
            runtime = runtime,
            version = version
        )
        .to_string())
    }
}
