//! aranicy-collectord — scheduler-agnostic per-task statistics collector.
//!
//! Stats-only BPF collector that publishes the per-task sample stream over
//! the `scx_stats` protocol for dynamic nice bias, so bias learning does not
//! depend on a particular sched_ext scheduler (or on one being loaded at all).

mod agg;
mod bpf;
mod stats_server;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;

use agg::Aggregator;
use bpf::StatsCollector;

/// Default socket location, matching the systemd unit's RuntimeDirectory.
pub const DEFAULT_SOCKET: &str = "/run/aranicy/collector-stats.sock";
pub const DEFAULT_CADENCE_MS: u64 = 2000;
/// One observation budget for both sides: the wire crate owns the number.
pub const DEFAULT_SAMPLE_CAP: usize = aranicy_wire::SAMPLE_CAP;

#[derive(Parser, Debug)]
#[command(name = "aranicy-collectord", version, about)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Serve per-task samples on a UNIX socket until terminated.
    Run {
        /// UNIX socket path (scx_stats protocol).
        #[arg(long, default_value = DEFAULT_SOCKET)]
        socket: PathBuf,
        /// Drain cadence in milliseconds.
        #[arg(long, default_value_t = DEFAULT_CADENCE_MS)]
        cadence_ms: u64,
        /// Maximum rows returned per request.
        #[arg(long, default_value_t = DEFAULT_SAMPLE_CAP)]
        sample_cap: usize,
    },
    /// Attach, print rows to stdout, and exit (diagnostics; needs root).
    Probe {
        #[arg(long, default_value_t = 1000)]
        interval_ms: u64,
        #[arg(long, default_value_t = 3)]
        iterations: u64,
        #[arg(long, default_value_t = 8)]
        rows: usize,
    },
}

fn now_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // CLOCK_MONOTONIC is what bpf_ktime_get_ns() reports.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    (ts.tv_sec as u64) * 1_000_000_000 + (ts.tv_nsec as u64)
}

fn init_tracing() {
    let filter = EnvFilter::try_from_env("ARANICY_COLLECTOR_LOG")
        .unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

fn main() -> Result<()> {
    init_tracing();
    match Cli::parse().cmd {
        Cmd::Run {
            socket,
            cadence_ms,
            sample_cap,
        } => run(&socket, cadence_ms.max(50), sample_cap.max(1)),
        Cmd::Probe {
            interval_ms,
            iterations,
            rows,
        } => probe(interval_ms.max(50), iterations.max(1), rows.max(1)),
    }
}

fn run(socket: &std::path::Path, cadence_ms: u64, sample_cap: usize) -> Result<()> {
    // Before ANY thread exists: the mask is inherited, so a SIGTERM goes to
    // `sigwait` instead of hitting a worker and dying with the default
    // action (which would leave the socket behind).
    block_termination_signals();

    let mut collector = StatsCollector::attach().context("attaching collector BPF programs")?;
    let rows = Arc::new(Mutex::new(stats_server::Window::default()));

    let stop = Arc::new(AtomicBool::new(false));
    let last_request_ns = Arc::new(AtomicU64::new(0));
    let idle_limit_ns = cadence_ms.saturating_mul(2).saturating_mul(1_000_000);
    let cadence = Duration::from_millis(cadence_ms);

    // One thread owns the BPF object and refreshes the window on the drain
    // cadence while waking briefly to observe termination promptly. When no
    // client has polled within 2x cadence, enter idle, clear cached rows and
    // reset the aggregator; on cold start or wake from idle, drain promptly.
    let worker = {
        let rows = Arc::clone(&rows);
        let stop = Arc::clone(&stop);
        let last_request_ns = Arc::clone(&last_request_ns);
        std::thread::spawn(move || {
            let mut agg = Aggregator::new();
            let mut gate = DrainGate::new();
            while !stop.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(50));
                let now = now_ns();
                let last_req = last_request_ns.load(Ordering::Acquire);
                match gate.poll(now, last_req, idle_limit_ns, cadence, std::time::Instant::now()) {
                    DrainAction::Wait => continue,
                    DrainAction::EnterIdle => {
                        agg = Aggregator::new();
                        *rows.lock().unwrap_or_else(|e| e.into_inner()) =
                            stats_server::Window::default();
                        continue;
                    }
                    DrainAction::Drain => {}
                }
                let snap = match collector.snapshot() {
                    Ok(s) => s,
                    Err(e) => {
                        tracing::warn!(error = %e, "snapshot failed; keeping the previous window");
                        continue;
                    }
                };
                let out = agg.ingest_window(snap, now);
                if !out.stale.is_empty() {
                    let deleted = collector.delete_pids(&out.stale);
                    if !deleted.is_empty() {
                        agg.confirm_reaped(&deleted);
                    }
                }
                let mut window = out.samples;
                let truncated = Aggregator::order(&mut window, sample_cap);
                *rows.lock().unwrap_or_else(|e| e.into_inner()) = stats_server::Window {
                    rows: window,
                    truncated,
                };
            }
        })
    };

    let _server = stats_server::serve(socket, Arc::clone(&rows), sample_cap, last_request_ns)?;
    tracing::info!(
        socket = %socket.display(),
        cadence_ms,
        "collector serving sched_samples"
    );

    wait_for_termination();
    stop.store(true, Ordering::Release);
    let _ = worker.join();
    Ok(())
}

fn probe(interval_ms: u64, iterations: u64, limit: usize) -> Result<()> {
    let mut collector = StatsCollector::attach()?;
    let mut agg = Aggregator::new();
    for _ in 0..iterations {
        std::thread::sleep(Duration::from_millis(interval_ms));
        let snap = collector.snapshot()?;
        let out = agg.ingest_window(snap, now_ns());
        if !out.stale.is_empty() {
            let deleted = collector.delete_pids(&out.stale);
            if !deleted.is_empty() {
                agg.confirm_reaped(&deleted);
            }
        }
        let mut window = out.samples;
        let _dropped = Aggregator::order(&mut window, limit);
        println!("--- {} rows", window.len());
        for s in &window {
            println!(
                "pid={:<7} comm={:<16} prio={:<3} wait={:<6} wake={:<6} rt={:<12} demand={:<5} deliv={:<5}",
                s.pid, s.comm, s.static_prio, s.wait_freq, s.wake_freq, s.avg_runtime_wall,
                s.task_util_est, s.cpu_util_wall
            );
        }
    }
    Ok(())
}

struct DrainGate {
    idle: bool,
    last_drain: Option<std::time::Instant>,
}

#[derive(Debug, PartialEq, Eq)]
enum DrainAction {
    Wait,
    EnterIdle,
    Drain,
}

impl DrainGate {
    fn new() -> Self {
        Self {
            idle: true,
            last_drain: None,
        }
    }

    fn poll(
        &mut self,
        now_ns: u64,
        last_req_ns: u64,
        idle_limit_ns: u64,
        cadence: Duration,
        instant: std::time::Instant,
    ) -> DrainAction {
        let is_idle = last_req_ns == 0 || now_ns.saturating_sub(last_req_ns) > idle_limit_ns;
        if is_idle {
            if !self.idle {
                self.idle = true;
                self.last_drain = None;
                return DrainAction::EnterIdle;
            }
            return DrainAction::Wait;
        }
        if self.idle {
            self.idle = false;
            self.last_drain = Some(instant);
            return DrainAction::Drain;
        }
        match self.last_drain {
            Some(prev) if instant.saturating_duration_since(prev) < cadence => DrainAction::Wait,
            _ => {
                self.last_drain = Some(instant);
                DrainAction::Drain
            }
        }
    }
}

/// Block SIGTERM/SIGINT for the whole process (inherited by every thread).
fn block_termination_signals() {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
    }
}

/// Block until SIGTERM/SIGINT. Signals are blocked process-wide (see
/// [`block_termination_signals`]) and consumed by this thread only.
fn wait_for_termination() {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::sigaddset(&mut set, libc::SIGINT);
        let mut sig: libc::c_int = 0;
        libc::sigwait(&set, &mut sig);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drain_gate_handles_cold_start_idle_reset_and_wake() {
        let mut gate = DrainGate::new();
        let cadence = Duration::from_secs(2);
        let idle_limit_ns = 4_000_000_000;
        let t0 = std::time::Instant::now();

        // Cold start stays idle until a request timestamp arrives.
        assert_eq!(gate.poll(1_000_000_000, 0, idle_limit_ns, cadence, t0), DrainAction::Wait);

        // First request triggers baseline drain immediately without waiting a cadence.
        assert_eq!(
            gate.poll(1_000_000_000, 1_000_000_000, idle_limit_ns, cadence, t0),
            DrainAction::Drain
        );

        // Within cadence: wait.
        assert_eq!(
            gate.poll(
                1_500_000_000,
                1_000_000_000,
                idle_limit_ns,
                cadence,
                t0 + Duration::from_millis(500)
            ),
            DrainAction::Wait
        );

        // At cadence: drain.
        assert_eq!(
            gate.poll(
                3_000_000_000,
                2_000_000_000,
                idle_limit_ns,
                cadence,
                t0 + Duration::from_secs(2)
            ),
            DrainAction::Drain
        );

        // Past idle limit: transitions into idle once (caller clears rows & resets agg).
        assert_eq!(
            gate.poll(
                7_000_000_000,
                2_000_000_000,
                idle_limit_ns,
                cadence,
                t0 + Duration::from_secs(6)
            ),
            DrainAction::EnterIdle
        );
        assert_eq!(
            gate.poll(
                8_000_000_000,
                2_000_000_000,
                idle_limit_ns,
                cadence,
                t0 + Duration::from_secs(7)
            ),
            DrainAction::Wait
        );

        // Wake from idle triggers an immediate baseline drain.
        assert_eq!(
            gate.poll(
                9_000_000_000,
                9_000_000_000,
                idle_limit_ns,
                cadence,
                t0 + Duration::from_secs(8)
            ),
            DrainAction::Drain
        );
    }
}
