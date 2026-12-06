//! which computer this is (BACKUP-5, BK-12): its machine ID, a hash of the ID of the system that
//! only sakbackup uses, so two computers of the same host name are told apart; and the host restic
//! gets, the host name with the start of the machine ID, so a backup takes no snapshot of another
//! computer of the name as its parent

use sha2::{Digest, Sha256};
use std::sync::OnceLock;

/// the machine ID of this computer: 32 hex digits, the start of the sha-256 of the ID of the
/// system with the name of the app before it. The ID itself never leaves the computer: other
/// programs use it too (systemd: "should not be exposed in untrusted environments")
pub fn machine() -> Result<String, String> {
    static MACHINE: OnceLock<Result<String, String>> = OnceLock::new();
    MACHINE
        .get_or_init(|| system_id().map(|id| hashed(&id)))
        .clone()
}

/// the host restic gets for the snapshots of this computer, e.g. `annas-laptop-3f2a9c41`
pub fn restic_host(host: &str, machine: &str) -> String {
    format!("{host}-{}", &machine[..machine.len().min(8)])
}

fn hashed(id: &str) -> String {
    let digest = Sha256::digest(format!("sak-backup:{}", id.trim()));
    digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// the ID the system has for this computer; SAK_BACKUP_TEST_MACHINE takes its place in a debug
/// build, for the tests of two computers on one
fn system_id() -> Result<String, String> {
    #[cfg(debug_assertions)]
    if let Ok(id) = std::env::var("SAK_BACKUP_TEST_MACHINE") {
        return Ok(id);
    }
    let id = read_system_id()?;
    match id.trim() {
        "" => Err("the system has no ID for this computer".to_string()),
        id => Ok(id.to_string()),
    }
}

/// /etc/machine-id, made by systemd or dbus when the system is installed
#[cfg(target_os = "linux")]
fn read_system_id() -> Result<String, String> {
    std::fs::read_to_string("/etc/machine-id")
        .or_else(|_| std::fs::read_to_string("/var/lib/dbus/machine-id"))
        .map_err(|error| format!("/etc/machine-id: {error}"))
}

/// the IOPlatformUUID of the hardware
#[cfg(target_os = "macos")]
fn read_system_id() -> Result<String, String> {
    let output = std::process::Command::new("/usr/sbin/ioreg")
        .args(["-rd1", "-c", "IOPlatformExpertDevice"])
        .output()
        .map_err(|error| format!("ioreg: {error}"))?;
    platform_uuid(&String::from_utf8_lossy(&output.stdout))
        .ok_or_else(|| "ioreg tells no IOPlatformUUID".to_string())
}

/// `"IOPlatformUUID" = "…"` of what ioreg says
#[cfg(any(target_os = "macos", test))]
fn platform_uuid(said: &str) -> Option<String> {
    said.lines()
        .find(|line| line.contains("\"IOPlatformUUID\""))
        .and_then(|line| line.split('"').nth(3))
        .map(String::from)
}

/// the MachineGuid of windows, made when it is installed
#[cfg(windows)]
fn read_system_id() -> Result<String, String> {
    let mut command = std::process::Command::new("reg");
    command.args([
        "query",
        r"HKLM\SOFTWARE\Microsoft\Cryptography",
        "/v",
        "MachineGuid",
    ]);
    sak_desktop_shared::process::set_creation_flags(
        &mut command,
        sak_desktop_shared::process::CREATE_NO_WINDOW,
    );
    let output = command.output().map_err(|error| format!("reg: {error}"))?;
    machine_guid(&String::from_utf8_lossy(&output.stdout))
        .ok_or_else(|| "the registry tells no MachineGuid".to_string())
}

/// the value of `MachineGuid    REG_SZ    …` of what reg says
#[cfg(any(windows, test))]
fn machine_guid(said: &str) -> Option<String> {
    said.lines()
        .find(|line| line.trim_start().starts_with("MachineGuid"))
        .and_then(|line| line.split_whitespace().nth(2))
        .map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_machine_id_is_a_hash_of_the_id_of_the_system_for_sakbackup_only() {
        let id = hashed("b08dfa6083e7567a1921a715000001fb\n");
        assert_eq!(id.len(), 32);
        assert!(
            id.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        // the same id, without its line end; never the id itself
        assert_eq!(id, hashed("b08dfa6083e7567a1921a715000001fb"));
        assert_ne!(id, "b08dfa6083e7567a1921a715000001fb");
        assert_ne!(id, hashed("b08dfa6083e7567a1921a715000001fc"));
        assert_eq!(machine(), machine());
    }

    #[test]
    fn restic_gets_the_host_name_with_the_start_of_the_machine_id() {
        assert_eq!(
            restic_host("annas-laptop", "3f2a9c41aa000000aa000000aa000000"),
            "annas-laptop-3f2a9c41"
        );
    }

    #[test]
    fn the_ids_of_macos_and_windows_are_read_from_what_their_tools_say() {
        let ioreg = "+-o Mac  <class IOPlatformExpertDevice>\n    {\n      \"IOPlatformSerialNumber\" = \"C02X\"\n      \"IOPlatformUUID\" = \"564D2F3A-1B2C-4D5E-8F90-A1B2C3D4E5F6\"\n    }\n";
        assert_eq!(
            platform_uuid(ioreg).as_deref(),
            Some("564D2F3A-1B2C-4D5E-8F90-A1B2C3D4E5F6")
        );
        assert_eq!(platform_uuid("nothing"), None);
        let reg = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Cryptography\r\n    MachineGuid    REG_SZ    7e1c2d3a-4b5c-6d7e-8f90-a1b2c3d4e5f6\r\n\r\n";
        assert_eq!(
            machine_guid(reg).as_deref(),
            Some("7e1c2d3a-4b5c-6d7e-8f90-a1b2c3d4e5f6")
        );
        assert_eq!(machine_guid("ERROR: not found"), None);
    }
}
