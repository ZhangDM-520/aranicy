//! Stats-socket wire framing tests over a real Unix domain socket.
//!
//! Sockets live under `CARGO_TARGET_TMPDIR` with short pid-scoped names (never
//! `/tmp`, and within Linux's 108-byte `sun_path` limit).

use aranicy_wire::{Sample, MAX_UTIL, SAMPLE_CAP};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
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
fn stats_request_and_response_round_trip_over_unix_socket() {
    let dir = SockDir::new("st");
    let path = dir.sock("t.sock");
    let listener = UnixListener::bind(&path).expect("bind");

    let sample = Sample {
        pid: 77,
        comm: "rustc".into(),
        static_prio: 20,
        wait_freq: 0,
        wake_freq: 3,
        avg_runtime_wall: 2_500_000,
        task_util_est: MAX_UTIL,
        cpu_util_wall: 800,
        runs: 42,
        sleeps: 0,
        kthread: 0,
    };
    let expected = sample.clone();

    let server = std::thread::spawn(move || {
        let (conn, _) = listener.accept().expect("accept");
        conn.set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        let mut reader = BufReader::new(conn.try_clone().expect("clone"));
        let mut line = String::new();
        reader.read_line(&mut line).expect("read request");
        let req: serde_json::Value = serde_json::from_str(&line).expect("parse req");
        assert_eq!(req["req"], "stats");
        assert_eq!(req["args"]["target"], "sched_samples");
        assert_eq!(req["args"]["nr_samples"], SAMPLE_CAP.to_string());

        let resp = serde_json::json!({
            "errno": 0,
            "args": {
                "resp": {
                    "samples": [sample],
                    "truncated": 0
                }
            }
        });
        let mut writer = conn;
        writeln!(writer, "{resp}").expect("write response");
    });

    let mut client = UnixStream::connect(&path).expect("connect");
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let req = format!(
        r#"{{"req":"stats","args":{{"target":"sched_samples","nr_samples":"{SAMPLE_CAP}"}}}}"#
    );
    writeln!(client, "{req}").expect("write request");

    let mut reader = BufReader::new(client);
    let mut line = String::new();
    reader.read_line(&mut line).expect("read response");
    server.join().expect("server thread");

    let resp: serde_json::Value = serde_json::from_str(&line).expect("parse response");
    assert_eq!(resp["errno"], 0);
    let rows: Vec<Sample> =
        serde_json::from_value(resp["args"]["resp"]["samples"].clone()).expect("decode samples");
    assert_eq!(rows, vec![expected]);
}
