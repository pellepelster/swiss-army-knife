//! the exit codes both desktop apps have, the same in both. `update --check` has one more
//! (`update::EXIT_UPDATE_AVAILABLE`), each app has its own besides. Not in `cli`: the core of
//! sakadmin has the codes of its errors and knows no command line (DESKTOP-6)

/// the command did what it should
pub const EXIT_OK: i32 = 0;
/// anything else failed
pub const EXIT_FAILED: i32 = 1;
/// the arguments are wrong, as clap ends too, or an input is missing without a terminal to type it
pub const EXIT_USAGE: i32 = 2;
/// Ctrl-C or a signal stopped the command
pub const EXIT_STOPPED: i32 = 130;
