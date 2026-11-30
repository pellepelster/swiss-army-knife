//! how a desktop app was installed, and the files its update (`update`) writes

use crate::encoding::random_hex;
use crate::update::App;
use rust_i18n::t;
use std::io::Write;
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
        let var = |name| std::env::var_os(name).map(PathBuf::from);
        // the system tells the binary without symbolic links, the mount can be below one
        let real = |path: PathBuf| std::fs::canonicalize(&path).unwrap_or(path);
        Install::of(
            var("APPIMAGE"),
            var("APPDIR").map(real),
            std::env::current_exe().ok().map(real),
        )
    }

    /// by `$APPIMAGE` and `$APPDIR`, the file and the mount the runtime of an AppImage sets, and by
    /// where the binary is; linux only. Both variables are inherited, e.g. from a terminal or an
    /// editor that is an AppImage: they are of this app only when its binary is in the mount, else
    /// the update would replace another program (DA-42)
    fn of(appimage: Option<PathBuf>, appdir: Option<PathBuf>, exe: Option<PathBuf>) -> Install {
        if !cfg!(target_os = "linux") {
            return Install::Binary;
        }
        // every binary is below `/`, which is no mount of an AppImage
        let mount = appdir.filter(|dir| dir.is_absolute() && dir.parent().is_some());
        let in_mount = mount
            .zip(exe.as_ref())
            .is_some_and(|(mount, exe)| exe.starts_with(mount));
        if let Some(path) = appimage.filter(|path| in_mount && path.is_absolute()) {
            return Install::AppImage(path);
        }
        if exe.is_some_and(|exe| exe.starts_with("/usr/bin")) {
            return Install::Package;
        }
        Install::Binary
    }
}

/// removes the `$APPIMAGE` and `$APPDIR` of another program from the environment of this one: the
/// restart of tauri starts whatever `$APPIMAGE` is, and the programs this one starts inherit them
/// (DA-42). They stay when this app is an AppImage
///
/// # Safety
///
/// The first thing of `main`: no other thread may run, it could read the environment meanwhile
pub unsafe fn forget_inherited_appimage() {
    if cfg!(target_os = "linux") && !matches!(Install::this(), Install::AppImage(_)) {
        for name in ["APPIMAGE", "APPDIR"] {
            // SAFETY: no other thread runs, as the caller makes sure
            unsafe { std::env::remove_var(name) };
        }
    }
}

/// writes the binary to a temporary executable file that `replace` puts in place of the running one
pub(crate) fn write_and_replace(
    app: &App,
    binary: &[u8],
    replace: &(dyn Fn(&Path) -> std::io::Result<()> + Sync),
) -> Result<(), String> {
    let path = std::env::temp_dir().join(format!("{}-update-{}", app.name, random_hex::<16>()?));
    let result = write_new(&path, binary).and_then(|()| {
        let replaced = replace(&path);
        let _ = std::fs::remove_file(&path);
        replaced
    });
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
/// beside `target`, executable, and renamed over it, so a failed write leaves the old one. Its name
/// is another one each time: two updates at the same time, e.g. of the window and the command line,
/// each write their own file, and the last one stays as a whole
pub(crate) fn write_beside(app: &App, target: &Path, binary: &[u8]) -> Result<(), String> {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".update-{}", random_hex::<16>()?));
    let staged = target.with_file_name(name);
    let result = write_new(&staged, binary).and_then(|()| {
        let renamed = std::fs::rename(&staged, target);
        if renamed.is_err() {
            let _ = std::fs::remove_file(&staged);
        }
        renamed
    });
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

/// writes a new executable file. Never what is there already or what a symlink there leads to, which
/// also stays when this fails; a part of its own file goes
fn write_new(path: &Path, binary: &[u8]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o755);
    let mut file = options.open(path)?;
    let written = file
        .write_all(binary)
        .and_then(|()| executable(&file))
        .and_then(|()| file.sync_all());
    // closed before it is renamed, replaced or removed, as windows needs it
    drop(file);
    if written.is_err() {
        let _ = std::fs::remove_file(path);
    }
    written
}

/// rwxr-xr-x on unix, also when the umask of the user took some of it at the creation; windows knows
/// a program by its name
fn executable(file: &std::fs::File) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    let _ = file;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: App = App::new("sakadmin", "sak-admin-cli");

    /// an empty directory of the test
    fn directory(test: &str) -> PathBuf {
        let id = random_hex::<8>().unwrap();
        let dir = std::env::temp_dir().join(format!("sak-install-{test}-{id}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut files: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|file| file.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        files
    }

    #[test]
    fn a_staged_file_is_never_written_over_what_is_there_and_leaves_nothing() {
        let dir = directory("there");
        let (target, there) = (dir.join("app.AppImage"), dir.join("there"));
        std::fs::write(&target, "old").unwrap();
        std::fs::write(&there, "of another").unwrap();
        // also not through a symlink of the name it had before
        #[cfg(unix)]
        std::os::unix::fs::symlink(&there, target.with_extension("update")).unwrap();
        let before = files(&dir);
        write_beside(&APP, &target, b"new").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        let error = write_new(&there, b"new").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        #[cfg(unix)]
        assert!(write_new(&target.with_extension("update"), b"new").is_err());
        assert_eq!(std::fs::read(&there).unwrap(), b"of another");
        assert_eq!(files(&dir), before);

        // a target that can not be replaced
        let folder = dir.join("folder");
        std::fs::create_dir_all(folder.join("full")).unwrap();
        let before = files(&dir);
        assert!(write_beside(&APP, &folder, b"new").is_err());
        assert_eq!(files(&dir), before);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // windows refuses to replace a file that another thread replaces at the same moment
    #[cfg(unix)]
    #[test]
    fn updates_at_the_same_time_each_write_their_own_staged_file() {
        let dir = directory("parallel");
        let target = dir.join("app");
        let binaries: Vec<Vec<u8>> = (0..8u8).map(|n| vec![n; 512 * 1024]).collect();
        for _ in 0..5 {
            let start = std::sync::Barrier::new(binaries.len());
            std::thread::scope(|scope| {
                for binary in &binaries {
                    let (start, target) = (&start, &target);
                    scope.spawn(move || {
                        start.wait();
                        write_beside(&APP, target, binary).unwrap();
                    });
                }
            });
            // one of them as a whole
            assert!(binaries.contains(&std::fs::read(&target).unwrap()));
            assert_eq!(files(&dir), ["app"]);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_install_is_an_appimage_a_package_or_the_binary_of_the_zip() {
        let path = |path: &str| Some(PathBuf::from(path));
        let appimage = || Install::AppImage("/home/a/sakbackup.AppImage".into());
        let file = "/home/a/sakbackup.AppImage";
        let mount = "/tmp/.mount_x";
        for (appimage_var, appdir, exe, install) in [
            (
                path(file),
                path(mount),
                "/tmp/.mount_x/usr/bin/sakbackup",
                appimage(),
            ),
            (None, None, "/usr/bin/sakbackup", Install::Package),
            (None, None, "/usr/local/bin/sakbackup", Install::Binary),
            // the variables of another program: the zip and the package stay what they are
            (
                path(file),
                path(mount),
                "/home/a/.local/bin/sakbackup",
                Install::Binary,
            ),
            (
                path(file),
                path(mount),
                "/usr/bin/sakbackup",
                Install::Package,
            ),
            // another mount whose name starts the same
            (
                path(file),
                path(mount),
                "/tmp/.mount_xy/usr/bin/sakbackup",
                Install::Binary,
            ),
            // not what the runtime sets: one of the two, a relative one, or the root
            (
                path(file),
                None,
                "/tmp/.mount_x/usr/bin/sakbackup",
                Install::Binary,
            ),
            (
                None,
                path(mount),
                "/tmp/.mount_x/usr/bin/sakbackup",
                Install::Binary,
            ),
            (
                path("x.AppImage"),
                path(mount),
                "/tmp/.mount_x/usr/bin/sakbackup",
                Install::Binary,
            ),
            (
                path(file),
                path("tmp"),
                "/tmp/.mount_x/usr/bin/sakbackup",
                Install::Binary,
            ),
            (
                path(file),
                path(""),
                "/home/a/.local/bin/sakbackup",
                Install::Binary,
            ),
            (
                path(file),
                path("/"),
                "/home/a/.local/bin/sakbackup",
                Install::Binary,
            ),
        ] {
            let said = format!("{appimage_var:?} {appdir:?} {exe}");
            assert_eq!(
                Install::of(appimage_var, appdir, path(exe)),
                install,
                "{said}"
            );
        }
        assert_eq!(Install::of(path(file), path(mount), None), Install::Binary);
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn the_install_off_linux_is_the_binary_of_the_zip() {
        let path = |path: &str| Some(PathBuf::from(path));
        let of = Install::of(
            path("/a.AppImage"),
            path("/usr"),
            path("/usr/bin/sakbackup"),
        );
        assert_eq!(of, Install::Binary);
    }

    /// the program `the_variables_of_another_appimage_are_forgotten_its_own_stay` starts: it says
    /// what it is and what it passes on
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "started by the test of the inherited variables"]
    fn started_with_the_variables_of_an_appimage() {
        // SAFETY: the test starts it with one thread for its tests, this one; the thread that waits
        // for it does not read the environment
        unsafe { forget_inherited_appimage() };
        let var = |name| std::env::var_os(name).is_some();
        println!(
            "{:?} {} {}",
            Install::this(),
            var("APPIMAGE"),
            var("APPDIR")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_variables_of_another_appimage_are_forgotten_its_own_stay() {
        let exe = std::env::current_exe().unwrap();
        let own = exe.parent().unwrap().to_path_buf();
        // the mount below a symbolic link, as with a temporary directory that is one
        let link = std::env::temp_dir().join(format!(
            "sak-appdir-{}-{}",
            std::process::id(),
            random_hex::<8>().unwrap()
        ));
        std::os::unix::fs::symlink(&own, &link).unwrap();
        let file = "/home/a/other.AppImage";
        let of_this = format!("{:?} true true", Install::AppImage(file.into()));
        let started = |appdir: &Path| {
            let output = std::process::Command::new(&exe)
                .args(["--ignored", "--exact", "--nocapture", "--test-threads=1"])
                .arg("install::tests::started_with_the_variables_of_an_appimage")
                .env("APPIMAGE", file)
                .env("APPDIR", appdir)
                .output()
                .unwrap();
            assert!(output.status.success());
            String::from_utf8(output.stdout).unwrap()
        };
        let (inherited, its_own, linked) = (
            started(Path::new("/tmp/.mount_other")),
            started(&own),
            started(&link),
        );
        std::fs::remove_file(&link).unwrap();
        assert!(inherited.contains("Binary false false"), "{inherited}");
        assert!(its_own.contains(&of_this), "{its_own}");
        assert!(linked.contains(&of_this), "{linked}");
    }
}
