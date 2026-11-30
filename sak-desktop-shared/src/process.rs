//! how the apps start other programs on windows, where a program without a console, as the window is,
//! gives each console program it starts a console window of its own

use std::process::Command;

/// no console window for the program. It has no console then, so not for one that uses the terminal
/// sakadmin or sakbackup runs in
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Ctrl-C in the terminal does not go to the program
pub const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// sets the creation flags of windows, all in one: each call replaces those of the one before. It does
/// nothing elsewhere
pub fn set_creation_flags(command: &mut Command, flags: u32) {
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(command, flags);
    #[cfg(not(windows))]
    let _ = (command, flags);
}
