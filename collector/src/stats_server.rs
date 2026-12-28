//! `scx_stats` server exposing the bias engine's sample rows.
//!
//! The wire contract is the one aranicy already speaks (and sched_ext tools
//! like `scxtop` understand): request `{"req":"stats","args":{"target":
//! "sched_samples","nr_samples":"N"}}`, response
//! `{"errno":0,"args":{"resp":{"samples":[...]}}}`.
//!
//! Using the `scx_stats` crate is deliberate: the collector package is
//! GPL-2.0-only, so the protocol implementation stays byte-identical to the
//! sched_ext ecosystem instead of being reimplemented.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use scx_stats::prelude::*;
use scx_stats_derive::{Stats, stat_doc};
use serde::{Deserialize, Serialize};

use crate::agg::Sample;

/// One per-task row on the `scx_stats` wire. A thin adapter: the sample
/// contract (fields, units, scales) is [`aranicy_wire::Sample`], and this
/// struct exists only because the `Stats` derive must live in the GPL crate.
#[stat_doc]
#[derive(Clone, Debug, Default, Serialize, Deserialize, Stats)]
pub struct SchedSample {
    #[stat(desc = "Process ID")]
    pub pid: i64,
    #[stat(desc = "Task name (kernel comm)")]
    pub comm: String,
    #[stat(desc = "Static priority: nice + 20")]
    pub static_prio: u64,
    #[stat(desc = "Sleeps per second (EWMA; 0 is a real zero)")]
    pub wait_freq: u64,
    #[stat(desc = "Wakes issued per second (EWMA; 0 is a real zero)")]
    pub wake_freq: u64,
    #[stat(desc = "Mean nanoseconds per schedule")]
    pub avg_runtime_wall: u64,
    #[stat(desc = "Demand: running + runnable duty, 0..1024 (1024 == one CPU)")]
    pub task_util_est: u64,
    #[stat(desc = "Delivered: running duty, same 0..1024 scale")]
    pub cpu_util_wall: u64,
    #[stat(desc = "Schedules taken in this window (a count, not a rate)")]
    pub runs: u32,
    #[stat(desc = "Sleeps entered in this window (a count, not a rate)")]
    pub sleeps: u32,
    /// The row belongs to a KERNEL thread (`PF_KTHREAD`): the daemon must
    /// never bias one. Additive and defaulted, so a client that predates the
    /// field still parses the payload.
    #[serde(default)]
    #[stat(desc = "Kernel thread (PF_KTHREAD): never bias")]
    pub kthread: u64,
}

impl From<Sample> for SchedSample {
    fn from(s: Sample) -> Self {
        Self {
            pid: s.pid,
            comm: s.comm,
            static_prio: s.static_prio,
            wait_freq: s.wait_freq,
            wake_freq: s.wake_freq,
            avg_runtime_wall: s.avg_runtime_wall,
            task_util_est: s.task_util_est,
            cpu_util_wall: s.cpu_util_wall,
            runs: s.runs,
            sleeps: s.sleeps,
            kthread: s.kthread,
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Debug, Default, Serialize, Deserialize, Stats)]
pub struct SchedSamples {
    pub samples: Vec<SchedSample>,
    /// Rows the observation budget dropped (aggregation cut + this request's
    /// `nr_samples`). Additive and defaulted so an old client still parses.
    #[serde(default)]
    pub truncated: u32,
}

#[derive(Serialize)]
struct SchedSamplesRef<'a> {
    samples: &'a [Sample],
    truncated: u32,
}

/// The latest window shared between the drain thread and the stats server.
#[derive(Clone, Debug, Default)]
pub struct Window {
    /// Already ordered and cut to the collector's sample cap.
    pub rows: Vec<Sample>,
    /// Rows `Aggregator::order` dropped while producing `rows`.
    pub truncated: u32,
}

/// Shared latest-window rows, refreshed by the drain thread.
pub type SharedRows = Arc<Mutex<Window>>;

/// Requested `nr_samples`, clamped to `[1, cap]`; defaults to `cap`.
fn requested_cap(args: &std::collections::BTreeMap<String, String>, cap: usize) -> usize {
    args.get("nr_samples")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(cap)
        .clamp(1, cap)
}

/// Launch the stats server on `path` and return it (keep it alive).
/// Updates `last_request_ns` (CLOCK_MONOTONIC ns) on each `sched_samples`
/// request so the drain loop can stay idle when no client is polling.
pub fn serve(
    path: &Path,
    rows: SharedRows,
    cap: usize,
    last_request_ns: Arc<AtomicU64>,
) -> Result<StatsServer<(), ()>> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("failed to create socket dir {}", dir.display()))?;
    }
    let data = StatsServerData::<(), ()>::new()
        .add_meta(SchedSample::meta())
        .add_stats(
            "sched_samples",
            Box::new(move |args, _chan| {
                last_request_ns.store(crate::now_ns(), Ordering::Release);
                let cap = requested_cap(args, cap);
                let window = rows.lock().unwrap_or_else(|e| e.into_inner());
                let served = cap.min(window.rows.len());
                // Both cuts are part of the same budget: rows dropped by the
                // aggregation step plus rows this request's `nr_samples` cut.
                let truncated = window
                    .truncated
                    .saturating_add(u32::try_from(window.rows.len() - served).unwrap_or(u32::MAX));
                // `scx_stats` 1.1.4 forces `StatsReader -> Result<Value>` and
                // stores `StatsResponse::args` as `BTreeMap<String, Value>`, so
                // the `Value` tree itself cannot be removed without replacing
                // `scx_stats`. Serializing `&window.rows[..served]` directly
                // drops the intermediate `Vec<SchedSample>` allocation and
                // per-row `comm` clone.
                Ok(serde_json::to_value(SchedSamplesRef {
                    samples: &window.rows[..served],
                    truncated,
                })?)
            }),
        );

    StatsServer::new(data)
        .set_path(path)
        .launch()
        .with_context(|| format!("failed to serve stats on {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requested_cap_parses_and_clamps() {
        use std::collections::BTreeMap;
        let mut args = BTreeMap::new();
        args.insert("target".to_string(), "sched_samples".to_string());
        assert_eq!(requested_cap(&args, 512), 512);

        args.insert("nr_samples".to_string(), "200".to_string());
        assert_eq!(requested_cap(&args, 512), 200);

        args.insert("nr_samples".to_string(), "99999".to_string());
        assert_eq!(requested_cap(&args, 512), 512, "never above the cap");

        args.insert("nr_samples".to_string(), "junk".to_string());
        assert_eq!(requested_cap(&args, 512), 512);
    }

    #[test]
    fn wire_row_keeps_the_contract_fields() {
        let s = Sample {
            pid: 42,
            comm: "build".into(),
            static_prio: 23,
            wait_freq: 10,
            wake_freq: 4,
            avg_runtime_wall: 1_000_000,
            task_util_est: 1024,
            cpu_util_wall: 700,
            runs: 118,
            sleeps: 4,
            kthread: 0,
        };
        let w = SchedSample::from(s);
        assert_eq!(w.pid, 42);
        assert_eq!(w.static_prio, 23);
        assert_eq!(w.task_util_est, 1024);
        assert_eq!(w.cpu_util_wall, 700);
        assert_eq!(w.runs, 118, "per-window count reaches the wire");
        assert_eq!(w.sleeps, 4, "per-window count reaches the wire");
    }

    #[test]
    fn meta_describes_the_additive_count_fields() {
        // The `#[stat(desc = ...)]` attributes are the wire metadata a client
        // documents itself from: the counts must not appear as bare columns.
        let meta = SchedSample::meta();
        for field in ["runs", "sleeps", "wait_freq", "avg_runtime_wall"] {
            let f = meta
                .fields
                .get(field)
                .unwrap_or_else(|| panic!("{field} missing from stats meta"));
            assert!(
                f.attrs.desc.as_deref().is_some_and(|d| !d.is_empty()),
                "{field} has no description"
            );
        }
        assert!(
            meta.fields["runs"]
                .attrs
                .desc
                .as_deref()
                .unwrap()
                .contains("not a rate"),
            "a count must say so (it is not a per-second rate)"
        );
    }

    #[test]
    fn truncated_field_serializes_and_old_payloads_default_to_zero() {
        let payload = SchedSamples {
            samples: Vec::new(),
            truncated: 7,
        };
        let json = payload.to_json().expect("serialize");
        assert_eq!(json["truncated"], 7);

        let old: SchedSamples =
            serde_json::from_str(r#"{"samples":[]}"#).expect("old payload still parses");
        assert_eq!(old.truncated, 0);
    }

    #[test]
    fn borrowed_view_matches_owned_json() {
        let rows = vec![Sample {
            pid: 42,
            comm: "build".into(),
            static_prio: 23,
            wait_freq: 10,
            wake_freq: 4,
            avg_runtime_wall: 1_000_000,
            task_util_est: 1024,
            cpu_util_wall: 700,
            runs: 118,
            sleeps: 4,
            kthread: 1,
        }];
        let owned = SchedSamples {
            samples: rows.iter().cloned().map(SchedSample::from).collect(),
            truncated: 3,
        }
        .to_json()
        .expect("owned json");
        let borrowed = serde_json::to_value(SchedSamplesRef {
            samples: &rows,
            truncated: 3,
        })
        .expect("borrowed json");
        assert_eq!(borrowed, owned);
    }

    #[test]
    fn serve_updates_last_request_ns_on_sched_samples() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixStream;

        let path = std::env::temp_dir().join(format!(
            "aranicy-collector-test-{}.sock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let rows = Arc::new(Mutex::new(Window::default()));
        let last_req = Arc::new(AtomicU64::new(0));
        let _server = serve(&path, rows, 16, Arc::clone(&last_req)).expect("serve");

        let mut stream = UnixStream::connect(&path).expect("connect");
        stream
            .write_all(
                b"{\"req\":\"stats\",\"args\":{\"target\":\"sched_samples\",\"nr_samples\":\"4\"}}\n",
            )
            .expect("write");
        let mut resp = String::new();
        BufReader::new(&stream)
            .read_line(&mut resp)
            .expect("read");
        assert!(resp.contains("\"errno\":0"), "unexpected response: {resp}");
        assert!(
            last_req.load(Ordering::Acquire) > 0,
            "last_request_ns was not updated by sched_samples request"
        );
        let _ = std::fs::remove_file(&path);
    }
}
