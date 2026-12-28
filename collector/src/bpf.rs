//! BPF loader for the per-task accounting program.
//!
//! The object is embedded at compile time (`include_bytes!`) and opened from
//! memory, so the packaged daemon needs no sidecar files. Field order in
//! [`StatsCollector`] keeps `links` ahead of `obj` so tracepoints detach before
//! the object unloads.

use std::ffi::OsStr;

use anyhow::{Context, Result};
use libbpf_rs::{ErrorKind, Link, MapCore, MapFlags, Object, ObjectBuilder};

use crate::agg::{RawAcc, Snapshot, parse_raw};

static BPF_OBJ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/collector.bpf.o"));

const MAP_NAME: &str = "tasks";
/// Batch size for `lookup_batch`; larger than any expected table, small
/// enough to keep one batch under the kernel's element cap.
const SNAPSHOT_BATCH: u32 = 1024;
const EXPECTED_PROGS: usize = 5;

fn decode_entry(key: &[u8], value: &[u8]) -> Option<(u32, RawAcc)> {
    let pid_bytes = <[u8; 4]>::try_from(key).ok()?;
    Some((u32::from_ne_bytes(pid_bytes), parse_raw(value)?))
}

pub struct StatsCollector {
    /// Kept alive for the object's lifetime: dropping a link detaches the
    /// program (and, for `tp_btf`, is the only detach path).
    #[expect(dead_code, reason = "links detach on drop: held for lifetime")]
    links: Vec<Link>,
    obj: Object,
}

impl StatsCollector {
    /// Load and attach every accounting program in the object (switch, tick,
    /// exec reset, fork cleanup, waking).
    pub fn attach() -> Result<Self> {
        let mut builder = ObjectBuilder::default();
        let open = builder
            .open_memory(BPF_OBJ)
            .context("failed to open embedded collector BPF object")?;
        let obj = open.load().context("failed to load collector BPF object")?;

        let mut links = Vec::new();
        for prog in obj.progs_mut() {
            let name = prog.name().to_string_lossy().into_owned();
            let link = prog
                .attach()
                .with_context(|| format!("failed to attach BPF program {name}"))?;
            links.push(link);
        }
        if links.len() != EXPECTED_PROGS {
            anyhow::bail!(
                "embedded object attached {} programs, expected {EXPECTED_PROGS}",
                links.len()
            );
        }

        Ok(Self { links, obj })
    }

    /// Drain the whole per-task map. Cheap enough at the 2 s default cadence
    /// the bias engine uses; the map is capped at 16 384 tasks.
    pub fn snapshot(&self) -> Result<Snapshot> {
        let map = self
            .obj
            .maps()
            .find(|m| m.name() == OsStr::new(MAP_NAME))
            .context(format!("embedded object has no map named {MAP_NAME}"))?;

        let mut out = Snapshot::new();
        // Batch reads: a key-at-a-time drain costs two bpf() calls per task
        // (~32k for a full 16k table) every cadence. Fall back to the per-key
        // path if the kernel rejects batching.
        match map.lookup_batch(SNAPSHOT_BATCH, MapFlags::ANY, MapFlags::ANY) {
            Ok(batch) => {
                for (key, value) in batch {
                    if let Some((pid, acc)) = decode_entry(&key, &value) {
                        out.insert(pid, acc);
                    }
                }
                return Ok(out);
            }
            Err(e) => {
                tracing::debug!(error = %e, "batch map read unavailable; using lookup loop");
            }
        }
        for key in map.keys() {
            let Some(value) = map
                .lookup(&key, MapFlags::ANY)
                .context("failed to read task accumulator")?
            else {
                continue; // task exited between key iteration and lookup
            };
            if let Some((pid, acc)) = decode_entry(&key, &value) {
                out.insert(pid, acc);
            }
        }
        Ok(out)
    }

    /// Delete stale PIDs from the per-task `LRU_HASH` map so dead storm
    /// entries stop pinning drain CPU and RSS. Returns the PIDs confirmed
    /// deleted (or already `ENOENT`). Uses `delete_batch` when available,
    /// keeping batching enabled across `ENOENT` chunks and disabling it only
    /// on unsupported/invalid errors.
    pub fn delete_pids(&mut self, pids: &[u32]) -> Vec<u32> {
        if pids.is_empty() {
            return Vec::new();
        }
        let Some(map) = self.obj.maps().find(|m| m.name() == OsStr::new(MAP_NAME)) else {
            tracing::warn!(map = MAP_NAME, "embedded object missing task map");
            return Vec::new();
        };

        let mut deleted = Vec::with_capacity(pids.len());
        let mut batch_ok = true;
        let mut key_buf = Vec::with_capacity(SNAPSHOT_BATCH as usize * size_of::<u32>());
        for chunk in pids.chunks(SNAPSHOT_BATCH as usize) {
            if batch_ok {
                key_buf.clear();
                for pid in chunk {
                    key_buf.extend_from_slice(&pid.to_ne_bytes());
                }
                match map.delete_batch(&key_buf, chunk.len() as u32, MapFlags::ANY, MapFlags::ANY) {
                    Ok(()) => {
                        deleted.extend_from_slice(chunk);
                        continue;
                    }
                    Err(e) if e.kind() == ErrorKind::NotFound => {
                        tracing::debug!(error = %e, "batch delete hit ENOENT; retrying chunk per key");
                    }
                    Err(e) if matches!(e.kind(), ErrorKind::Unsupported | ErrorKind::InvalidInput) => {
                        tracing::debug!(error = %e, "batch map delete unavailable; using delete loop");
                        batch_ok = false;
                    }
                    Err(e) => {
                        tracing::debug!(error = %e, "batch map delete failed; retrying chunk per key");
                    }
                }
            }
            for pid in chunk {
                match map.delete(&pid.to_ne_bytes()) {
                    Ok(()) => deleted.push(*pid),
                    Err(e) if e.kind() == ErrorKind::NotFound => deleted.push(*pid),
                    Err(e) => {
                        tracing::debug!(error = %e, pid, "failed to delete stale PID from BPF map");
                    }
                }
            }
        }
        deleted
    }
}
