//! how a desktop app was installed, and the files its update (`update`) writes

use crate::encoding::random_hex;
use crate::update::App;
use rust_i18n::t;
use std::path::{Path, PathBuf};

/// how the app was installed, which decides what its update replaces: the binary of the zip, an
/// AppImage of linux (the file `$APPIMAGE`, the binary runs from its read-only mount), or a deb or
/// an rpm (the binary in `/usr/bin`, the package manager's: the update only says that there is one)
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Install {
    Binary,
    AppImage(PathBuf),
    Package,
}

impl Install {
    /// the install of the running app
    pub fn this() -> Install {
        Install::of(
            std::env::var_os("APPIMAGE").map(PathBuf::from),
            std::env::current_exe().ok(),
        )
    }

    /// by `$APPIMAGE`, which the runtime of an AppImage sets, and by where the binary is; linux only
    fn of(appimage: Option<PathBuf>, exe: Option<PathBuf>) -> Install {
        if !cfg!(target_os = "linux") {
            return Install::Binary;
        }
        if let Some(path) = appimage.filter(|path| path.is_absolute()) {
            return Install::AppImage(path);
        }
        if exe.is_some_and(|exe| exe.starts_with("/usr/bin")) {
            return Install::Package;
        }
        Install::Binary
    }
}

/// writes the binary to a temporary executable file that `replace` puts in place of the running one
pub(crate) fn write_and_replace(
    app: &App,
    binary: &[u8],
    replace: &(dyn Fn(&Path) -> std::io::Result<()> + Sync),
) -> Result<(), String> {
    let path = std::env::temp_dir().join(format!("{}-update-{}", app.name, random_hex::<16>()?));
    let result = (|| {
        std::fs::write(&path, binary)?;
        executable(&path)?;
        replace(&path)
    })();
    let _ = std::fs::remove_file(&path);
    result.map_err(|error| {
        let target = std::env::current_exe().unwrap_or_default();
        t!(
            "common.update.not_replaced",
            app = app.name,
            path = target.display().to_string(),
            error = error.to_string()
        )
        .to_string()
    })
}

/// a file that does not run as this process (another binary of the zip, the AppImage): written
/// beside `target`, executable, and renamed over it, so a failed write leaves the old one
pub(crate) fn write_beside(app: &App, target: &Path, binary: &[u8]) -> Result<(), String> {
    let staged = target.with_extension("update");
    let result = std::fs::write(&staged, binary)
        .and_then(|()| executable(&staged))
        .and_then(|()| std::fs::rename(&staged, target));
    if result.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    result.map_err(|error| {
        t!(
            "common.update.not_replaced",
            app = app.name,
            path = target.display().to_string(),
            error = error.to_string()
        )
        .to_string()
    })
}

/// rwxr-xr-x on unix; windows knows a program by its name
fn executable(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_install_is_an_appimage_a_package_or_the_binary_of_the_zip() {
        let exe = |path: &str| Some(PathBuf::from(path));
        let of = Install::of;
        if cfg!(target_os = "linux") {
            assert_eq!(
                of(
                    Some("/home/a/sakbackup.AppImage".into()),
                    exe("/tmp/.mount_x/usr/bin/sakbackup")
                ),
                Install::AppImage("/home/a/sakbackup.AppImage".into())
            );
            assert_eq!(of(None, exe("/usr/bin/sakbackup")), Install::Package);
            // a relative $APPIMAGE is none the runtime sets
            assert_eq!(
                of(
                    Some("x.AppImage".into()),
                    exe("/home/a/.local/bin/sakbackup")
                ),
                Install::Binary
            );
            assert_eq!(of(None, exe("/usr/local/bin/sakbackup")), Install::Binary);
        } else {
            assert_eq!(of(None, exe("/usr/bin/sakbackup")), Install::Binary);
        }
    }
}
