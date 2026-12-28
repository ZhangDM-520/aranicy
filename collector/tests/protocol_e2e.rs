//! Unprivileged protocol and CLI checks for `aranicy-collectord`.
//!
//! No root or BPF attachment is required: these tests verify the collector's
//! CLI contract and the shared `aranicy-wire` sample JSON-line transport over
//! a pid-scoped Unix domain socket under `CARGO_TARGET_TMPDIR`.

use aranicy_wire::Sample;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static SEQ: AtomicU64 = AtomicU64::new(0);

struct SockDir(PathBuf);

impl SockDir {
    fn new(tag: &str) -> Self {
        let base = std::env::var_os("CARGO_TARGET_TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("target")
                    .join("test-tmp")
            });
        let dir = base.join(format!(
            "{tag}{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("create socket dir");
        Self(dir)
    }

    fn sock(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for SockDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn help_lists_run_and_probe_subcommands() {
    let out = Command::new(env!("CARGO_BIN_EXE_aranicy-collectord"))
        .arg("--help")
        .output()
        .expect("run aranicy-collectord --help");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "stdout={stdout:?}");
    assert!(stdout.contains("run"), "expected run subcommand: {stdout}");
    assert!(
        stdout.contains("probe"),
        "expected probe subcommand: {stdout}"
    );
}

#[test]
fn run_help_documents_socket_and_cadence_flags() {
    let out = Command::new(env!("CARGO_BIN_EXE_aranicy-collectord"))
        .args(["run", "--help"])
        .output()
        .expect("run aranicy-collectord run --help");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "stdout={stdout:?}");
    for flag in ["--socket", "--cadence-ms", "--sample-cap"] {
        assert!(stdout.contains(flag), "missing {flag} in: {stdout}");
    }
    assert!(
        !stdout.contains("--events-socket"),
        "unexpected --events-socket in: {stdout}"
    );
}

#[test]
fn wire_sample_json_line_round_trips_over_unix_socket() {
    let dir = SockDir::new("cs");
    let path = dir.sock("s.sock");
    let listener = UnixListener::bind(&path).expect("bind");

    let sample = Sample {
        pid: 9001,
        comm: "kworker/0:1".into(),
        kthread: 1,
        runs: 10,
        sleeps: 10,
        ..Sample::default()
    };
    let expected = sample.clone();

    let server = std::thread::spawn(move || {
        let (mut conn, _) = listener.accept().expect("accept");
        let mut line = serde_json::to_string(&sample).expect("serialize sample");
        line.push('\n');
        conn.write_all(line.as_bytes()).expect("write sample line");
    });

    let client = UnixStream::connect(&path).expect("connect");
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let mut line = String::new();
    BufReader::new(client).read_line(&mut line).expect("read");
    server.join().expect("server thread");

    let decoded: Sample = serde_json::from_str(&line).expect("deserialize sample");
    assert!(decoded.is_kernel_thread());
    assert_eq!(decoded, expected);
}
