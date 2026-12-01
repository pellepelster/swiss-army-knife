//! The command line of sakadmin. A command as the first argument (`args::Command`, `sakadmin --help`)
//! runs without a window, on the same core and texts as the window. This module only parses the
//! arguments and prints. The Hetzner token comes from HCLOUD_TOKEN or is typed
//! (`--hcloud-token`). The name and the location of a deployment come from the argument or from
//! SAK_NAME and SAK_LOCATION. The password comes from SAK_PASSWORD or is typed (`--password`),
//! never from an argument. Every line it prints is `<date> <level> <message>`, the level in color
//! on a terminal. The exit code tells the failures apart (`core::error`)

mod args;
mod deploy;
mod log;
mod mail;
mod secrets;
mod server;
#[cfg(test)]
mod tests;

use crate::core::APP;
use crate::core::checks::{self, CheckEvent, ProviderTokensCheck};
use crate::core::container::ContainerRuntime;
use crate::core::deployments::model::DnsMode;
use crate::core::deployments::{
    ADMIN_EMAIL_VARIABLE, AcmeCa, DEFAULT_LOCATION, DEFAULT_SMTP_PORT, DEFAULT_SMTP_STARTTLS,
    DeploymentEvent, DeploymentManager, DeploymentRequest, Intent, LOCATION_VARIABLE,
    NAME_VARIABLE, PASSWORD_VARIABLE, PlanAction, ResourceStatus, SMTP_FROM_VARIABLE,
    SMTP_HOST_VARIABLE, SMTP_PASSWORD_VARIABLE, SMTP_PORT_VARIABLE, SMTP_STARTTLS_VARIABLE,
    SMTP_USERNAME_VARIABLE, Smtp, TaskOutcome, USER_MODE_VARIABLE, UserMode, Working, key,
    parse_flag, parse_location,
};
use crate::core::error::{EXIT_OK, EXIT_UPDATE_AVAILABLE, ErrorKind, SakadminError};
use crate::core::providers::ProviderType;
use anstyle::{AnsiColor, Style};
use args::*;
pub use args::{Cli, Command};
use clap::{Args, Parser, Subcommand};
use deploy::*;
use log::*;
use mail::*;
use rust_i18n::t;
use sak_cloud::hetzner::api::Location;
use sak_desktop_shared::update;
use secrets::*;
use server::*;
use std::collections::HashMap;
use std::fmt::Display;
use std::io::IsTerminal;
use zeroize::Zeroizing;

// whether the arguments ask for the command line, as for every desktop app
pub use sak_desktop_shared::cli::is_command_line;

/// how the user does on the command line what `hint` names: an argument, a variable or a command
pub(crate) fn hint_text(hint: &crate::core::i18n::Hint) -> String {
    t!(format!("cli.hint.{}", hint.key()), name = hint.name()).to_string()
}

/// runs the command and gives the exit code of the process
pub fn run(command: Command) -> i32 {
    // ctrl+c stops a provisioning and removes the files of its run
    crate::core::runs::stop_runs_on_signal();
    // an update needs neither a token nor the checks
    // `ssh` passes on the exit code of the command on the server, so a failure of sakadmin itself is
    // 255, as ssh has it, and never one of the codes of the table
    let remote = matches!(command, Command::Project(ProjectCommand::Ssh { .. }));
    let result = match command {
        Command::Update { check } => tauri::async_runtime::block_on(update(check)),
        // a test e-mail needs neither the checks nor, without a deployment, a token
        Command::Mail(MailCommand::Test(args)) => tauri::async_runtime::block_on(mail_test(args)),
        Command::Project(command) => tauri::async_runtime::block_on(execute(command)),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            log(Level::Error, error.text(hint_text));
            match remote {
                true => crate::core::ssh::SSH_FAILED,
                false => error.exit_code(),
            }
        }
    }
}

/// compares sakadmin with the newest release on github.com and, unless `check`, installs a newer one
/// (sak_desktop_shared::update). With `check` a newer release ends with `EXIT_UPDATE_AVAILABLE`
async fn update(check: bool) -> Result<i32, SakadminError> {
    let available = update::run(&APP, check, &|line| log(Level::Info, line)).await?;
    Ok(if available {
        EXIT_UPDATE_AVAILABLE
    } else {
        EXIT_OK
    })
}

/// the startup checks of the window with the token of the command, each one logged unless `quiet`
async fn check(provider: &HetznerToken, quiet: bool) -> Result<ContainerRuntime, String> {
    let tokens = ProviderTokensCheck::new(vec![(
        ProviderType::Hetzner,
        provider.0.clone(),
        "HCLOUD_TOKEN",
    )]);
    // the window shows the progress of a pull ten times a second; the log shows each tenth
    let mut logged = 0;
    let found = checks::run_all(tokens, move |event| {
        match event {
            _ if quiet => {}
            CheckEvent::Started { id, .. } => {
                log(Level::Info, t!(format!("common.checks.{id}.running")))
            }
            CheckEvent::Progress { fraction, text, .. } => {
                let tenth = (fraction * 10.0).floor() as u32;
                if tenth > logged && fraction < 1.0 {
                    logged = tenth;
                    log(Level::Info, text);
                }
            }
            CheckEvent::Passed { id, text, .. } => {
                logged = 0;
                log(
                    Level::Info,
                    t!(format!("common.checks.{id}.done"), text = text),
                )
            }
            // the failure ends the command; `run` logs the error one time
            CheckEvent::Failed { .. } | CheckEvent::Listed { .. } | CheckEvent::Finished { .. } => {
            }
        }
        Ok(())
    })
    .await?;
    for error in found.not_cleaned.iter().filter(|_| !quiet) {
        log(
            Level::Warn,
            t!("common.checks.container_runtime.not_cleaned", error = error),
        );
    }
    let runtime = ContainerRuntime::default();
    if let Some(found) = found.runtime {
        runtime.set(found);
    }
    Ok(runtime)
}

/// the command; its exit code is `EXIT_OK`, or for `ssh` the one of the command on the server
async fn execute(command: ProjectCommand) -> Result<i32, SakadminError> {
    let manager = DeploymentManager;
    let needs = command.needs();
    // asked before the checks, because they take some time
    let password = match needs.password {
        Some((ask, typed)) => password(ask, typed, password_variable())?,
        None => Default::default(),
    };
    let smtp_password = match needs.smtp_password {
        Some(ask) => smtp_password(ask, smtp_password_variable())?,
        None => String::new(),
    };
    let provider = needs.provider;
    let token = hcloud_token(
        provider.hcloud_token,
        std::env::var("HCLOUD_TOKEN").ok().map(Zeroizing::new),
    )?;
    let runtime = check(&token, command.prints_json()).await?;
    let done = match command {
        ProjectCommand::Ssh { name, command, .. } => {
            return ssh(&manager, &token, &runtime, &name, &password.0, &command).await;
        }
        ProjectCommand::List(_) => list(&manager, &token).await,
        ProjectCommand::Maintenance(command) => {
            maintenance(&manager, &token, &runtime, &command, &password.0).await
        }
        ProjectCommand::Config(ConfigCommand::Show { name, .. }) => {
            show_config(&manager, &token, &name, &password.0).await
        }
        ProjectCommand::SshConfig { name, output, .. } => {
            ssh_config(&manager, &token, &name, &password.0, &output).await
        }
        ProjectCommand::Backup { name, .. } => {
            backup(&manager, &token, &runtime, &name, &password.0).await
        }
        ProjectCommand::Restore {
            name, file, yes, ..
        } => restore(&manager, &token, &runtime, &name, &password.0, &file, yes).await,
        ProjectCommand::Create { deployment, .. } => {
            plan_and_apply(
                &manager,
                &token,
                &deployment.deployment(Intent::Create, password, &smtp_password),
                &runtime,
                &deployment,
            )
            .await
        }
        ProjectCommand::Deploy { deployment, .. } => {
            // what is not given comes from the deployment, as the window does
            let new = manager
                .completed(
                    token.tokens(),
                    deployment.deployment(Intent::Deploy, password, &smtp_password),
                    &smtp_password,
                )
                .await?;
            plan_and_apply(&manager, &token, &new, &runtime, &deployment).await
        }
        ProjectCommand::Destroy {
            deployment,
            delete_data,
            ..
        } => {
            plan_and_apply(
                &manager,
                &token,
                &DeploymentRequest {
                    delete_data,
                    ..deployment.deployment(Intent::Destroy, password, "")
                },
                &runtime,
                &deployment,
            )
            .await
        }
    };
    done.map(|()| EXIT_OK)
}
