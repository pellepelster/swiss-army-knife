//! restic of this computer and the repositories of the instance it reaches (BACKUP-1, BACKUP-2): a
//! repository is the REST backend of the instance below the origin of the api of the session, with
//! the token of the repository as its login. The token and the password the user gives go to restic
//! in its environment, which only the user reads, never as arguments, which every user of the
//! computer sees; the paths go to its standard input, the excludes in a file only the user reads

mod access;
mod commands;
mod input;
mod output;
mod plan;
mod program;
mod stderr;

pub(crate) use access::{Access, access, base};
pub use commands::Skipped;
pub(crate) use commands::{Hidden, Restic, UNLOCK_WAIT, check, only_name};
pub(crate) use input::{exclude_file, give_paths};
#[cfg(test)]
pub(crate) use output::uncancelled_taking;
pub(crate) use output::{Take, read_all, uncancelled};
pub use plan::Keep;
pub(crate) use plan::{PLAN_TAG, Plan, SAK_TAG};
pub use program::{ADDRESS_VARIABLE, SESSION_VARIABLE, in_own_group, without_session};
pub(crate) use program::{MINIMUM, creation_flags, is_supported, program, supported_program};
#[cfg(test)]
pub(crate) use stderr::{LEFT_LOCK_AGE, go_duration};
pub(crate) use stderr::{error_of, unread, warning_of};
