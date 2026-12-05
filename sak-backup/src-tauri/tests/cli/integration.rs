//! the backend of a test, a session on it, and sakbackup with both

mod errors;
mod plans;
mod restore;
mod run;
#[cfg(unix)]
mod signals;

use std::collections::BTreeMap;
use std::io::Read;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

// the admin password of the backend and its argon2id hash (the one of local:backend:run)
const ADMIN_PASSWORD: &str = "a password of sixteen";

const ADMIN_PASSWORD_HASH: &str = "$argon2id$v=19$m=65536,t=3,p=1$al/AGZtQJD5CTnS21yvIXg$L7n0a0d/Gu4awCZm7tuz99SWhVvUedmj0UABpTBu6l4";

const REPO_PASSWORD: &str = "the password of the repository";

/// the backend in a process of its own, stopped when dropped
struct Backend {
    child: Child,
    port: u16,
}

impl Drop for Backend {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn start_backend(work: &Path) -> Backend {
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../sak-backend/build/install/sak-backend/bin/sak-backend");
    assert!(
        script.is_file(),
        "{} is missing, run ./gradlew :sak-backend:installDist",
        script.display()
    );
    let port = free_port();
    let data = work.join("data");
    std::fs::create_dir_all(&data).unwrap();
    // single user: the password login only, no mail server; nothing listens for caddy, the
    // backend keeps trying in the background. A value starting with $ is a variable
    let config = format!(
        "ktor:\n  deployment:\n    port: {port}\nsak:\n  data_dir: $SAK_TEST_DATA_DIR\n  root_domain: example.org\n  dns_mode: domain\n  \
             caddy_admin_url: http://127.0.0.1:1\n  auth:\n    frontend_url: http://127.0.0.1:{port}\n    admins:\n      - admin@example.org\n    \
             admin_password: $SAK_TEST_ADMIN_PASSWORD_HASH\n"
    );
    let config_file = work.join("config.yaml");
    std::fs::write(&config_file, config).unwrap();
    let log = std::fs::File::create(work.join("backend.log")).unwrap();
    let child = Command::new(script)
        .arg(format!("-config={}", config_file.display()))
        .env("SAK_TEST_DATA_DIR", &data)
        .env("SAK_TEST_ADMIN_PASSWORD_HASH", ADMIN_PASSWORD_HASH)
        .stdout(Stdio::from(log.try_clone().unwrap()))
        .stderr(Stdio::from(log))
        .spawn()
        .expect("the backend starts");
    let backend = Backend { child, port };
    let started = Instant::now();
    while http("GET", port, "/api/v1/info", None, None).0 != 200 {
        assert!(
            started.elapsed() < Duration::from_secs(120),
            "the backend did not answer, see {}",
            work.join("backend.log").display()
        );
        std::thread::sleep(Duration::from_millis(500));
    }
    backend
}

/// one request with std only: its status and its body
fn http(
    method: &str,
    port: u16,
    path: &str,
    body: Option<&str>,
    bearer: Option<&str>,
) -> (u16, String) {
    use std::io::Write;
    let Ok(mut stream) = std::net::TcpStream::connect(("127.0.0.1", port)) else {
        return (0, String::new());
    };
    let body = body.unwrap_or("");
    let auth = bearer
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Type: application/json\r\n{auth}Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer);
    let status = answer
        .split(' ')
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let content = answer
        .split_once("\r\n\r\n")
        .map(|(_, content)| content.to_string())
        .unwrap_or_default();
    (status, content)
}

/// a session token of the admin, by the password login
fn sign_in(port: u16) -> String {
    let (status, body) = http(
        "POST",
        port,
        "/api/v1/auth/login/password",
        Some(&format!(r#"{{"password":"{ADMIN_PASSWORD}"}}"#)),
        None,
    );
    assert_eq!(status, 200, "{body}");
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    value["sessionToken"].as_str().unwrap().to_string()
}

/// sakbackup with the session and `password` of the repository in its environment, as it ended
fn sakbackup_output(work: &Path, port: u16, token: &str, password: &str, args: &[&str]) -> Output {
    sakbackup_command(work, port, token, password, args)
        .output()
        .unwrap()
}

fn sakbackup_command(
    work: &Path,
    port: u16,
    token: &str,
    password: &str,
    args: &[&str],
) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sakbackup"));
    command
        .args(args)
        .env_remove("SAK_BACKUP_ADDRESS")
        .env_remove("SAK_BACKUP_SESSION_TOKEN")
        .env_remove("SAK_BACKUP_REPO_PASSWORD")
        .env("SAK_BACKUP_ADDRESS", format!("http://127.0.0.1:{port}"))
        .env("SAK_BACKUP_SESSION_TOKEN", token)
        .env("SAK_BACKUP_REPO_PASSWORD", password)
        .env("HOME", work)
        .env("XDG_CONFIG_HOME", work.join("config"))
        .env("XDG_CACHE_HOME", work.join("cache"))
        // a relative path of the arguments is below the work of the test
        .current_dir(work)
        .stdin(Stdio::null());
    command
}

/// sakbackup with the session and the password of the repository in its environment
fn sakbackup(work: &Path, port: u16, token: &str, args: &[&str]) -> Output {
    let output = sakbackup_output(work, port, token, REPO_PASSWORD, args);
    assert!(
        output.status.success(),
        "sakbackup {} failed: {}{}",
        args.join(" "),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

/// a backend of its own with a signed in user, in a directory of the test that goes at its end
struct Instance {
    work: PathBuf,
    backend: Option<Backend>,
    token: String,
}

impl Instance {
    fn start(test: &str) -> Instance {
        let work =
            std::env::temp_dir().join(format!("sakbackup-cli-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work).unwrap();
        let backend = start_backend(&work);
        let token = sign_in(backend.port);
        Instance {
            work,
            backend: Some(backend),
            token,
        }
    }

    /// sakbackup with this instance, its standard output; it fails the test when it fails
    fn run(&self, args: &[&str]) -> String {
        let port = self.backend.as_ref().unwrap().port;
        String::from_utf8_lossy(&sakbackup(&self.work, port, &self.token, args).stdout).into_owned()
    }

    /// sakbackup with this instance and `password` that must end with `code`: its standard error
    fn end_with(&self, code: i32, password: &str, args: &[&str]) -> String {
        let port = self.backend.as_ref().unwrap().port;
        let output = sakbackup_output(&self.work, port, &self.token, password, args);
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert_eq!(
            output.status.code(),
            Some(code),
            "sakbackup {}: {}{said}",
            args.join(" "),
            String::from_utf8_lossy(&output.stdout)
        );
        said
    }

    /// the same with a command that failed: it ends with 1
    fn fail_with(&self, password: &str, args: &[&str]) -> String {
        self.end_with(1, password, args)
    }

    /// sakbackup with this instance that must fail: its standard error
    fn fail(&self, args: &[&str]) -> String {
        self.fail_with(REPO_PASSWORD, args)
    }

    /// the directories of the repositories of restic on the data volume of the instance
    fn restic_dirs(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(self.work.join("data/restic"))
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().path())
                    .filter(|path| !path.ends_with(".tmp"))
                    .collect()
            })
            .unwrap_or_default();
        dirs.sort();
        dirs
    }

    /// the repositories and their sizes, as `repo list` shows them
    fn repositories(&self) -> BTreeMap<String, u64> {
        self.run(&["repo", "list"])
            .lines()
            .map(|line| {
                let mut columns = line.split('\t');
                let name = columns.next().unwrap().to_string();
                (name, columns.next().unwrap().parse().unwrap())
            })
            .collect()
    }

    /// a backup plan of the folder into the repository, and its first run
    fn back_up(&self, plan: &str, repository: &str, folder: &Path) {
        self.run(&[
            "plan",
            "create",
            plan,
            "--repo",
            repository,
            folder.to_str().unwrap(),
        ]);
        let listed = self.run(&["plan", "list"]);
        assert!(
            listed.contains(plan) && listed.contains(folder.to_str().unwrap()),
            "{listed}"
        );
        // the first run initializes the repository with the password of the variable, when asked
        // to (BK-6)
        self.run(&["run", plan, "--init"]);
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        drop(self.backend.take());
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.work);
        }
    }
}

/// a folder with a file of random content below a folder of its own and a text file: the
/// contents by their paths in the folder
fn folder(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    std::fs::create_dir_all(dir.join("nested")).unwrap();
    let mut random = vec![0u8; 1024 * 1024];
    getrandom::fill(&mut random).unwrap();
    let files = BTreeMap::from([
        (PathBuf::from("nested/random.bin"), random),
        (PathBuf::from("letter.txt"), b"Dear restic".to_vec()),
    ]);
    for (path, content) in &files {
        std::fs::write(dir.join(path), content).unwrap();
    }
    files
}

/// the files of `dir` have the contents of `files`
fn assert_same(files: &BTreeMap<PathBuf, Vec<u8>>, dir: &Path) {
    for (path, content) in files {
        let restored = std::fs::read(dir.join(path))
            .unwrap_or_else(|error| panic!("{}: {error}", dir.join(path).display()));
        assert!(restored == *content, "{} differs", path.display());
    }
}

/// the size of the files, to compare with the size of a repository
fn size(files: &BTreeMap<PathBuf, Vec<u8>>) -> u64 {
    files.values().map(|content| content.len() as u64).sum()
}
