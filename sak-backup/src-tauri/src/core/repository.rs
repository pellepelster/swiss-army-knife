//! a repository as every command of restic gets to it (a backup, a restore, its snapshots): locked by
//! the run that changes it, then its password, checked by restic

use crate::core::passwords::{Check, Choice, Given, PasswordStore, choose, name_entry, run_with};
use crate::core::restic::{Access, Restic, uncancelled};
use crate::core::run::RunError;
use crate::core::runs::Run;
use sak_desktop_shared::session::SessionManager;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::Arc;

/// a repository of the user and the restic for it. No Debug: its address has the token
#[derive(Clone)]
pub(crate) struct Repository {
    pub id: u64,
    /// the address of its REST backend, without a login: its kept password
    pub account: String,
    program: PathBuf,
    /// what restic takes, with the login
    address: String,
}

impl Repository {
    /// with a restic that is supported
    pub async fn of(access: &Access) -> Result<Repository, RunError> {
        Ok(Repository {
            id: access.id,
            account: access.account(),
            program: crate::core::restic::supported_program().await?,
            address: access.url(),
        })
    }

    pub fn restic<'a>(&'a self, password: &'a str) -> Restic<'a> {
        Restic {
            program: &self.program,
            repository: &self.address,
            password,
        }
    }

    /// whether restic takes a password for it; `output` runs the command of restic
    pub fn check(
        &self,
        output: impl Fn(&mut Command) -> Result<Output, RunError> + Send + Sync + 'static,
    ) -> Check {
        crate::core::restic::check(self.program.clone(), self.address.clone(), output)
    }

    /// locks it for `run`, which changes it, then chooses its password (`choose`); none for a look at
    /// it. `exists` is whether restic initialized it, so the password can be checked. A cancel of the
    /// run stops the check it answers
    pub async fn choose(
        &self,
        sessions: &SessionManager,
        passwords: &PasswordStore,
        given: &Given,
        run: Option<&Arc<Run>>,
        exists: bool,
    ) -> Result<(Check, Choice), RunError> {
        let check = match run {
            Some(run) => {
                run.lock(&self.account)?;
                let run = run.clone();
                self.check(move |command| run.output(command))
            }
            None => self.check(uncancelled),
        };
        let remember = given.remember;
        name_entry(sessions, passwords, self.id, &self.account, remember).await;
        let known = exists.then(|| check.clone());
        let choice = choose(passwords, &self.account, given.typed.clone(), known).await?;
        Ok((check, choice))
    }

    /// `work` with restic and the password of a repository that exists (`choose`), a typed one kept
    /// first when asked (`run_with`)
    pub async fn with_restic<T: Send + 'static>(
        self,
        sessions: &SessionManager,
        passwords: &PasswordStore,
        given: Given,
        run: Option<&Arc<Run>>,
        work: impl FnOnce(&Restic) -> Result<T, RunError> + Send + 'static,
    ) -> Result<T, RunError> {
        let (check, choice) = self.choose(sessions, passwords, &given, run, true).await?;
        let chosen = choice.chosen.ok_or(RunError::NoPassword)?;
        let account = self.account.clone();
        run_with(
            passwords,
            &account,
            chosen,
            given.remember,
            check,
            move |password| work(&self.restic(password)),
        )
        .await
    }
}
