//! Direct eBPF `sched_process_exec` event stream for `aranicy`.
//!
//! Embeds the CO-RE BPF object built by `build.rs` and exposes a blocking/poll
//! ring-buffer reader that does not allocate per event on the hot path.

use std::ffi::OsStr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result};
use libbpf_rs::{Link, MapCore, Object, ObjectBuilder, RingBuffer, RingBufferBuilder};

static BPF_OBJ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/exec.bpf.o"));

const EXEC_MAP_NAME: &str = "exec_events";
const EVENT_WIRE_LEN: usize = 8 + COMM_LEN;
const QUEUE_CAP: usize = 4096;

/// Kernel `TASK_COMM_LEN`.
pub const COMM_LEN: usize = 16;

/// Decoded exec event emitted by `bpf/exec.bpf.c`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecEvent {
    pub pid: u32,
    comm: [u8; COMM_LEN],
    comm_len: u8,
}

impl ExecEvent {
    /// Construct an event from raw parts (used by tests and decoding).
    pub fn new(pid: u32, comm_bytes: &[u8]) -> Self {
        let mut comm = [0u8; COMM_LEN];
        let comm_len = comm_bytes.len().min(COMM_LEN);
        comm[..comm_len].copy_from_slice(&comm_bytes[..comm_len]);
        Self {
            pid,
            comm,
            comm_len: comm_len as u8,
        }
    }

    /// Decode a raw ring-buffer record emitted by `bpf/exec.bpf.c`.
    pub fn decode(data: &[u8]) -> Option<Self> {
        if data.len() < EVENT_WIRE_LEN {
            return None;
        }
        let pid = u32::from_ne_bytes(data[0..4].try_into().ok()?);
        let comm_len = (data[4] as usize).min(COMM_LEN);
        let mut comm = [0u8; COMM_LEN];
        comm.copy_from_slice(&data[8..8 + COMM_LEN]);
        Some(Self {
            pid,
            comm,
            comm_len: comm_len as u8,
        })
    }

    /// Kernel `comm` bytes for the exec'd task.
    pub fn comm(&self) -> &[u8] {
        &self.comm[..self.comm_len as usize]
    }
}

/// Cloneable shutdown handle for [`ExecStream`].
#[derive(Clone)]
pub struct ExecWaker {
    stop: Arc<AtomicBool>,
}

impl ExecWaker {
    /// Signal [`ExecStream::poll_events`] to return `Ok(false)` on its next wake.
    pub fn wake(&self) {
        self.stop.store(true, Ordering::Release);
    }
}

/// Owns the attached `tp_btf/sched_process_exec` program and ring buffer.
///
/// Field order is load-bearing: `ringbuf` holds the map fd and MUST drop
/// before `_obj`; `links` detach the tracepoint before `_obj` unloads.
pub struct ExecStream {
    ringbuf: RingBuffer<'static>,
    #[expect(dead_code, reason = "links detach on drop: held for lifetime")]
    links: Vec<Link>,
    _obj: Object,
    events: Arc<Mutex<Vec<ExecEvent>>>,
    dropped: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

impl ExecStream {
    /// Load and attach the embedded exec tracepoint program (requires `CAP_BPF`).
    pub fn attach() -> Result<Self> {
        let mut builder = ObjectBuilder::default();
        let open = builder
            .open_memory(BPF_OBJ)
            .context("failed to open embedded exec BPF object")?;
        let obj = open.load().context("failed to load exec BPF object")?;

        let mut links = Vec::new();
        for prog in obj.progs_mut() {
            let name = prog.name().to_string_lossy().into_owned();
            let link = prog
                .attach()
                .with_context(|| format!("failed to attach BPF program {name}"))?;
            links.push(link);
        }
        if links.is_empty() {
            anyhow::bail!("embedded exec BPF object contains no programs");
        }

        let events = Arc::new(Mutex::new(Vec::with_capacity(256)));
        let dropped = Arc::new(AtomicU64::new(0));
        let q = Arc::clone(&events);
        let drop_cnt = Arc::clone(&dropped);

        let exec_map = obj
            .maps()
            .find(|m| m.name() == OsStr::new(EXEC_MAP_NAME))
            .context("embedded exec BPF object has no map named exec_events")?;

        let mut rb_builder = RingBufferBuilder::new();
        rb_builder
            .add(&exec_map, move |data: &[u8]| {
                let Some(ev) = ExecEvent::decode(data) else {
                    return 0;
                };
                let mut buf = q.lock().unwrap_or_else(PoisonError::into_inner);
                if buf.len() >= QUEUE_CAP {
                    drop_cnt.fetch_add(1, Ordering::Relaxed);
                } else {
                    buf.push(ev);
                }
                0
            })
            .context("failed to register exec ring buffer")?;
        let ringbuf = rb_builder
            .build()
            .context("failed to build exec ring buffer")?;

        Ok(Self {
            ringbuf,
            links,
            _obj: obj,
            events,
            dropped,
            stop: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Return a `Send + Sync` handle that can wake [`Self::poll_events`].
    pub fn waker(&self) -> ExecWaker {
        ExecWaker {
            stop: Arc::clone(&self.stop),
        }
    }

    /// Block up to `timeout` waiting for exec events, invoking `on_event` for
    /// each decoded record. Returns `Ok(false)` once [`Self::wake`] is called.
    ///
    /// Reuses the pre-allocated event buffer, so the steady-state hot path
    /// performs no heap allocation.
    pub fn poll_events<F>(&self, timeout: Duration, mut on_event: F) -> Result<bool>
    where
        F: FnMut(ExecEvent),
    {
        if self.stop.load(Ordering::Acquire) {
            return Ok(false);
        }
        self.ringbuf
            .poll(timeout)
            .context("exec ring buffer poll failed")?;
        if self.stop.load(Ordering::Acquire) {
            return Ok(false);
        }
        let mut buf = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        for ev in buf.drain(..) {
            on_event(ev);
        }
        Ok(true)
    }

    /// Signal [`Self::poll_events`] to return `Ok(false)` on its next wake.
    pub fn wake(&self) {
        self.stop.store(true, Ordering::Release);
    }

    /// Events dropped because the local drain buffer reached `QUEUE_CAP`.
    pub fn dropped_events(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_valid_record() {
        let mut raw = [0u8; EVENT_WIRE_LEN];
        raw[0..4].copy_from_slice(&4242u32.to_ne_bytes());
        raw[4] = 5;
        raw[8..13].copy_from_slice(b"cargo");
        let ev = ExecEvent::decode(&raw).expect("valid record");
        assert_eq!(ev.pid, 4242);
        assert_eq!(ev.comm(), b"cargo");
    }

    #[test]
    fn decode_clamps_comm_len_and_rejects_short_records() {
        assert!(ExecEvent::decode(&[0u8; EVENT_WIRE_LEN - 1]).is_none());

        let mut raw = [0u8; EVENT_WIRE_LEN];
        raw[0..4].copy_from_slice(&7u32.to_ne_bytes());
        raw[4] = 255;
        raw[8..8 + COMM_LEN].fill(b'a');
        let ev = ExecEvent::decode(&raw).expect("clamped record");
        assert_eq!(ev.pid, 7);
        assert_eq!(ev.comm().len(), COMM_LEN);
        assert_eq!(ev.comm(), &[b'a'; COMM_LEN]);
    }
}
