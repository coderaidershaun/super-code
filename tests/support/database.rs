//! Provides one throwaway Postgres server for a whole test run, or a printed line
//! saying why there is none, to support the tests of the Postgres store so that no
//! test touches a server of the person's own and a machine without PostgreSQL still
//! runs the rest of the suite.

use std::cell::RefCell;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use tempfile::TempDir;

/// The folders where an installed PostgreSQL keeps `initdb` and `postgres`,
/// for a machine whose `PATH` has none, or a broken one.
const INSTALL_GLOBS: [&str; 4] = [
    "/opt/homebrew/opt/postgresql*/bin",
    "/usr/local/opt/postgresql*/bin",
    "/usr/lib/postgresql/*/bin",
    "/Applications/Postgres.app/Contents/Versions/*/bin",
];

/// The server: its data and socket live in a folder of the test run, and a
/// watcher stops it and removes the folder when the test process ends,
/// however it ends.
pub struct Server {
    /// Kept so the folder is not removed while the server runs; the watcher
    /// removes it after.
    _root: TempDir,
    socket: PathBuf,
}

/// Set to make a machine without PostgreSQL fail the suite, as CI should.
const REQUIRED: &str = "SUPER_CODE_TESTS_NEED_POSTGRES";

/// The server of this test run, started by the first test that needs it;
/// `None`, said once on the terminal, when PostgreSQL is not installed.
pub fn server() -> Option<&'static Server> {
    static SERVER: OnceLock<Option<Server>> = OnceLock::new();
    SERVER.get_or_init(Server::start).as_ref()
}

thread_local! {
    static RECORDING_IN: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Makes each [`crate::support::Fake`] this thread makes from now on record
/// into the database at `url`, as `super-code init --database-url` would
/// have it, so a scenario written for the SQLite store runs on Postgres.
pub fn record_new_fakes_in(url: Option<&str>) {
    RECORDING_IN.with(|cell| *cell.borrow_mut() = url.map(str::to_owned));
}

/// The project's own settings a new fake gets: the URL set by
/// [`record_new_fakes_in`], with an identity of its own.
pub fn settings_for_new_fake(identity: &str) -> Option<String> {
    RECORDING_IN.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|url| format!("project: {identity}\nurl: {url}\n"))
    })
}

impl Server {
    fn start() -> Option<Server> {
        let Some(bin) = postgres_bin() else {
            let why = "found no PostgreSQL `initdb` and `postgres` that run; install \
                       PostgreSQL 14 or newer, such as `brew install postgresql@17` or \
                       `apt install postgresql`";
            assert!(
                std::env::var_os(REQUIRED).is_none(),
                "{REQUIRED} is set and {why}"
            );
            // Past the test harness's capture, so the line shows in a passing run.
            let _ = writeln!(
                std::io::stderr(),
                "NOTE: the Postgres store's tests did not run: {why}"
            );
            return None;
        };
        // A short folder: a socket's path has a limit of about 100 bytes.
        let root = tempfile::Builder::new()
            .prefix("scpg")
            .tempdir()
            .expect("a folder for the test server");
        let data = root.path().join("data");
        let initdb = Command::new(bin.join("initdb"))
            .args([
                "--auth=trust",
                "--username=tests",
                "--no-sync",
                "--encoding=UTF8",
            ])
            .arg("-D")
            .arg(&data)
            .stdout(Stdio::null())
            .output()
            .expect("initdb starts");
        assert!(
            initdb.status.success(),
            "initdb failed: {}",
            String::from_utf8_lossy(&initdb.stderr)
        );
        let socket = root.path().to_path_buf();
        // Only a Unix socket in the run's own folder: no port is taken, and a
        // server of the person's own is never reached. The watcher goes to the
        // background at once and outlives this call.
        let watcher = format!(
            "( \"$1\" -D \"$2\" -k \"$3\" -c listen_addresses= -c fsync=off \
             -c synchronous_commit=off -c full_page_writes=off -c max_connections=300 \
             > \"$3/log\" 2>&1 & server=$!; \
             while kill -0 {parent} 2>/dev/null && kill -0 $server 2>/dev/null; do sleep 0.5; done; \
             kill -INT $server 2>/dev/null; wait $server; rm -rf \"$3\" ) > /dev/null 2>&1 &",
            parent = std::process::id()
        );
        let started = Command::new("sh")
            .args(["-c", &watcher, "watcher"])
            .arg(bin.join("postgres"))
            .arg(&data)
            .arg(&socket)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("the server starts");
        assert!(started.success(), "the server's watcher did not start");
        let server = Server {
            _root: root,
            socket,
        };
        server.wait_until_ready();
        Some(server)
    }

    /// The URL of database `name` on this server.
    pub fn url(&self, name: &str) -> String {
        format!("postgres://tests@{}/{name}", encoded(&self.socket))
    }

    /// The URL every test records into: tests are kept apart by project.
    pub fn shared_url(&self) -> String {
        self.url("postgres")
    }

    /// A connection to database `name`, for a test that looks at the tables.
    pub fn client(&self, name: &str) -> postgres::Client {
        postgres::Client::connect(&self.url(name), postgres::NoTls)
            .expect("connect to the test server")
    }

    /// A new empty database, for a test that needs one of its own.
    pub fn new_database(&self, name: &str) -> String {
        let mut client = self.client("postgres");
        for statement in [
            format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"),
            format!("CREATE DATABASE {name}"),
        ] {
            client.batch_execute(&statement).expect("make a database");
        }
        self.url(name)
    }

    fn wait_until_ready(&self) {
        let started = Instant::now();
        loop {
            if postgres::Client::connect(&self.shared_url(), postgres::NoTls).is_ok() {
                return;
            }
            let log = fs::read_to_string(self.socket.join("log")).unwrap_or_default();
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "the test server did not start: {log}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// A path as the host of a URL: every `/` percent-encoded.
fn encoded(path: &Path) -> String {
    path.display().to_string().replace('/', "%2F")
}

/// The first folder that holds an `initdb` and a `postgres` that run: the
/// one on `PATH`, else an installed version, newest first.
fn postgres_bin() -> Option<PathBuf> {
    let on_path = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    let mut installed: Vec<PathBuf> = INSTALL_GLOBS
        .iter()
        .flat_map(|pattern| expand(pattern))
        .collect();
    installed.sort();
    installed.reverse();
    on_path
        .into_iter()
        .chain(installed)
        .find(|dir| runs(&dir.join("initdb")) && runs(&dir.join("postgres")))
}

fn runs(binary: &Path) -> bool {
    Command::new(binary)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// The folders that match `pattern`, whose one `*` stands for a part of the
/// last folder name but one.
fn expand(pattern: &str) -> Vec<PathBuf> {
    let (parent, rest) = pattern.split_once('*').expect("a pattern with *");
    let (prefix_dir, prefix) = parent.rsplit_once('/').expect("an absolute pattern");
    let Ok(entries) = fs::read_dir(prefix_dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
        .map(|entry| PathBuf::from(format!("{}{rest}", entry.path().display())))
        .filter(|dir| dir.is_dir())
        .collect()
}
