//! Provides a disposable Postgres server per test process, to support real database
//! scenarios so that local servers and their data stay untouched.

use std::cell::RefCell;
use std::fs;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use assert_cmd::prelude::OutputAssertExt;
use tempfile::TempDir;

pub struct Server {
    root: TempDir,
}

pub fn server() -> Option<&'static Server> {
    static SERVER: OnceLock<Option<Server>> = OnceLock::new();
    SERVER.get_or_init(Server::start).as_ref()
}

thread_local! {
    static RECORDING_IN: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Run an ordinary SQLite scenario on Postgres, local to this test's thread.
pub fn record_new_fakes_in(url: Option<&str>) {
    RECORDING_IN.set(url.map(str::to_owned));
}

pub fn settings_for_new_fake(identity: &str) -> Option<String> {
    RECORDING_IN.with_borrow(|url| {
        url.as_ref()
            .map(|url| format!("project: {identity}\nurl: {url}\n"))
    })
}

impl Server {
    fn start() -> Option<Server> {
        let Some(bin) = postgres_bin() else {
            let required = "SUPER_CODE_TESTS_NEED_POSTGRES";
            let why = "no working initdb and postgres found. Install PostgreSQL 14+ with brew install postgresql@17 or apt install postgresql";
            assert!(
                std::env::var_os(required).is_none(),
                "{required} is set and {why}"
            );
            // Show skipped tests even when the harness captures passing output.
            let _ = writeln!(std::io::stderr(), "NOTE: Postgres tests skipped. {why}");
            return None;
        };
        let root = tempfile::Builder::new().prefix("scpg").tempdir().unwrap();
        let data = root.path().join("data");
        Command::new(bin.join("initdb"))
            .args(["-A", "trust", "-U", "tests", "-N", "-E", "UTF8", "-D"])
            .arg(&data)
            .assert()
            .success();

        // Give the watcher its own process group. If the runner tears down
        // the test group, Postgres still needs to release its shared memory.
        let watcher = r#"
          ("$1" -D "$2" -k "$3" -c listen_addresses= -c fsync=off -c synchronous_commit=off \
             -c full_page_writes=off -c max_connections=300 >"$3/log" 2>&1 & server=$!
           while kill -0 "$4" 2>/dev/null && kill -0 "$server" 2>/dev/null; do sleep 0.5; done
           kill -INT "$server" 2>/dev/null
           wait "$server"
           rm -rf "$3") </dev/null >/dev/null 2>&1 &
        "#;
        Command::new("sh")
            .process_group(0)
            .args(["-c", watcher, "watcher"])
            .arg(bin.join("postgres"))
            .arg(data)
            .arg(root.path())
            .arg(std::process::id().to_string())
            .assert()
            .success();
        let server = Self { root };
        let started = Instant::now();
        while postgres::Client::connect(&server.shared_url(), postgres::NoTls).is_err() {
            if started.elapsed() >= Duration::from_secs(30) {
                let log = fs::read_to_string(server.root.path().join("log")).unwrap_or_default();
                panic!("Postgres failed to start: {log}");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Some(server)
    }

    pub fn url(&self, name: &str) -> String {
        let socket = self.root.path().display().to_string().replace('/', "%2F");
        format!("postgres://tests@{socket}/{name}")
    }

    pub fn shared_url(&self) -> String {
        self.url("postgres")
    }

    pub fn client(&self, name: &str) -> postgres::Client {
        postgres::Client::connect(&self.url(name), postgres::NoTls).expect("test server")
    }

    pub fn new_database(&self, name: &str) -> String {
        self.client("postgres")
            .batch_execute(&format!("CREATE DATABASE {name}"))
            .expect("fresh test database");
        self.url(name)
    }
}

fn postgres_bin() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .find(|dir| works(dir))
        .or_else(|| {
            let mut installed = Vec::new();
            for (parent, prefix) in [
                ("/opt/homebrew/opt", "postgresql"),
                ("/usr/local/opt", "postgresql"),
                ("/usr/lib/postgresql", ""),
                ("/Applications/Postgres.app/Contents/Versions", ""),
            ] {
                let Ok(entries) = fs::read_dir(parent) else {
                    continue;
                };
                for entry in entries.flatten() {
                    if entry.file_name().to_string_lossy().starts_with(prefix) {
                        installed.push(entry.path().join("bin"));
                    }
                }
            }
            installed.sort();
            installed.into_iter().rev().find(|dir| works(dir))
        })
}

fn works(bin: &Path) -> bool {
    ["initdb", "postgres"].iter().all(|name| {
        Command::new(bin.join(name))
            .arg("--version")
            .output()
            .is_ok_and(|out| out.status.success())
    })
}
