use super::*;
use crate::encoding::random_hex;

/// sakadmin as a release of the tests has it
const APP: App = App::new("sakadmin", "sak-admin-cli");

/// sakbackup, an app with zips and binaries of its own
const BACKUP: App = App::new("sakbackup", "sak-backup");

/// the binary of the zip of `APP` on this platform
fn binary() -> String {
    APP.binaries()[0].clone()
}

/// the name of the zip of `app` of the release `version` on this platform
fn zip_name(app: &App, version: &str) -> String {
    format!("{}-{}-{version}.zip", app.zip, platform())
}

#[test]
fn the_zip_of_a_release_names_the_system_and_the_architecture() {
    // the platforms desktop:build makes zips of
    let expected = if cfg!(target_os = "macos") {
        Some("macos-universal")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("linux-x86_64")
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("windows-x86_64")
    } else {
        None
    };
    if let Some(expected) = expected {
        assert_eq!(platform(), expected);
        assert_eq!(
            zip_name(&BACKUP, "0.2.0"),
            format!("sak-backup-{expected}-0.2.0.zip")
        );
    }
}

#[test]
fn the_zip_of_an_app_has_its_binaries() {
    if cfg!(windows) {
        assert_eq!(BACKUP.binaries(), ["sakbackup.exe", "sakbackup-cli.exe"]);
    } else {
        assert_eq!(BACKUP.binaries(), ["sakbackup"]);
    }
}
use std::io::Write;
use std::sync::Mutex;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn zip_of(name: &str, content: &[u8]) -> Vec<u8> {
    zip_with(&[(name.to_string(), content.to_vec())])
}

/// a zip of the files, each a name and its content
fn zip_with(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in files {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn sha256_of(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// a github with the release `tag`, its zip of this platform, the sha-256 `checksum` and a
/// signature the check of the tests takes (`SIGNED`)
async fn github(tag: &str, zip: Vec<u8>, checksum: &str) -> MockServer {
    github_signed(tag, zip, checksum, SIGNED).await
}

/// the bundle of a signature `fake_signature` takes
const SIGNED: &[u8] = b"signed by the release workflow";

fn fake_signature(_: &[u8], bundle: &[u8], name: &str, _: &Version) -> Result<(), String> {
    if bundle == SIGNED {
        Ok(())
    } else {
        Err(format!("{name} is not signed"))
    }
}

async fn github_signed(tag: &str, zip: Vec<u8>, checksum: &str, bundle: &[u8]) -> MockServer {
    let name = zip_name(&APP, tag.trim_start_matches('v'));
    github_file(tag, &name, zip, checksum, bundle).await
}

/// a github with the release `tag` and its file `name` (a zip, an AppImage)
async fn github_file(
    tag: &str,
    name: &str,
    zip: Vec<u8>,
    checksum: &str,
    bundle: &[u8],
) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
            .and(path("/releases/latest"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "tag_name": tag,
                "assets": [
                    { "name": name, "browser_download_url": format!("{}/zip", server.uri()) },
                    { "name": format!("{name}.sha256"), "browser_download_url": format!("{}/sha256", server.uri()) },
                    { "name": format!("{name}.sigstore.json"), "browser_download_url": format!("{}/bundle", server.uri()) },
                ],
            })))
            .mount(&server)
            .await;
    Mock::given(method("GET"))
        .and(path("/zip"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(zip))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/sha256"))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!("{checksum}  {name}\n")))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/bundle"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(bundle.to_vec()))
        .mount(&server)
        .await;
    server
}

fn updater(server: &MockServer, current: &'static str) -> Updater {
    Updater::new(APP, current, server.uri(), false, fake_signature)
}

/// the binaries handed to `replace`, never the binary of the test
fn recording(replaced: &Mutex<Vec<Vec<u8>>>) -> impl Fn(&Path) -> std::io::Result<()> + '_ {
    move |binary| {
        replaced.lock().unwrap().push(std::fs::read(binary)?);
        Ok(())
    }
}

#[tokio::test]
async fn a_newer_release_is_an_update_the_same_or_an_older_one_is_none() {
    let server = github("v0.2.0", Vec::new(), "").await;
    assert_eq!(
        updater(&server, "0.1.1").check().await,
        Ok(Status::Newer {
            current: "0.1.1".into(),
            newest: "0.2.0".into()
        })
    );
    for current in ["0.2.0", "0.10.0"] {
        assert_eq!(
            updater(&server, current).check().await,
            Ok(Status::UpToDate {
                current: current.into()
            })
        );
    }
}

#[tokio::test]
async fn a_build_that_is_no_release_asks_nothing() {
    let server = MockServer::start().await;
    assert_eq!(
        updater(&server, "latest").check().await,
        Ok(Status::NoRelease {
            current: "latest".into()
        })
    );
    assert_eq!(
        updater(&server, "latest").install(&|_| Ok(())).await,
        Ok(Status::NoRelease {
            current: "latest".into()
        })
    );
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn the_command_of_a_build_that_is_no_release_says_so_and_asks_nothing() {
    let lines = Mutex::new(Vec::new());
    let available = updater(&MockServer::start().await, "latest")
        .run(true, &|line| lines.lock().unwrap().push(line))
        .await;
    assert_eq!(available, Ok(false));
    assert_eq!(
        *lines.lock().unwrap(),
        vec![
            "This sakadmin (latest) is not a release, so there is nothing to compare it with."
                .to_string()
        ]
    );
}

#[test]
fn the_texts_and_the_footer_name_the_app() {
    let newer = Status::Newer {
        current: "0.1.1".into(),
        newest: "0.2.0".into(),
    };
    assert_eq!(
        newer.message(&BACKUP),
        "sakbackup 0.2.0 is available (installed: 0.1.1)."
    );
    assert_eq!(
        newer.installed_message(&BACKUP),
        "sakbackup was updated from 0.1.1 to 0.2.0. Start sakbackup again to use the new version."
    );
    // the version of the build: latest, or the one of the tag when the release builds it
    // (VERSION of the workflow), which then is a release
    let is_release = Version::parse(crate::VERSION).is_ok();
    assert_eq!(is_release, crate::VERSION != "latest");
    let version = version_of(&BACKUP);
    assert_eq!(
        (version.app, version.version, version.receiver),
        ("sakbackup", crate::VERSION, "github.com")
    );
}

#[tokio::test]
async fn the_zip_of_a_release_is_the_one_of_the_app() {
    // a release that has the zip of sakadmin only
    let zip = zip_of(&binary(), b"the new sakadmin");
    let server = github("v0.2.0", zip.clone(), &sha256_of(&zip)).await;
    let backup = Updater::new(BACKUP, "0.1.1", server.uri(), false, fake_signature);
    let error = backup.check().await.unwrap_err();
    assert!(error.contains(&zip_name(&BACKUP, "0.2.0")), "{error}");
}

#[tokio::test]
async fn the_update_replaces_the_binary_with_the_one_of_the_zip() {
    // each binary of the app on this platform: on windows the window and the command line
    let files: Vec<(String, Vec<u8>)> = APP
        .binaries()
        .into_iter()
        .map(|name| {
            let content = format!("the new {}", name.trim_end_matches(".exe")).into_bytes();
            (name, content)
        })
        .collect();
    let zip = zip_with(&files);
    let checksum = sha256_of(&zip);
    let server = github("v0.2.0", zip, &checksum).await;
    let replaced = Mutex::new(Vec::new());
    let status = updater(&server, "0.1.1")
        .install(&recording(&replaced))
        .await;
    assert_eq!(
        status,
        Ok(Status::Newer {
            current: "0.1.1".into(),
            newest: "0.2.0".into()
        })
    );
    // the running one, the first when the test is none of them, is replaced
    assert_eq!(
        *replaced.lock().unwrap(),
        vec![b"the new sakadmin".to_vec()]
    );
    // the others are written next to it
    for (name, content) in &files[1..] {
        let beside = std::env::current_exe().unwrap().with_file_name(name);
        assert_eq!(std::fs::read(&beside).unwrap(), *content, "{name}");
        std::fs::remove_file(beside).unwrap();
    }
}

#[tokio::test]
async fn an_appimage_is_replaced_by_the_appimage_of_the_release() {
    let name = format!("{}-{}-0.2.0.AppImage", APP.zip, platform());
    let image = b"the new AppImage".to_vec();
    let server = github_file("v0.2.0", &name, image.clone(), &sha256_of(&image), SIGNED).await;
    let dir = std::env::temp_dir().join(format!("sak-update-{}", random_hex::<8>().unwrap()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("sakadmin.AppImage");
    std::fs::write(&path, b"the old AppImage").unwrap();
    let replaced = Mutex::new(Vec::new());
    let status = updater(&server, "0.1.1")
        .installed(Install::AppImage(path.clone()))
        .install(&recording(&replaced))
        .await;
    assert!(matches!(status, Ok(Status::Newer { .. })), "{status:?}");
    // the AppImage is written over, the running binary of its mount is not replaced
    assert_eq!(std::fs::read(&path).unwrap(), image);
    assert!(replaced.lock().unwrap().is_empty());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_package_is_told_to_update_by_its_package_manager_and_downloads_nothing() {
    let zip = zip_of(&binary(), b"the new sakadmin");
    let server = github("v0.2.0", zip.clone(), &sha256_of(&zip)).await;
    let package = || updater(&server, "0.1.1").installed(Install::Package);
    let status = package()
        .install(&|_| panic!("a package is never replaced"))
        .await;
    let expected = Status::NewerPackage {
        current: "0.1.1".into(),
        newest: "0.2.0".into(),
    };
    assert_eq!(status, Ok(expected.clone()));
    assert_eq!(newer(&expected), None);
    assert!(
        expected.message(&APP).contains("installed with a package"),
        "{}",
        expected.message(&APP)
    );
    // the command says so and ends as "update available", also without --check
    let lines = Mutex::new(Vec::new());
    assert_eq!(
        package()
            .run(false, &|line| lines.lock().unwrap().push(line))
            .await,
        Ok(true)
    );
    assert!(
        lines
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .contains("download the new .deb or .rpm")
    );
    // only the release was asked, nothing downloaded
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests
            .iter()
            .all(|request| request.url.path() == "/releases/latest")
    );
}

#[tokio::test]
async fn an_up_to_date_sakadmin_downloads_nothing() {
    let server = github("v0.1.1", Vec::new(), "").await;
    let replaced = Mutex::new(Vec::new());
    let status = updater(&server, "0.1.1")
        .install(&recording(&replaced))
        .await;
    assert_eq!(
        status,
        Ok(Status::UpToDate {
            current: "0.1.1".into()
        })
    );
    assert!(replaced.lock().unwrap().is_empty());
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
}

#[tokio::test]
async fn a_wrong_checksum_or_a_zip_without_the_binary_replaces_nothing() {
    let wrong = zip_of(&binary(), b"the new sakadmin");
    let without = zip_of("README", b"no binary");
    for (zip, checksum) in [
        (wrong.clone(), sha256_of(b"something else")),
        (without.clone(), sha256_of(&without)),
    ] {
        let server = github("v0.2.0", zip, &checksum).await;
        let replaced = Mutex::new(Vec::new());
        let result = updater(&server, "0.1.1")
            .install(&recording(&replaced))
            .await;
        assert!(result.is_err(), "{result:?}");
        assert!(replaced.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_zip_without_the_signature_of_the_release_workflow_replaces_nothing() {
    let zip = zip_of(&binary(), b"the new sakadmin");
    let checksum = sha256_of(&zip);
    let server = github_signed("v0.2.0", zip, &checksum, b"signed by someone else").await;
    let replaced = Mutex::new(Vec::new());
    let error = updater(&server, "0.1.1")
        .install(&recording(&replaced))
        .await
        .unwrap_err();
    assert!(error.contains("is not signed"), "{error}");
    assert!(replaced.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_release_without_a_signature_downloads_nothing() {
    let server = MockServer::start().await;
    let name = zip_name(&APP, "0.2.0");
    Mock::given(method("GET"))
            .and(path("/releases/latest"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "tag_name": "v0.2.0",
                "assets": [
                    { "name": name, "browser_download_url": format!("{}/zip", server.uri()) },
                    { "name": format!("{name}.sha256"), "browser_download_url": format!("{}/sha256", server.uri()) },
                ],
            })))
            .mount(&server)
            .await;
    let error = updater(&server, "0.1.1")
        .install(&|_| Ok(()))
        .await
        .unwrap_err();
    assert!(error.contains(&format!("{name}.sigstore.json")), "{error}");
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

/// a blob that cosign 3 signed, keyless (from the tests of sigstore-verify, Apache-2.0): its
/// certificate is of an e-mail address that signed in with github
const BLOB: &[u8] = include_bytes!("../testdata/cosign-v3-blob.txt");
const BLOB_BUNDLE: &[u8] = include_bytes!("../testdata/cosign-v3-blob.sigstore.json");
const BLOB_SIGNER: &str = "w.vollprecht@gmail.com";
const BLOB_ISSUER: &str = "https://github.com/login/oauth";

#[test]
fn a_signature_is_verified_for_its_signer_against_the_trusted_root_of_sigstore() {
    let version = Version::new(0, 2, 0);
    let check = |blob: &[u8], bundle: &[u8], signer: &str, issuer: &str| {
        verify_signed_by(
            blob,
            bundle,
            "blob",
            &version,
            Identity::Email(signer.to_string()),
            issuer,
        )
    };
    assert_eq!(check(BLOB, BLOB_BUNDLE, BLOB_SIGNER, BLOB_ISSUER), Ok(()));
    // another signer, another issuer, another content, no bundle
    assert!(check(BLOB, BLOB_BUNDLE, "someone@example.org", BLOB_ISSUER).is_err());
    assert!(check(BLOB, BLOB_BUNDLE, BLOB_SIGNER, SIGNER_ISSUER).is_err());
    assert!(check(b"another blob", BLOB_BUNDLE, BLOB_SIGNER, BLOB_ISSUER).is_err());
    let error = check(BLOB, b"not json", BLOB_SIGNER, BLOB_ISSUER).unwrap_err();
    assert!(
        error.starts_with("blob is not signed by the release workflow of 0.2.0"),
        "{error}"
    );
    // valid, but not by the release workflow
    assert!(verify_signature(BLOB, BLOB_BUNDLE, "blob", &version).is_err());
}

/// the release verifies what it signed with cosign against this file (`mise run admin-cli:release`,
/// `image:sign`), so a root of sigstore that cosign knows and sakadmin does not fails there
#[test]
fn the_trusted_root_of_the_repository_is_the_one_sakadmin_embeds() {
    assert_eq!(
        include_str!("../../../sak-admin-cli/src-tauri/trusted_root.json"),
        sigstore_verify::trust_root::SIGSTORE_PRODUCTION_TRUSTED_ROOT,
        "sak-admin-cli/src-tauri/trusted_root.json is not the trusted root of sigstore-verify, copy it from the crate"
    );
}

#[test]
fn the_zips_of_a_release_are_signed_by_the_workflow_at_its_tag() {
    assert_eq!(
        sigstore::signer_at_tag(&Version::new(1, 2, 3)),
        "https://github.com/pellepelster/swiss-army-knife/.github/workflows/swiss-army-knife.yml@refs/tags/v1.2.3"
    );
}

#[tokio::test]
async fn a_release_without_the_zip_of_the_platform_says_so() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/releases/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "tag_name": "v0.2.0",
            "assets": [],
        })))
        .mount(&server)
        .await;
    let error = updater(&server, "0.1.1").check().await.unwrap_err();
    assert!(error.contains(&zip_name(&APP, "0.2.0")), "{error}");
}

#[tokio::test]
async fn a_redirect_away_from_github_is_not_followed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/releases/latest"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "https://example.org/"))
        .mount(&server)
        .await;
    let error = updater(&server, "0.1.1").check().await.unwrap_err();
    assert!(error.contains("302"), "{error}");
    assert!(is_github("release-assets.githubusercontent.com"));
    assert!(!is_github("githubusercontent.com.example.org"));
}

#[tokio::test]
async fn github_is_asked_over_https_only() {
    let updater = Updater::new(
        APP,
        "0.1.1",
        "http://api.github.com/repos/x".into(),
        true,
        verify_signature,
    );
    assert_eq!(
            updater.check().await,
            Err(
                "http://api.github.com/repos/x/releases/latest is not an https address; sakadmin asks GitHub over https only."
                    .into()
            )
        );
}

#[tokio::test]
async fn a_download_is_asked_of_github_only() {
    let updater = Updater::new(APP, "0.1.1", API.into(), true, verify_signature);
    let error = updater
        .download("https://example.org/sak-admin-cli.zip")
        .await
        .unwrap_err();
    assert_eq!(
        error,
        "https://example.org/sak-admin-cli.zip is not a GitHub address; sakadmin downloads from GitHub only."
    );
    assert_eq!(
            to_github("https://github.com.example.org/x", &APP),
            Err("https://github.com.example.org/x is not a GitHub address; sakadmin downloads from GitHub only.".into())
        );
    assert_eq!(
        to_github("https://objects.githubusercontent.com/x", &APP),
        Ok(())
    );
    assert_eq!(to_github(API, &APP), Ok(()));
}
