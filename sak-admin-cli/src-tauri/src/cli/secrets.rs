//! the secrets of the command line: the token, the password of a deployment and of the mail
//! server, each from the environment or typed without echo. Never an argument, because every
//! process of the machine can read the arguments

use super::*;
use sak_desktop_shared::cli::prompt_secret;
use zeroize::Zeroizing;

/// the token of the project: HCLOUD_TOKEN unless `ask`, else typed. Without a token and a terminal,
/// a usage error
pub(super) fn hcloud_token(
    ask: bool,
    from_env: Option<Zeroizing<String>>,
) -> Result<HetznerToken, SakadminError> {
    // a token copied with a line break or a space around it is the token
    if !ask && let Some(token) = from_env.filter(|token| !token.trim().is_empty()) {
        return Ok(HetznerToken(Zeroizing::new(token.trim().to_string())));
    }
    let (token, _) = prompt_secret(&t!("cli.hcloud_token_prompt"), None, || {
        SakadminError::new(t!("cli.no_hcloud_token"), ErrorKind::Usage)
    })?;
    Ok(HetznerToken(Zeroizing::new(token.trim().to_string())))
}

/// how often a password is typed: twice for a new one, so a typo does not become the password
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Typed {
    Once,
    Twice,
}

/// the password of the deployment and its repetition: SAK_PASSWORD unless `ask`, else typed.
/// Without SAK_PASSWORD and a terminal, a usage error
pub(super) fn password(
    ask: bool,
    typed: Typed,
    from_env: Option<Zeroizing<String>>,
) -> Result<(Zeroizing<String>, Zeroizing<String>), SakadminError> {
    if !ask && let Some(password) = from_env.filter(|password| !password.is_empty()) {
        return Ok((password.clone(), password));
    }
    let repeat = t!("cli.password_repeat_prompt");
    prompt_secret(
        &t!("cli.password_prompt"),
        (typed == Typed::Twice).then_some(repeat.as_ref()),
        || SakadminError::new(t!("cli.no_password"), ErrorKind::Usage),
    )
}

/// the password at the mail server: SAK_SMTP_PASSWORD unless `ask`, else typed; empty when the
/// variable is not set
pub(super) fn smtp_password(ask: bool, from_env: Option<String>) -> Result<String, SakadminError> {
    if !ask {
        return Ok(from_env.unwrap_or_default());
    }
    if !std::io::stdin().is_terminal() {
        return Err(SakadminError::new(
            t!("cli.no_smtp_password"),
            ErrorKind::Usage,
        ));
    }
    rpassword::prompt_password(t!("cli.smtp_password_prompt").as_ref())
        .map_err(|error| error.to_string().into())
}

pub(super) fn smtp_password_variable() -> Option<String> {
    std::env::var(SMTP_PASSWORD_VARIABLE).ok()
}

pub(super) fn password_variable() -> Option<Zeroizing<String>> {
    std::env::var(PASSWORD_VARIABLE).ok().map(Zeroizing::new)
}

/// the name of the deployment typed on the terminal after `prompt`; anything else changes nothing.
/// Without a terminal the error `no_terminal`, a usage error: a script gives --yes
fn confirm(name: &str, prompt: &str, no_terminal: String) -> Result<(), SakadminError> {
    use std::io::Write;
    if !std::io::stdin().is_terminal() {
        return Err(SakadminError::new(no_terminal, ErrorKind::Usage));
    }
    eprint!("{prompt}");
    std::io::stderr()
        .flush()
        .map_err(|error| error.to_string())?;
    let mut typed = String::new();
    std::io::stdin()
        .read_line(&mut typed)
        .map_err(|error| error.to_string())?;
    if typed.trim() == name {
        Ok(())
    } else {
        Err(t!("cli.not_confirmed").to_string().into())
    }
}

/// the restore of the backup `file` over the data of the deployment `name`, confirmed
pub(super) fn confirm_restore(name: &str, file: &std::path::Path) -> Result<(), SakadminError> {
    confirm(
        name,
        &t!("cli.restore_confirm", name = name, path = file.display()),
        t!("cli.restore_no_terminal", name = name).to_string(),
    )
}

/// a plan of `name` that deletes or replaces resources, confirmed
pub(super) fn confirm_plan(name: &str) -> Result<(), SakadminError> {
    confirm(
        name,
        &t!("cli.plan_confirm", name = name),
        t!("cli.plan_no_terminal", name = name).to_string(),
    )
}
