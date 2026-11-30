//! the update of a desktop app (sakadmin, sakbackup: its `App`) to the newest release on github.
//! Only on request: github sees the address of the machine (architecture/SYSTEM.md, "Privacy"), so
//! the ui names it (`RECEIVER`) before it asks. The zip is checked against the sha-256 of the release
//! and its cosign signature by the release workflow at the tag (`sigstore::signer_at_tag`), offline
//! against the trusted root of sigstore built into the app, so no host but github sees the update. A build that
//! is no release (`latest`) asks nothing. The command line of an app runs `run`, its window the
//! commands `version`, `check_update` and `install_update` of `commands` (ui/update.js)

use crate::encoding::hex;
use crate::errors::with_causes;
use crate::install::{Install, write_and_replace, write_beside};
use crate::sigstore::{self, Identity, SIGNER_ISSUER, Signed};
use reqwest::Client;
use rust_i18n::t;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

pub const RECEIVER: &str = "github.com";

/// a desktop app as its release has it; an app keeps one and hands it to its window (`manage`).
/// Its version is the one of the build (`crate::VERSION`)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct App {
    /// the name of the program, as the texts say it: sakadmin
    pub name: &'static str,
    /// how its zips start: `<zip>-<system>-<architecture>-<version>.zip`, e.g. sak-admin-cli
    pub zip: &'static str,
}

impl App {
    pub const fn new(name: &'static str, zip: &'static str) -> Self {
        App { name, zip }
    }

    /// the binaries in the zip, the update replaces all: on windows the window (`<name>.exe`,
    /// without a console) and the command line (`<name>-cli.exe`, the feature `console`,
    /// desktop:build)
    pub fn binaries(&self) -> Vec<String> {
        if cfg!(windows) {
            vec![
                format!("{}.exe", self.name),
                format!("{}-cli.exe", self.name),
            ]
        } else {
            vec![self.name.to_string()]
        }
    }
}

/// the releases of the repository; `releases/latest` is the newest one that is neither a draft nor
/// a pre-release
const API: &str = "https://api.github.com/repos/pellepelster/swiss-army-knife";

/// `<system>-<architecture>` of `<zip>-<system>-<architecture>-<version>.zip`; `macos-universal`
/// for both macOS architectures. An architecture the release does not build finds no zip
fn platform() -> String {
    match std::env::consts::OS {
        "macos" => "macos-universal".to_string(),
        system => format!("{system}-{}", std::env::consts::ARCH),
    }
}

/// the binary of the zip that runs: by the name of this program, the first when it was renamed
fn running(binaries: &[String]) -> String {
    let name = std::env::current_exe().ok().and_then(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_string())
    });
    binaries
        .iter()
        .find(|binary| name.as_deref() == Some(binary.as_str()))
        .unwrap_or(&binaries[0])
        .clone()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Status {
    /// nothing was asked: `current` is the version of a build that is no release, e.g. latest
    NoRelease {
        current: String,
    },
    /// this version is the newest release, or newer
    UpToDate {
        current: String,
    },
    Newer {
        current: String,
        newest: String,
    },
    /// a newer release of an app installed with a package, which the package manager installs
    NewerPackage {
        current: String,
        newest: String,
    },
}

impl Status {
    pub fn message(&self, app: &App) -> String {
        match self {
            Status::NoRelease { current } => t!(
                "common.update.no_release",
                app = app.name,
                version = current
            )
            .to_string(),
            Status::UpToDate { current } => t!(
                "common.update.up_to_date",
                app = app.name,
                version = current
            )
            .to_string(),
            Status::Newer { current, newest } => t!(
                "common.update.newer",
                app = app.name,
                current = current,
                newest = newest
            )
            .to_string(),
            Status::NewerPackage { current, newest } => t!(
                "common.update.newer_package",
                app = app.name,
                current = current,
                newest = newest
            )
            .to_string(),
        }
    }

    pub fn installed_message(&self, app: &App) -> String {
        match self {
            Status::Newer { current, newest } => t!(
                "common.update.installed",
                app = app.name,
                current = current,
                newest = newest
            )
            .to_string(),
            status => status.message(app),
        }
    }
}

/// the newest release with its file for this platform and install (the zip, or the AppImage), its
/// sha-256 and its cosign signature (`<file>.sigstore.json`)
#[derive(Debug, PartialEq, Eq)]
struct Release {
    version: Version,
    file: Asset,
    checksum: Asset,
    bundle: Asset,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct Asset {
    name: String,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct LatestRelease {
    tag_name: String,
    assets: Vec<Asset>,
}

async fn check(app: &App) -> Result<Status, String> {
    Updater::github(*app).check().await
}

/// replaces this app with the newest release when it is newer; it runs from the next start
async fn install(app: &App) -> Result<Status, String> {
    Updater::github(*app)
        .install(&|binary| self_replace::self_replace(binary))
        .await
}

/// the exit code of `update --check` when `run` found a newer release
pub const EXIT_UPDATE_AVAILABLE: i32 = 7;

/// what the command `update` of an app does: compares the app with the newest release on github.com
/// and, unless `check_only`, installs a newer one; each step is a line for `log`. True when a newer
/// release is there and was not installed (`check_only`)
pub async fn run(app: &App, check_only: bool, log: &dyn Fn(String)) -> Result<bool, String> {
    Updater::github(*app).run(check_only, log).await
}

/// the version in the footer of the window, the name of the app and who a check asks
#[derive(Serialize)]
pub struct VersionResponse {
    pub app: &'static str,
    pub version: &'static str,
    pub receiver: &'static str,
}

/// what a check or an install found: the message to show, the newer version when there is one,
/// and whether an install replaced the app, so a restart starts the new version
#[derive(Serialize)]
pub struct UpdateResponse {
    message: String,
    newest: Option<String>,
    installed: bool,
}

/// what the footer of the window shows before it asks github
pub fn version_of(app: &App) -> VersionResponse {
    VersionResponse {
        app: app.name,
        version: crate::VERSION,
        receiver: RECEIVER,
    }
}

/// `check` as the footer of the window shows it
pub async fn check_response(app: &App) -> Result<UpdateResponse, String> {
    let status = check(app).await?;
    Ok(UpdateResponse {
        message: status.message(app),
        newest: newer(&status),
        installed: false,
    })
}

/// `install` as the footer of the window shows it; the new version runs from the next start of the
/// app
pub async fn install_response(app: &App) -> Result<UpdateResponse, String> {
    let status = install(app).await?;
    let newest = newer(&status);
    Ok(UpdateResponse {
        message: status.installed_message(app),
        installed: newest.is_some(),
        newest,
    })
}

/// the version the window offers to install: none for a package, the button stays a check
fn newer(status: &Status) -> Option<String> {
    match status {
        Status::Newer { newest, .. } => Some(newest.clone()),
        _ => None,
    }
}

/// checks the zip `name` of the release `version` against its cosign signature
type SignatureCheck =
    fn(zip: &[u8], bundle: &[u8], name: &str, version: &Version) -> Result<(), String>;

/// the tests use a mock server over plain http and a signature check that needs no zip signed by
/// the release workflow
struct Updater {
    app: App,
    /// the version of the app, `crate::VERSION` but in the tests
    current: &'static str,
    api: String,
    https_only: bool,
    signature: SignatureCheck,
    /// how the app was installed, `Install::this()` but in the tests
    install: Install,
    /// the client of all requests of this update, built with the first one (`client`)
    client: OnceLock<Client>,
}

impl Updater {
    fn github(app: App) -> Self {
        Updater::new(app, crate::VERSION, API.to_string(), true, verify_signature)
            .installed(Install::this())
    }

    fn new(
        app: App,
        current: &'static str,
        api: String,
        https_only: bool,
        signature: SignatureCheck,
    ) -> Self {
        Updater {
            app,
            current,
            api,
            https_only,
            signature,
            install: Install::Binary,
            client: OnceLock::new(),
        }
    }

    fn installed(self, install: Install) -> Self {
        Updater { install, ..self }
    }

    /// a newer release of a package is the package manager's
    fn status(&self, current: &Version, newest: &Version) -> Status {
        match (status(current, newest), &self.install) {
            (Status::Newer { current, newest }, Install::Package) => {
                Status::NewerPackage { current, newest }
            }
            (status, _) => status,
        }
    }

    /// https only (plain http for the tests), redirects only to github and its storage, where
    /// github sends the download of an asset
    fn client(&self) -> Result<&Client, String> {
        if let Some(client) = self.client.get() {
            return Ok(client);
        }
        let client = sigstore::github_client(
            &format!("{}/{}", self.app.name, self.current),
            Duration::from_secs(300),
            self.https_only,
            is_github,
        )?;
        Ok(self.client.get_or_init(|| client))
    }

    /// none for a build that is no release
    fn current(&self) -> Option<Version> {
        Version::parse(self.current).ok()
    }

    fn no_release(&self) -> Status {
        Status::NoRelease {
            current: self.current.to_string(),
        }
    }

    /// what the command `update` of the app does (`run`)
    async fn run(&self, check_only: bool, log: &dyn Fn(String)) -> Result<bool, String> {
        let app = &self.app;
        if self.current().is_none() {
            log(self.no_release().message(app));
            return Ok(false);
        }
        log(t!(
            "common.update.checking",
            app = app.name,
            receiver = RECEIVER
        )
        .to_string());
        let status = self.check().await?;
        log(status.message(app));
        let newest = match status {
            Status::Newer { newest, .. } => newest,
            // the package manager installs it: available, also without `check_only`
            Status::NewerPackage { .. } => return Ok(true),
            _ => return Ok(false),
        };
        if check_only {
            log(t!("cli.update.hint", app = app.name).to_string());
            return Ok(true);
        }
        log(t!(
            "common.update.installing",
            app = app.name,
            version = newest,
            receiver = RECEIVER
        )
        .to_string());
        log(self
            .install(&|binary| self_replace::self_replace(binary))
            .await?
            .installed_message(app));
        Ok(false)
    }

    async fn check(&self) -> Result<Status, String> {
        let Some(current) = self.current() else {
            return Ok(self.no_release());
        };
        Ok(self.status(&current, &self.latest().await?.version))
    }

    /// checks the file of a newer release (the zip, or the AppImage) against its sha-256 and its
    /// signature before `replace` gets its binary, or before it is written over the AppImage; a
    /// package downloads nothing
    async fn install(
        &self,
        replace: &(dyn Fn(&Path) -> std::io::Result<()> + Sync),
    ) -> Result<Status, String> {
        let Some(current) = self.current() else {
            return Ok(self.no_release());
        };
        let release = self.latest().await?;
        let status = self.status(&current, &release.version);
        if !matches!(status, Status::Newer { .. }) {
            return Ok(status);
        }
        let file = self.download(&release.file.browser_download_url).await?;
        let checksum = self
            .download(&release.checksum.browser_download_url)
            .await?;
        verify(&file, &checksum, &release.file.name)?;
        let bundle = self.download(&release.bundle.browser_download_url).await?;
        (self.signature)(&file, &bundle, &release.file.name, &release.version)?;
        if let Install::AppImage(path) = &self.install {
            write_beside(&self.app, path, &file)?;
            return Ok(status);
        }
        let zip = file;
        let names = self.app.binaries();
        let binaries = names
            .iter()
            .map(|binary| Ok((binary, unzip(&zip, &release.file.name, binary)?)))
            .collect::<Result<Vec<_>, String>>()?;
        // the others next to this one first, the running one last
        let running = running(&names);
        for (name, binary) in binaries.iter().filter(|(name, _)| **name != running) {
            let target = std::env::current_exe()
                .map(|path| path.with_file_name(name))
                .unwrap_or_else(|_| PathBuf::from(name));
            write_beside(&self.app, &target, binary)?;
        }
        if let Some((_, binary)) = binaries.iter().find(|(name, _)| **name == running) {
            write_and_replace(&self.app, binary, replace)?;
        }
        Ok(status)
    }

    async fn latest(&self) -> Result<Release, String> {
        let url = format!("{}/releases/latest", self.api);
        let response = self.get(&url).await?;
        let latest: LatestRelease = response.json().await.map_err(|error| {
            t!(
                "common.update.unreadable",
                receiver = RECEIVER,
                error = with_causes(&error)
            )
            .to_string()
        })?;
        let version = Version::parse(latest.tag_name.trim_start_matches('v')).map_err(|error| {
            t!(
                "common.update.unreadable",
                receiver = RECEIVER,
                error = format!("{}: {error}", latest.tag_name)
            )
            .to_string()
        })?;
        let extension = match self.install {
            Install::AppImage(_) => "AppImage",
            _ => "zip",
        };
        let file_name = format!("{}-{}-{version}.{extension}", self.app.zip, platform());
        let asset = |name: &str| {
            latest
                .assets
                .iter()
                .find(|asset| asset.name == name)
                .cloned()
                .ok_or_else(|| {
                    t!(
                        "common.update.no_asset",
                        version = version.to_string(),
                        name = name
                    )
                    .to_string()
                })
        };
        Ok(Release {
            file: asset(&file_name)?,
            checksum: asset(&format!("{file_name}.sha256"))?,
            bundle: asset(&format!("{file_name}.sigstore.json"))?,
            version,
        })
    }

    async fn download(&self, url: &str) -> Result<Vec<u8>, String> {
        let response = self.get(url).await?;
        let bytes = response.bytes().await.map_err(|error| {
            t!(
                "common.update.unreachable",
                url = url,
                error = with_causes(&error)
            )
            .to_string()
        })?;
        Ok(bytes.to_vec())
    }

    async fn get(&self, url: &str) -> Result<reqwest::Response, String> {
        if self.https_only {
            to_github(url, &self.app)?;
        }
        let response = self
            .client()?
            .get(url)
            .header(reqwest::header::ACCEPT, "application/vnd.github+json")
            .send()
            .await
            .map_err(|error| {
                t!(
                    "common.update.unreachable",
                    url = url,
                    error = with_causes(&error)
                )
                .to_string()
            })?;
        match response.status() {
            status if status.is_success() => Ok(response),
            // also a redirect not followed, to a host that is not github's
            status => Err(t!(
                "common.update.failed",
                url = url,
                status = status.to_string()
            )
            .to_string()),
        }
    }
}

/// an older release is no update
fn status(current: &Version, newest: &Version) -> Status {
    if newest > current {
        Status::Newer {
            current: current.to_string(),
            newest: newest.to_string(),
        }
    } else {
        Status::UpToDate {
            current: current.to_string(),
        }
    }
}

/// the first url as the client checks the redirects (`sigstore::github_client`)
fn to_github(url: &str, app: &App) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err(t!("common.update.not_https", app = app.name, url = url).to_string());
    }
    let host = reqwest::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string));
    if !host.as_deref().is_some_and(is_github) {
        return Err(t!("common.update.not_github", app = app.name, url = url).to_string());
    }
    Ok(())
}

fn is_github(host: &str) -> bool {
    host == "github.com" || host == "api.github.com" || host.ends_with(".githubusercontent.com")
}

/// the zip against the first word of its `.sha256`, as `sha256sum` writes it
fn verify(zip: &[u8], checksum: &[u8], name: &str) -> Result<(), String> {
    let expected = String::from_utf8_lossy(checksum)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let actual = hex(&Sha256::digest(zip));
    if expected == actual {
        Ok(())
    } else {
        Err(t!("common.update.checksum_mismatch", name = name).to_string())
    }
}

/// signed by the release workflow at the tag of `version` (`sigstore::signer_at_tag`)
fn verify_signature(
    zip: &[u8],
    bundle: &[u8],
    name: &str,
    version: &Version,
) -> Result<(), String> {
    let identity = Identity::Uri(sigstore::signer_at_tag(version));
    verify_signed_by(zip, bundle, name, version, identity, SIGNER_ISSUER)
}

/// the zip `name` of the release `version` is signed by `identity` of `issuer` (`sigstore::verify`),
/// or the text that says it is not
fn verify_signed_by(
    zip: &[u8],
    bundle: &[u8],
    name: &str,
    version: &Version,
    identity: Identity,
    issuer: &str,
) -> Result<(), String> {
    sigstore::verify(Signed::Content(zip), bundle, identity, issuer).map_err(|error| {
        t!(
            "common.update.signature_invalid",
            name = name,
            version = version.to_string(),
            error = error
        )
        .to_string()
    })
}

fn unzip(zip: &[u8], name: &str, binary: &str) -> Result<Vec<u8>, String> {
    let no_binary = |_| t!("common.update.no_binary", name = name, binary = binary).to_string();
    let mut archive = zip::ZipArchive::new(Cursor::new(zip)).map_err(no_binary)?;
    let mut file = archive.by_name(binary).map_err(no_binary)?;
    let mut binary = Vec::new();
    file.read_to_end(&mut binary)
        .map_err(|error| no_binary(zip::result::ZipError::Io(error)))?;
    Ok(binary)
}

#[cfg(test)]
mod tests;
