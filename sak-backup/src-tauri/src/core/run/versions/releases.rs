//! the releases of `restic-versions.txt` for the tests: each is downloaded once and kept in
//! `build/restic/downloads`, which the workflow caches, and nothing of a download or of that folder
//! is used before it has the sha-256 of the file. The program is unpacked next to it, in
//! `build/restic/programs`, which is not cached

use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// the systems with a release: as rust names them, and the end of the name of their download
pub(super) const SYSTEMS: [(&str, &str, &str); 4] = [
    ("linux", "x86_64", "linux_amd64.bz2"),
    ("macos", "x86_64", "darwin_amd64.bz2"),
    ("macos", "aarch64", "darwin_arm64.bz2"),
    ("windows", "x86_64", "windows_amd64.zip"),
];

/// a download of a release for one of the systems
pub(super) struct Release {
    pub version: &'static str,
    pub end: &'static str,
    checksum: &'static str,
}

/// the lines of `restic-versions.txt`
pub(super) fn all() -> Vec<Release> {
    include_str!("../../../../../restic-versions.txt")
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let columns: Vec<&str> = line.split(' ').collect();
            let [version, end, checksum] = columns[..] else {
                panic!("not a version, an end and a checksum: {line}");
            };
            let is_hex = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
            assert!(
                checksum.len() == 64 && checksum.chars().all(is_hex),
                "{line}"
            );
            Release {
                version,
                end,
                checksum,
            }
        })
        .collect()
}

/// restic `version` for this system, downloaded when it is not there yet. The tests are processes of
/// their own and run at the same time: one gets it, the others wait for it
pub(super) fn program(version: &str) -> PathBuf {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let (.., end) = SYSTEMS
        .into_iter()
        .find(|system| (system.0, system.1) == (os, arch))
        .unwrap_or_else(|| panic!("restic-versions.txt has no releases for {os} {arch}"));
    let release = all()
        .into_iter()
        .find(|release| (release.version, release.end) == (version, end))
        .unwrap_or_else(|| panic!("restic-versions.txt has no {version} {end}"));

    let cache = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/restic");
    let (downloads, programs) = (cache.join("downloads"), cache.join("programs"));
    // by its checksum: another download of the version is another program
    let programs = programs.join(format!("{version}-{}", &release.checksum[..16]));
    for dir in [&downloads, &programs] {
        fs::create_dir_all(dir).unwrap_or_else(|error| panic!("{}: {error}", dir.display()));
    }
    // released when it is dropped, also when the process ends
    let lock = File::create(programs.join("lock")).unwrap();
    lock.lock().unwrap();

    let name = if cfg!(windows) {
        "restic.exe"
    } else {
        "restic"
    };
    let program = programs.join(name);
    if !program.exists() {
        let file = format!("restic_{version}_{end}");
        let archive = downloads.join(&file);
        if !is_checked(&archive, release.checksum) {
            let url =
                format!("https://github.com/restic/restic/releases/download/v{version}/{file}");
            keep(&archive, &download(&url), release.checksum)
                .unwrap_or_else(|error| panic!("{url}: {error}"));
        }
        // under its name only once it is there as a whole
        let part = programs.join("part");
        unpack(&archive, &part);
        fs::rename(&part, &program).unwrap();
    }
    program
}

/// over https only, also where github leads on to; tried again when the network or the answer fails
fn download(url: &str) -> Vec<u8> {
    let get = async || -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let client = reqwest::Client::builder()
            .https_only(true)
            .timeout(Duration::from_secs(120))
            .build()?;
        let answer = client.get(url).send().await?;
        // error_for_status takes only 400 to 599 for an error, github also answers 618
        if !answer.status().is_success() {
            return Err(format!("answered {}", answer.status()).into());
        }
        Ok(answer.bytes().await?.to_vec())
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut tries = 0;
    loop {
        tries += 1;
        match runtime.block_on(get()) {
            Ok(bytes) => return bytes,
            Err(error) if tries == 3 => panic!("{url}: {error}"),
            Err(_) => std::thread::sleep(Duration::from_secs(5 * tries)),
        }
    }
}

fn sha256(bytes: &[u8]) -> String {
    sak_desktop_shared::encoding::hex(&Sha256::digest(bytes))
}

/// whether the file is there with this sha-256
fn is_checked(path: &Path, checksum: &str) -> bool {
    fs::read(path).is_ok_and(|bytes| sha256(&bytes) == checksum)
}

/// keeps a download with this sha-256 at `path`, in the place of what is there; nothing of another one
fn keep(path: &Path, bytes: &[u8], checksum: &str) -> Result<(), String> {
    let found = sha256(bytes);
    if found != checksum {
        return Err(format!("its sha-256 is {found}, not {checksum}"));
    }
    let part = path.with_extension("part");
    fs::write(&part, bytes)
        .and_then(|()| fs::rename(&part, path))
        .map_err(|error| error.to_string())
}

/// the program of a checked archive as the executable file `program`
fn unpack(archive: &Path, program: &Path) {
    let _ = fs::remove_file(program);
    let mut file = File::create(program).unwrap();
    if archive.extension().is_some_and(|end| end == "zip") {
        let mut zip = zip::ZipArchive::new(File::open(archive).unwrap()).unwrap();
        assert_eq!(zip.len(), 1, "{}: only the program", archive.display());
        std::io::copy(&mut zip.by_index(0).unwrap(), &mut file).unwrap();
    } else {
        // linux and macOS have it
        let unpacked = Command::new("bunzip2")
            .arg("--stdout")
            .arg(archive)
            .stdin(Stdio::null())
            .stdout(file.try_clone().unwrap())
            .status()
            .expect("bunzip2 on the path");
        assert!(unpacked.success(), "{}: {unpacked}", archive.display());
    }
    file.flush().unwrap();
    #[cfg(unix)]
    super::allow(program, 0o755);
}

/// in the unit tests, without a network
#[test]
fn nothing_is_used_or_kept_without_its_checksum() {
    let id = sak_desktop_shared::encoding::random_hex::<8>().unwrap();
    let dir = std::env::temp_dir().join(format!("sak-restic-releases-{id}"));
    fs::create_dir_all(&dir).unwrap();
    let (archive, right) = (dir.join("restic.bz2"), sha256(b"right"));
    // sha-256 of the empty text, so it is no hash of its own
    let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    assert_eq!(sha256(b""), empty);

    assert!(!is_checked(&archive, &right), "not there");
    assert!(keep(&archive, b"wrong", &right).is_err());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    // a cache that was damaged or changed is replaced by the right download only
    fs::write(&archive, b"changed").unwrap();
    assert!(!is_checked(&archive, &right));
    assert!(keep(&archive, b"wrong", &right).is_err());
    assert_eq!(fs::read(&archive).unwrap(), b"changed");
    keep(&archive, b"right", &right).unwrap();
    assert!(is_checked(&archive, &right));
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    fs::remove_dir_all(&dir).unwrap();
}
