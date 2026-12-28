//! Daemon configuration parsing: structured `config.toml` and legacy
//! `ananicy.conf` (superset of the ananicy-cpp keys).
//!
//! Legacy syntax: `key = value` per line, first `=` splits, both sides trimmed,
//! `#` comments and blank lines skipped. Unknown keys/sections are reported in
//! [`Config::warnings`] (superset) but never fatal.
//!
//! # Reload liveness
//!
//! Every key is classified exactly once in [`CONFIG_KEYS`]: `live` keys are
//! re-read per event/drift scan (or by the reload's own load pass),
//! `reconfigurable` keys reach the running [`crate::bias::BiasEngine`] through
//! `reconfigure`, and `restart-only` keys are captured at startup — the reload
//! reports those by name instead of pretending it applied them.

use std::path::Path;

#[derive(Debug, Clone)]
pub struct Config {
    pub check_freq: u64,
    pub cgroup_load: bool,
    pub type_load: bool,
    pub rule_load: bool,
    pub apply_nice: bool,
    pub apply_latnice: bool,
    pub apply_ionice: bool,
    pub apply_sched: bool,
    pub apply_oom_score_adj: bool,
    pub apply_cgroup: bool,
    pub apply_cpuset: bool,
    pub apply_autogroup: bool,
    pub cgroup_realtime_workaround: bool,
    pub loglevel: String,
    pub log_applied_rule: bool,
    pub x3d_mode: String,
    // Dynamic nice bias (plan.md §4.3) — driven by aranicy-collectord.
    pub bias_enable: bool,
    /// Collector stats socket (`aranicy-collectord`, single fixed source).
    pub bias_collector_socket: String,
    /// Collector exec-event socket.
    pub collector_events_socket: String,
    /// Startup readiness budget for the collector sockets (ms).
    pub collector_wait_ms: u64,
    /// Share-starvation gate: demand floor (0..1024, 1024 == one CPU).
    pub bias_starved_min_demand: u64,
    /// Share-starvation gate: starved when delivered < ratio * demand.
    pub bias_starved_ratio: f64,
    /// Aggregate CPU demand a name must carry across a window before a step
    /// that LOWERS its priority may be taken (0..1024, 1024 == one core).
    /// Shells and one-shot tools stay at 0 however interactive their score
    /// looks; steps that raise priority are never gated.
    pub bias_attack_min_util: u64,
    /// Shadow mode: run the absolute lean classifier alongside the actuated
    /// one, log disagreements only. Default off (observation, never actuation).
    pub bias_shadow: bool,
    /// Lean axis "long burst" threshold, nanoseconds.
    pub bias_lean_stage_min_ns: u64,
    /// Lean axis hop floor, Hz.
    pub bias_lean_hop_hz: u64,
    pub bias_min: i8,
    pub bias_max: i8,
    pub bias_window_s: u64,
    pub bias_deadband_pct: u64,
    pub bias_min_samples: u64,
    pub bias_cadence_ms: u64,
    pub bias_max_entries: usize,
    pub bias_half_life_s: u64,
    pub bias_state_path: String,
    /// `bias_group.<tag> = <regex>` entries: comms matching the regex learn as
    /// one pooled entry named `<tag>`. Raw (tag, regex-source) pairs; compiled
    /// once at startup (invalid regexes are warned and skipped there).
    pub bias_groups: Vec<(String, String)>,
    /// Comm prefixes whose LEARNED bias is never applied (rules still are).
    /// The learned axis is a bet on the workload; betting on init, the journal
    /// or the display manager loses the whole machine. PID 1 is protected
    /// structurally and needs no entry here. Prefix matching exists because
    /// `comm` is capped at 15 bytes (`systemd-journald` arrives as
    /// `systemd-journal`), so the default one entry `systemd` covers the
    /// whole family.
    pub bias_protect: Vec<String>,
    pub warnings: Vec<String>,
}

/// How a config key reacts to `aranicy --reload`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    /// Re-read per event / drift scan, or re-applied by the reload's own
    /// load pass (the `*_load` gates): the swap alone is enough.
    Live,
    /// Applied to the running bias engine by
    /// [`crate::bias::BiasEngine::reconfigure`].
    Reconfigurable,
    /// Captured once at startup (sockets, thread cadence, log filter, engine
    /// lifetime). A reload names these; it cannot apply them.
    RestartOnly,
    /// Accepted for ananicy-cpp compatibility but never read by any code
    /// path; warned at load so it stops being a silent no-op.
    AcceptedOnly,
}

/// One row of the key table (see [`CONFIG_KEYS`]).
#[derive(Debug, Clone, Copy)]
pub struct KeySpec {
    /// Canonical spelling; `bias_group.*` stands for every tag.
    pub key: &'static str,
    /// How a reload treats it.
    pub liveness: Liveness,
    /// Whether two configs differ for this key.
    differs: fn(&Config, &Config) -> bool,
}

impl KeySpec {
    /// True when `old` and `new` disagree on this key's value.
    pub fn differs(&self, old: &Config, new: &Config) -> bool {
        (self.differs)(old, new)
    }
}

/// Generates the per-key differ (so the table owns both the name and the
/// field) plus [`CONFIG_KEYS`]. Adding a config field without a row here is
/// what the `every_config_field_has_one_row` test catches.
macro_rules! config_key_table {
    ($($key:literal => $live:ident . $field:ident;)*) => {
        mod key_diff {
            use super::Config;
            $(
                pub(super) fn $field(old: &Config, new: &Config) -> bool {
                    old.$field != new.$field
                }
            )*
        }

        /// Single source of truth for reload liveness: one row per key, no
        /// second hand-written list. `warnings` is parser output, not a key.
        pub const CONFIG_KEYS: &[KeySpec] = &[
            $(KeySpec {
                key: $key,
                liveness: Liveness::$live,
                differs: key_diff::$field,
            }),*
        ];
    };
}

config_key_table! {
    // Live: re-read per event / drift scan or by the reload's load pass.
    "check_freq" => Live . check_freq;
    "cgroup_load" => Live . cgroup_load;
    "type_load" => Live . type_load;
    "rule_load" => Live . rule_load;
    "apply_nice" => Live . apply_nice;
    "apply_latnice" => Live . apply_latnice;
    "apply_ionice" => Live . apply_ionice; // alias: apply_ioclass
    "apply_sched" => Live . apply_sched;
    "apply_oom_score_adj" => Live . apply_oom_score_adj;
    "apply_cgroup" => Live . apply_cgroup;
    "apply_cpuset" => Live . apply_cpuset;
    "apply_autogroup" => Live . apply_autogroup;
    "cgroup_realtime_workaround" => Live . cgroup_realtime_workaround; // apply options
    "log_applied_rule" => Live . log_applied_rule;
    // Reconfigurable: BiasEngine::reconfigure (no restart needed).
    "bias_min" => Reconfigurable . bias_min;
    "bias_max" => Reconfigurable . bias_max;
    "bias_window_s" => Reconfigurable . bias_window_s;
    "bias_deadband_pct" => Reconfigurable . bias_deadband_pct;
    "bias_min_samples" => Reconfigurable . bias_min_samples;
    "bias_max_entries" => Reconfigurable . bias_max_entries;
    "bias_half_life_s" => Reconfigurable . bias_half_life_s;
    "bias_starved_min_demand" => Reconfigurable . bias_starved_min_demand;
    "bias_starved_ratio" => Reconfigurable . bias_starved_ratio;
    "bias_attack_min_util" => Reconfigurable . bias_attack_min_util;
    // Shadow mode and its two axes are observation knobs: the flip may be
    // toggled and the boundary tuned on a reload, without touching history.
    "bias_shadow" => Reconfigurable . bias_shadow;
    "bias_lean_stage_min_ns" => Reconfigurable . bias_lean_stage_min_ns;
    "bias_lean_hop_hz" => Reconfigurable . bias_lean_hop_hz;
    // Changing a family re-keys the history (the tag IS the history key).
    "bias_group.*" => Reconfigurable . bias_groups;
    // Read by `decision::plan` from the per-event config snapshot.
    "bias_protect" => Live . bias_protect;
    // Restart-only: captured at startup, named by the reload.
    "bias_enable" => RestartOnly . bias_enable;
    "bias_cadence_ms" => RestartOnly . bias_cadence_ms;
    "bias_state_path" => RestartOnly . bias_state_path;
    "bias_collector_socket" => RestartOnly . bias_collector_socket;
    "collector_events_socket" => RestartOnly . collector_events_socket;
    "collector_wait_ms" => RestartOnly . collector_wait_ms;
    "loglevel" => RestartOnly . loglevel;
    // Accepted for compatibility, applied by nothing (warned at load).
    "x3d_mode" => AcceptedOnly . x3d_mode;
}

/// Comm prefixes the learned bias never touches unless the operator says
/// otherwise: init's own services and the pieces that keep a session
/// reachable. Rules can still target them — this gates the learned axis only.
/// `comm` is capped at 15 bytes, hence the prefix rule and the short entries.
pub const DEFAULT_BIAS_PROTECT: &[&str] = &[
    "systemd",
    "aranicy",
    "dbus-broker",
    "dbus-daemon",
    "sshd",
    "gdm",
    "sddm",
    "polkitd",
    "elogind",
];

impl Default for Config {
    fn default() -> Self {
        Self {
            check_freq: 60,
            cgroup_load: true,
            type_load: true,
            rule_load: true,
            apply_nice: true,
            apply_latnice: true,
            apply_ionice: true,
            apply_sched: true,
            apply_oom_score_adj: true,
            apply_cgroup: true,
            apply_cpuset: true,
            apply_autogroup: true,
            cgroup_realtime_workaround: true,
            loglevel: "info".into(),
            log_applied_rule: false,
            x3d_mode: "auto".into(),
            bias_enable: true,
            bias_collector_socket: "/run/aranicy/collector-stats.sock".into(),
            collector_events_socket: "/run/aranicy/collector-events.sock".into(),
            collector_wait_ms: 5000,
            bias_starved_min_demand: 64,
            bias_starved_ratio: 0.5,
            bias_attack_min_util: 512,
            bias_shadow: false,
            bias_lean_stage_min_ns: crate::classify::STAGE_MIN_NS,
            bias_lean_hop_hz: crate::classify::HOP_MIN_HZ,
            bias_min: -1,
            bias_max: 3,
            bias_window_s: 60,
            bias_deadband_pct: 15,
            bias_min_samples: 30,
            bias_cadence_ms: 2000,
            bias_max_entries: 4096,
            bias_half_life_s: 1800,
            bias_state_path: "/var/lib/aranicy/bias-state".into(),
            bias_groups: Vec::new(),
            bias_protect: DEFAULT_BIAS_PROTECT
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            warnings: Vec::new(),
        }
    }
}

impl Config {
    /// Parse legacy `ananicy.conf` text. Malformed lines are warnings, not errors (parity).
    pub fn parse(text: &str) -> Self {
        Self::parse_legacy(text)
    }

    /// Parse legacy `ananicy.conf` text (`key = value` per line).
    pub fn parse_legacy(text: &str) -> Self {
        let mut cfg = Self::default();
        for (idx, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                cfg.warnings.push(format!("line {}: no '=' in {line:?}", idx + 1));
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            let bad = |cfg: &mut Self, what: &str| {
                cfg.warnings.push(format!("line {}: invalid {what} value {value:?}", idx + 1));
            };
            match key {
                "check_freq" => match value.parse::<u64>() {
                    Ok(v) => cfg.check_freq = v,
                    Err(_) => bad(&mut cfg, "check_freq (u64 seconds)"),
                },
                "cgroup_load" => set_bool(value, &mut cfg.cgroup_load, idx, &mut cfg.warnings),
                "type_load" => set_bool(value, &mut cfg.type_load, idx, &mut cfg.warnings),
                "rule_load" => set_bool(value, &mut cfg.rule_load, idx, &mut cfg.warnings),
                "apply_nice" => set_bool(value, &mut cfg.apply_nice, idx, &mut cfg.warnings),
                "apply_latnice" => set_bool(value, &mut cfg.apply_latnice, idx, &mut cfg.warnings),
                "apply_ionice" | "apply_ioclass" => {
                    set_bool(value, &mut cfg.apply_ionice, idx, &mut cfg.warnings)
                }
                "apply_sched" => set_bool(value, &mut cfg.apply_sched, idx, &mut cfg.warnings),
                "apply_oom_score_adj" => set_bool(value, &mut cfg.apply_oom_score_adj, idx, &mut cfg.warnings),
                "apply_cgroup" => set_bool(value, &mut cfg.apply_cgroup, idx, &mut cfg.warnings),
                "apply_cpuset" => set_bool(value, &mut cfg.apply_cpuset, idx, &mut cfg.warnings),
                "apply_autogroup" => set_bool(value, &mut cfg.apply_autogroup, idx, &mut cfg.warnings),
                "cgroup_realtime_workaround" => set_bool(
                    value,
                    &mut cfg.cgroup_realtime_workaround,
                    idx,
                    &mut cfg.warnings,
                ),
                "log_applied_rule" => set_bool(value, &mut cfg.log_applied_rule, idx, &mut cfg.warnings),
                "loglevel" => {
                    const LEVELS: [&str; 7] =
                        ["trace", "debug", "info", "warn", "error", "critical", "off"];
                    if LEVELS.contains(&value) {
                        cfg.loglevel = value.to_string();
                    } else {
                        bad(&mut cfg, "loglevel");
                    }
                }
                "x3d_mode" => {
                    const MODES: [&str; 3] = ["auto", "cache", "frequency"];
                    if MODES.contains(&value) {
                        cfg.x3d_mode = value.to_string();
                        // Parsed for ananicy-cpp compatibility, but no code
                        // path reads it (3D V-Cache mode is host-controlled,
                        // and `x3d-*` cpuset aliases are runtime-rejected).
                        // Warn at load so it stops being a silent no-op.
                        cfg.warnings.push(format!(
                            "line {}: x3d_mode = {value} accepted for compatibility but not applied \
                             (3D V-Cache mode is host-controlled)",
                            idx + 1
                        ));
                    } else {
                        bad(&mut cfg, "x3d_mode");
                    }
                }
                "bias_enable" => set_bool(value, &mut cfg.bias_enable, idx, &mut cfg.warnings),
                "bias_min" => match value.parse::<i8>() {
                    Ok(v) => cfg.bias_min = v,
                    Err(_) => bad(&mut cfg, "bias_min (i8)"),
                },
                "bias_max" => match value.parse::<i8>() {
                    Ok(v) => cfg.bias_max = v,
                    Err(_) => bad(&mut cfg, "bias_max (i8)"),
                },
                "bias_window_s" => match value.parse::<u64>() {
                    Ok(v) => cfg.bias_window_s = v,
                    Err(_) => bad(&mut cfg, "bias_window_s (u64)"),
                },
                "bias_deadband_pct" => match value.parse::<u64>() {
                    Ok(v) => cfg.bias_deadband_pct = v,
                    Err(_) => bad(&mut cfg, "bias_deadband_pct (u64)"),
                },
                "bias_min_samples" => match value.parse::<u64>() {
                    Ok(v) => cfg.bias_min_samples = v,
                    Err(_) => bad(&mut cfg, "bias_min_samples (u64)"),
                },
                "bias_cadence_ms" => match value.parse::<u64>() {
                    Ok(v) => cfg.bias_cadence_ms = v,
                    Err(_) => bad(&mut cfg, "bias_cadence_ms (u64)"),
                },
                "bias_max_entries" => match value.parse::<usize>() {
                    Ok(v) => cfg.bias_max_entries = v,
                    Err(_) => bad(&mut cfg, "bias_max_entries (usize)"),
                },
                "bias_half_life_s" => match value.parse::<u64>() {
                    Ok(v) => cfg.bias_half_life_s = v,
                    Err(_) => bad(&mut cfg, "bias_half_life_s (u64)"),
                },
                // Space- or comma-separated; an empty value clears the list
                // (protects nothing beyond PID 1, which needs no entry).
                "bias_protect" => {
                    cfg.bias_protect = value
                        .split(|c: char| c == ',' || c.is_whitespace())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                }
                "bias_state_path" => {
                    if value.is_empty() {
                        cfg.warnings
                            .push(format!("line {}: empty bias_state_path ignored", idx + 1));
                    } else {
                        cfg.bias_state_path = value.to_string();
                    }
                }
                "bias_collector_socket" => {
                    if value.is_empty() {
                        cfg.warnings
                            .push(format!("line {}: empty bias_collector_socket ignored", idx + 1));
                    } else {
                        cfg.bias_collector_socket = value.to_string();
                    }
                }
                "collector_events_socket" => {
                    if value.is_empty() {
                        cfg.warnings.push(format!(
                            "line {}: empty collector_events_socket ignored",
                            idx + 1
                        ));
                    } else {
                        cfg.collector_events_socket = value.to_string();
                    }
                }
                "collector_wait_ms" => match value.parse::<u64>() {
                    Ok(v) => cfg.collector_wait_ms = v,
                    Err(_) => bad(&mut cfg, "collector_wait_ms (u64)"),
                },
                "bias_starved_min_demand" => match value.parse::<u64>() {
                    // task_util_est is clamped to 1024 (one full CPU), so a
                    // larger floor disables the starved gate forever.
                    Ok(v) if v < 1024 => cfg.bias_starved_min_demand = v,
                    Ok(_) => bad(&mut cfg, "bias_starved_min_demand (< 1024)"),
                    Err(_) => bad(&mut cfg, "bias_starved_min_demand (u64)"),
                },
                "bias_starved_ratio" => match value.parse::<f64>() {
                    Ok(v) if (0.0..=1.0).contains(&v) => cfg.bias_starved_ratio = v,
                    _ => bad(&mut cfg, "bias_starved_ratio (0.0..=1.0)"),
                },
                "bias_attack_min_util" => match value.parse::<u64>() {
                    // task_util_est is clamped to 1024 (one full CPU), so a
                    // larger floor would disable attacks forever.
                    Ok(v) if v <= 1024 => cfg.bias_attack_min_util = v,
                    Ok(_) => bad(&mut cfg, "bias_attack_min_util (<= 1024)"),
                    Err(_) => bad(&mut cfg, "bias_attack_min_util (u64)"),
                },
                "bias_shadow" => set_bool(value, &mut cfg.bias_shadow, idx, &mut cfg.warnings),
                // 0 would divide by zero in log space; refuse it (warn and
                // keep the default) instead of letting the axis go infinite.
                "bias_lean_stage_min_ns" => match value.parse::<u64>() {
                    Ok(v) if v > 0 => cfg.bias_lean_stage_min_ns = v,
                    Ok(_) => bad(&mut cfg, "bias_lean_stage_min_ns (> 0)"),
                    Err(_) => bad(&mut cfg, "bias_lean_stage_min_ns (u64)"),
                },
                "bias_lean_hop_hz" => match value.parse::<u64>() {
                    Ok(v) if v > 0 => cfg.bias_lean_hop_hz = v,
                    Ok(_) => bad(&mut cfg, "bias_lean_hop_hz (> 0)"),
                    Err(_) => bad(&mut cfg, "bias_lean_hop_hz (u64)"),
                },
                k if k.starts_with("bias_group.") => {
                    let tag = k["bias_group.".len()..].trim();
                    if tag.is_empty() {
                        cfg.warnings.push(format!("line {}: empty bias_group tag", idx + 1));
                    } else if value.is_empty() {
                        cfg.warnings.push(format!(
                            "line {}: empty regex for bias_group.{tag}",
                            idx + 1
                        ));
                    } else if cfg.bias_groups.iter().any(|(t, _)| t == tag) {
                        cfg.warnings.push(format!(
                            "line {}: duplicate bias_group.{tag}; keeping first",
                            idx + 1
                        ));
                    } else {
                        cfg.bias_groups.push((tag.to_string(), value.to_string()));
                    }
                }
                other => cfg.warnings.push(format!("line {}: unknown key {other:?}", idx + 1)),
            }
        }
        // An inverted clamp range would panic inside i8::clamp on the bias
        // thread; refuse it here with the warn-and-fallback convention.
        if cfg.bias_min > cfg.bias_max {
            cfg.warnings.push(format!(
                "bias_min ({}) > bias_max ({}); using defaults",
                cfg.bias_min, cfg.bias_max
            ));
            let d = Self::default();
            cfg.bias_min = d.bias_min;
            cfg.bias_max = d.bias_max;
        }
        cfg
    }

    /// Parse structured TOML daemon config (`config.toml`).
    ///
    /// Unknown sections/keys and invalid field values are recorded in
    /// [`Config::warnings`] (non-fatal, matching legacy `ananicy.conf`).
    pub fn parse_toml(text: &str) -> Result<Self, toml::de::Error> {
        let table: toml::Table = toml::from_str(text)?;
        let mut cfg = Self::default();

        for (section, val) in table {
            let Some(tbl) = val.as_table() else {
                cfg.warnings.push(format!(
                    "unknown top-level key {section:?} (expected a [section] table)"
                ));
                continue;
            };
            match section.as_str() {
                "daemon" => apply_daemon_section(tbl, &mut cfg),
                "apply" => apply_apply_section(tbl, &mut cfg),
                "collector" => apply_collector_section(tbl, &mut cfg),
                "bias" => apply_bias_section(tbl, &mut cfg),
                other => cfg
                    .warnings
                    .push(format!("unknown section [{other}]")),
            }
        }

        if cfg.bias_min > cfg.bias_max {
            cfg.warnings.push(format!(
                "bias_min ({}) > bias_max ({}); using defaults",
                cfg.bias_min, cfg.bias_max
            ));
            let d = Self::default();
            cfg.bias_min = d.bias_min;
            cfg.bias_max = d.bias_max;
        }
        Ok(cfg)
    }

    /// Serialize this configuration as structured TOML (`config.toml`).
    pub fn to_toml(&self) -> String {
        use std::fmt::Write;
        let q = |s: &str| toml::Value::String(s.to_string()).to_string();
        let mut out = String::new();

        writeln!(out, "[daemon]").unwrap();
        writeln!(out, "check_freq = {}", self.check_freq).unwrap();
        writeln!(out, "loglevel = {}", q(&self.loglevel)).unwrap();
        writeln!(out, "log_applied_rule = {}", self.log_applied_rule).unwrap();
        if self.x3d_mode != "auto" {
            writeln!(out, "x3d_mode = {}", q(&self.x3d_mode)).unwrap();
        }
        writeln!(out, "cgroup_load = {}", self.cgroup_load).unwrap();
        writeln!(out, "type_load = {}", self.type_load).unwrap();
        writeln!(out, "rule_load = {}", self.rule_load).unwrap();

        writeln!(out).unwrap();
        writeln!(out, "[apply]").unwrap();
        writeln!(out, "nice = {}", self.apply_nice).unwrap();
        writeln!(out, "latnice = {}", self.apply_latnice).unwrap();
        writeln!(out, "ionice = {}", self.apply_ionice).unwrap();
        writeln!(out, "sched = {}", self.apply_sched).unwrap();
        writeln!(out, "oom_score_adj = {}", self.apply_oom_score_adj).unwrap();
        writeln!(out, "cgroup = {}", self.apply_cgroup).unwrap();
        writeln!(out, "cpuset = {}", self.apply_cpuset).unwrap();
        writeln!(out, "autogroup = {}", self.apply_autogroup).unwrap();
        writeln!(
            out,
            "cgroup_realtime_workaround = {}",
            self.cgroup_realtime_workaround
        )
        .unwrap();

        writeln!(out).unwrap();
        writeln!(out, "[collector]").unwrap();
        writeln!(out, "events_socket = {}", q(&self.collector_events_socket)).unwrap();
        writeln!(out, "stats_socket = {}", q(&self.bias_collector_socket)).unwrap();
        writeln!(out, "wait_ms = {}", self.collector_wait_ms).unwrap();

        writeln!(out).unwrap();
        writeln!(out, "[bias]").unwrap();
        writeln!(out, "enable = {}", self.bias_enable).unwrap();
        writeln!(out, "min = {}", self.bias_min).unwrap();
        writeln!(out, "max = {}", self.bias_max).unwrap();
        writeln!(out, "window_s = {}", self.bias_window_s).unwrap();
        writeln!(out, "deadband_pct = {}", self.bias_deadband_pct).unwrap();
        writeln!(out, "min_samples = {}", self.bias_min_samples).unwrap();
        writeln!(out, "cadence_ms = {}", self.bias_cadence_ms).unwrap();
        writeln!(out, "max_entries = {}", self.bias_max_entries).unwrap();
        writeln!(out, "half_life_s = {}", self.bias_half_life_s).unwrap();
        writeln!(out, "state_path = {}", q(&self.bias_state_path)).unwrap();
        writeln!(out, "attack_min_util = {}", self.bias_attack_min_util).unwrap();
        writeln!(out, "starved_min_demand = {}", self.bias_starved_min_demand).unwrap();
        writeln!(
            out,
            "starved_ratio = {}",
            toml::Value::Float(self.bias_starved_ratio)
        )
        .unwrap();
        writeln!(out, "shadow = {}", self.bias_shadow).unwrap();
        writeln!(out, "lean_stage_min_ns = {}", self.bias_lean_stage_min_ns).unwrap();
        writeln!(out, "lean_hop_hz = {}", self.bias_lean_hop_hz).unwrap();
        let protect = toml::Value::Array(
            self.bias_protect
                .iter()
                .map(|s| toml::Value::String(s.clone()))
                .collect(),
        );
        writeln!(out, "protect = {protect}").unwrap();

        if !self.bias_groups.is_empty() {
            writeln!(out).unwrap();
            writeln!(out, "[bias.groups]").unwrap();
            for (tag, re) in &self.bias_groups {
                let key = toml_key(tag);
                writeln!(out, "{key} = {}", q(re)).unwrap();
            }
        }

        out
    }

    /// Load from a path; a missing file yields defaults with a warning.
    /// Files ending in `.toml` are parsed with [`Self::parse_toml`]; all other
    /// files use the legacy `ananicy.conf` parser ([`Self::parse_legacy`]).
    pub fn load(path: &Path) -> std::io::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                if path.extension().and_then(|e| e.to_str()) == Some("toml") {
                    Self::parse_toml(&text)
                        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
                } else {
                    Ok(Self::parse(&text))
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut cfg = Self::default();
                cfg.warnings.push(format!("config {:?} not found; using defaults", path));
                Ok(cfg)
            }
            Err(e) => Err(e),
        }
    }

    /// Every key whose value differs between `self` and `new`, sorted
    /// (canonical `bias_group.*` spelling for the family list).
    pub fn changed_keys(&self, new: &Self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = CONFIG_KEYS
            .iter()
            .filter(|spec| spec.differs(self, new))
            .map(|spec| spec.key)
            .collect();
        out.sort_unstable();
        out
    }

    /// Keys a reload cannot apply (captured at startup), sorted — the names a
    /// reload reports as deferred so an edit is never silently dropped.
    pub fn restart_only_changed(&self, new: &Self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = CONFIG_KEYS
            .iter()
            .filter(|spec| spec.liveness == Liveness::RestartOnly && spec.differs(self, new))
            .map(|spec| spec.key)
            .collect();
        out.sort_unstable();
        out
    }

    /// Map the `bias_*` config keys onto the bias engine's knobs (plan.md §4.3).
    pub fn bias_config(&self) -> crate::bias::BiasConfig {
        crate::bias::BiasConfig {
            window_s: self.bias_window_s,
            deadband_pct: self.bias_deadband_pct,
            min_samples: self.bias_min_samples,
            half_life_s: self.bias_half_life_s,
            max_entries: self.bias_max_entries,
            min_bias: self.bias_min,
            max_bias: self.bias_max,
            starved_min_demand: self.bias_starved_min_demand,
            starved_ratio: self.bias_starved_ratio,
            attack_min_util: self.bias_attack_min_util,
            shadow: self.bias_shadow,
            lean_stage_min_ns: self.bias_lean_stage_min_ns,
            lean_hop_hz: self.bias_lean_hop_hz,
            ..crate::bias::BiasConfig::default()
        }
    }

    /// Map the `apply_*` gates onto the applier's per-dimension switches.
    pub fn apply_options(&self) -> aranicy_apply::ApplyOptions {
        aranicy_apply::ApplyOptions {
            nice: self.apply_nice,
            latency_nice: self.apply_latnice,
            sched: self.apply_sched,
            ionice: self.apply_ionice,
            oom_score_adj: self.apply_oom_score_adj,
            cgroup: self.apply_cgroup,
            cpuset: self.apply_cpuset,
            autogroup: self.apply_autogroup,
            cgroup_realtime_workaround: self.cgroup_realtime_workaround,
        }
    }
}

fn set_bool(
    value: &str,
    slot: &mut bool,
    idx: usize,
    warnings: &mut Vec<String>,
) {
    match value {
        "true" => *slot = true,
        "false" => *slot = false,
        _ => warnings.push(format!("line {}: invalid boolean {value:?}", idx + 1)),
    }
}

pub(crate) fn toml_key(key: &str) -> String {
    if !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        key.to_string()
    } else {
        toml::Value::String(key.to_string()).to_string()
    }
}

fn toml_set_bool(val: &toml::Value, slot: &mut bool, path: &str, warnings: &mut Vec<String>) {
    match val.as_bool() {
        Some(v) => *slot = v,
        None => warnings.push(format!("{path}: invalid boolean {val}")),
    }
}

fn toml_get_u64(val: &toml::Value, path: &str, warnings: &mut Vec<String>) -> Option<u64> {
    match val.as_integer().and_then(|v| u64::try_from(v).ok()) {
        Some(v) => Some(v),
        None => {
            warnings.push(format!("{path}: invalid u64 value {val}"));
            None
        }
    }
}

fn toml_get_i8(val: &toml::Value, path: &str, warnings: &mut Vec<String>) -> Option<i8> {
    match val.as_integer().and_then(|v| i8::try_from(v).ok()) {
        Some(v) => Some(v),
        None => {
            warnings.push(format!("{path}: invalid i8 value {val}"));
            None
        }
    }
}

fn toml_get_usize(val: &toml::Value, path: &str, warnings: &mut Vec<String>) -> Option<usize> {
    match val.as_integer().and_then(|v| usize::try_from(v).ok()) {
        Some(v) => Some(v),
        None => {
            warnings.push(format!("{path}: invalid usize value {val}"));
            None
        }
    }
}

fn toml_set_nonempty_str(
    val: &toml::Value,
    slot: &mut String,
    path: &str,
    warnings: &mut Vec<String>,
) {
    match val.as_str() {
        Some(s) if !s.is_empty() => *slot = s.to_string(),
        Some(_) => warnings.push(format!("{path}: empty value ignored")),
        None => warnings.push(format!("{path}: invalid string {val}")),
    }
}

fn apply_daemon_section(tbl: &toml::Table, cfg: &mut Config) {
    for (key, val) in tbl {
        match key.as_str() {
            "check_freq" => {
                if let Some(v) = toml_get_u64(val, "daemon.check_freq", &mut cfg.warnings) {
                    cfg.check_freq = v;
                }
            }
            "loglevel" => {
                const LEVELS: [&str; 7] =
                    ["trace", "debug", "info", "warn", "error", "critical", "off"];
                match val.as_str() {
                    Some(v) if LEVELS.contains(&v) => cfg.loglevel = v.to_string(),
                    _ => cfg
                        .warnings
                        .push(format!("daemon.loglevel: invalid loglevel value {val}")),
                }
            }
            "log_applied_rule" => {
                toml_set_bool(val, &mut cfg.log_applied_rule, "daemon.log_applied_rule", &mut cfg.warnings)
            }
            "x3d_mode" => {
                const MODES: [&str; 3] = ["auto", "cache", "frequency"];
                match val.as_str() {
                    Some(v) if MODES.contains(&v) => {
                        cfg.x3d_mode = v.to_string();
                        cfg.warnings.push(format!(
                            "daemon.x3d_mode = {v} accepted for compatibility but not applied \
                             (3D V-Cache mode is host-controlled)"
                        ));
                    }
                    _ => cfg
                        .warnings
                        .push(format!("daemon.x3d_mode: invalid x3d_mode value {val}")),
                }
            }
            "cgroup_load" => {
                toml_set_bool(val, &mut cfg.cgroup_load, "daemon.cgroup_load", &mut cfg.warnings)
            }
            "type_load" => {
                toml_set_bool(val, &mut cfg.type_load, "daemon.type_load", &mut cfg.warnings)
            }
            "rule_load" => {
                toml_set_bool(val, &mut cfg.rule_load, "daemon.rule_load", &mut cfg.warnings)
            }
            other => cfg
                .warnings
                .push(format!("unknown key [daemon].{other}")),
        }
    }
}

fn apply_apply_section(tbl: &toml::Table, cfg: &mut Config) {
    for (key, val) in tbl {
        match key.as_str() {
            "nice" => toml_set_bool(val, &mut cfg.apply_nice, "apply.nice", &mut cfg.warnings),
            "latnice" => {
                toml_set_bool(val, &mut cfg.apply_latnice, "apply.latnice", &mut cfg.warnings)
            }
            "ionice" => {
                toml_set_bool(val, &mut cfg.apply_ionice, "apply.ionice", &mut cfg.warnings)
            }
            "sched" => toml_set_bool(val, &mut cfg.apply_sched, "apply.sched", &mut cfg.warnings),
            "oom_score_adj" => toml_set_bool(
                val,
                &mut cfg.apply_oom_score_adj,
                "apply.oom_score_adj",
                &mut cfg.warnings,
            ),
            "cgroup" => {
                toml_set_bool(val, &mut cfg.apply_cgroup, "apply.cgroup", &mut cfg.warnings)
            }
            "cpuset" => {
                toml_set_bool(val, &mut cfg.apply_cpuset, "apply.cpuset", &mut cfg.warnings)
            }
            "autogroup" => toml_set_bool(
                val,
                &mut cfg.apply_autogroup,
                "apply.autogroup",
                &mut cfg.warnings,
            ),
            "cgroup_realtime_workaround" => toml_set_bool(
                val,
                &mut cfg.cgroup_realtime_workaround,
                "apply.cgroup_realtime_workaround",
                &mut cfg.warnings,
            ),
            other => cfg
                .warnings
                .push(format!("unknown key [apply].{other}")),
        }
    }
}

fn apply_collector_section(tbl: &toml::Table, cfg: &mut Config) {
    for (key, val) in tbl {
        match key.as_str() {
            "events_socket" => toml_set_nonempty_str(
                val,
                &mut cfg.collector_events_socket,
                "collector.events_socket",
                &mut cfg.warnings,
            ),
            "stats_socket" => toml_set_nonempty_str(
                val,
                &mut cfg.bias_collector_socket,
                "collector.stats_socket",
                &mut cfg.warnings,
            ),
            "wait_ms" => {
                if let Some(v) = toml_get_u64(val, "collector.wait_ms", &mut cfg.warnings) {
                    cfg.collector_wait_ms = v;
                }
            }
            other => cfg
                .warnings
                .push(format!("unknown key [collector].{other}")),
        }
    }
}

fn apply_bias_section(tbl: &toml::Table, cfg: &mut Config) {
    for (key, val) in tbl {
        match key.as_str() {
            "enable" => toml_set_bool(val, &mut cfg.bias_enable, "bias.enable", &mut cfg.warnings),
            "min" => {
                if let Some(v) = toml_get_i8(val, "bias.min", &mut cfg.warnings) {
                    cfg.bias_min = v;
                }
            }
            "max" => {
                if let Some(v) = toml_get_i8(val, "bias.max", &mut cfg.warnings) {
                    cfg.bias_max = v;
                }
            }
            "window_s" => {
                if let Some(v) = toml_get_u64(val, "bias.window_s", &mut cfg.warnings) {
                    cfg.bias_window_s = v;
                }
            }
            "deadband_pct" => {
                if let Some(v) = toml_get_u64(val, "bias.deadband_pct", &mut cfg.warnings) {
                    cfg.bias_deadband_pct = v;
                }
            }
            "min_samples" => {
                if let Some(v) = toml_get_u64(val, "bias.min_samples", &mut cfg.warnings) {
                    cfg.bias_min_samples = v;
                }
            }
            "cadence_ms" => {
                if let Some(v) = toml_get_u64(val, "bias.cadence_ms", &mut cfg.warnings) {
                    cfg.bias_cadence_ms = v;
                }
            }
            "max_entries" => {
                if let Some(v) = toml_get_usize(val, "bias.max_entries", &mut cfg.warnings) {
                    cfg.bias_max_entries = v;
                }
            }
            "half_life_s" => {
                if let Some(v) = toml_get_u64(val, "bias.half_life_s", &mut cfg.warnings) {
                    cfg.bias_half_life_s = v;
                }
            }
            "state_path" => toml_set_nonempty_str(
                val,
                &mut cfg.bias_state_path,
                "bias.state_path",
                &mut cfg.warnings,
            ),
            "attack_min_util" => {
                if let Some(v) = toml_get_u64(val, "bias.attack_min_util", &mut cfg.warnings) {
                    if v <= 1024 {
                        cfg.bias_attack_min_util = v;
                    } else {
                        cfg.warnings.push(format!(
                            "bias.attack_min_util: invalid value {v} (<= 1024)"
                        ));
                    }
                }
            }
            "starved_min_demand" => {
                if let Some(v) = toml_get_u64(val, "bias.starved_min_demand", &mut cfg.warnings) {
                    if v < 1024 {
                        cfg.bias_starved_min_demand = v;
                    } else {
                        cfg.warnings.push(format!(
                            "bias.starved_min_demand: invalid value {v} (< 1024)"
                        ));
                    }
                }
            }
            "starved_ratio" => {
                let parsed = match val {
                    toml::Value::Float(f) => Some(*f),
                    toml::Value::Integer(i) => Some(*i as f64),
                    _ => None,
                };
                match parsed {
                    Some(v) if (0.0..=1.0).contains(&v) => cfg.bias_starved_ratio = v,
                    _ => cfg.warnings.push(format!(
                        "bias.starved_ratio: invalid value {val} (0.0..=1.0)"
                    )),
                }
            }
            "shadow" => toml_set_bool(val, &mut cfg.bias_shadow, "bias.shadow", &mut cfg.warnings),
            "lean_stage_min_ns" => {
                if let Some(v) = toml_get_u64(val, "bias.lean_stage_min_ns", &mut cfg.warnings) {
                    if v > 0 {
                        cfg.bias_lean_stage_min_ns = v;
                    } else {
                        cfg.warnings.push(format!(
                            "bias.lean_stage_min_ns: invalid value {v} (> 0)"
                        ));
                    }
                }
            }
            "lean_hop_hz" => {
                if let Some(v) = toml_get_u64(val, "bias.lean_hop_hz", &mut cfg.warnings) {
                    if v > 0 {
                        cfg.bias_lean_hop_hz = v;
                    } else {
                        cfg.warnings
                            .push(format!("bias.lean_hop_hz: invalid value {v} (> 0)"));
                    }
                }
            }
            "protect" => match val.as_array() {
                Some(arr) => {
                    let mut out = Vec::with_capacity(arr.len());
                    let mut ok = true;
                    for item in arr {
                        match item.as_str() {
                            Some("") => {
                                cfg.warnings.push(
                                    "bias.protect: empty string ignored".to_string(),
                                );
                            }
                            Some(s) => out.push(s.to_string()),
                            None => {
                                cfg.warnings.push(format!(
                                    "bias.protect: non-string entry {item}"
                                ));
                                ok = false;
                                break;
                            }
                        }
                    }
                    if ok {
                        cfg.bias_protect = out;
                    }
                }
                None => cfg
                    .warnings
                    .push(format!("bias.protect: expected array of strings, got {val}")),
            },
            "groups" => match val.as_table() {
                Some(groups) => {
                    for (tag, re_val) in groups {
                        if tag.trim().is_empty() {
                            cfg.warnings
                                .push("bias.groups: empty tag ignored".to_string());
                        } else if let Some(re) = re_val.as_str() {
                            if re.is_empty() {
                                cfg.warnings.push(format!(
                                    "bias.groups.{tag}: empty regex ignored"
                                ));
                            } else if cfg.bias_groups.iter().any(|(t, _)| t == tag) {
                                cfg.warnings.push(format!(
                                    "bias.groups.{tag}: duplicate tag; keeping first"
                                ));
                            } else {
                                cfg.bias_groups.push((tag.clone(), re.to_string()));
                            }
                        } else {
                            cfg.warnings.push(format!(
                                "bias.groups.{tag}: invalid regex string {re_val}"
                            ));
                        }
                    }
                }
                None => cfg
                    .warnings
                    .push(format!("bias.groups: expected table, got {val}")),
            },
            other => cfg
                .warnings
                .push(format!("unknown key [bias].{other}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collector_keys_are_validated() {
        let cfg = Config::parse(
            "bias_starved_min_demand = 1024\n\
             bias_collector_socket =\n\
             bias_state_path =\n\
             collector_wait_ms = 250\n",
        );
        // A floor at/above MAX_UTIL would disable the starved gate forever,
        // and an empty path would silently override the default.
        assert_eq!(cfg.bias_starved_min_demand, 64);
        assert_eq!(cfg.bias_collector_socket, "/run/aranicy/collector-stats.sock");
        assert_eq!(cfg.bias_state_path, "/var/lib/aranicy/bias-state");
        assert_eq!(cfg.collector_wait_ms, 250);
        assert_eq!(cfg.warnings.len(), 3);

        let ok = Config::parse("bias_starved_min_demand = 1023\n");
        assert_eq!(ok.bias_starved_min_demand, 1023);
        assert!(ok.warnings.is_empty());
    }

    #[test]
    fn parses_booleans_and_numbers() {
        let cfg = Config::parse("check_freq = 30\napply_nice = false\nlog_applied_rule = true\n");
        assert_eq!(cfg.check_freq, 30);
        assert!(!cfg.apply_nice);
        assert!(cfg.log_applied_rule);
        assert!(cfg.warnings.is_empty());
    }

    #[test]
    fn comments_blanks_and_crlf() {
        let cfg = Config::parse("# comment\r\n\r\nloglevel = warn\r\n");
        assert_eq!(cfg.loglevel, "warn");
        assert!(cfg.warnings.is_empty());
    }

    #[test]
    fn bad_lines_warn_and_skip() {
        let cfg = Config::parse("check_freq = nonsense\napply_nice = maybe\ngarbage\n");
        assert_eq!(cfg.check_freq, 60); // unchanged
        assert!(cfg.apply_nice); // unchanged
        assert_eq!(cfg.warnings.len(), 3);
    }

    #[test]
    fn unknown_key_warns_but_loads() {
        let cfg = Config::parse("check_disks_schedulers = true\napply_nice = false\n");
        assert!(!cfg.apply_nice);
        assert_eq!(cfg.warnings.len(), 1);
        assert!(cfg.warnings[0].contains("unknown key"));
    }

    #[test]
    fn ioclass_alias_maps_to_ionice_gate() {
        let cfg = Config::parse("apply_ioclass = false\n");
        assert!(!cfg.apply_ionice);
    }

    #[test]
    fn missing_file_yields_defaults_with_warning() {
        let cfg = Config::load(Path::new("/nonexistent/ananicy.conf")).unwrap();
        assert_eq!(cfg.check_freq, 60);
        assert_eq!(cfg.warnings.len(), 1);
    }

    #[test]
    fn inverted_bias_clamps_warn_and_reset_to_defaults() {
        // bias_min > bias_max would panic i8::clamp on the bias thread.
        let cfg = Config::parse("bias_min = 5\nbias_max = 2\n");
        let d = Config::default();
        assert_eq!(cfg.bias_min, d.bias_min);
        assert_eq!(cfg.bias_max, d.bias_max);
        assert!(cfg.warnings.iter().any(|w| w.contains("bias_min")));
    }

    #[test]
    fn bias_group_entries_parse_and_bad_ones_warn() {
        let cfg = Config::parse(
            "bias_group.build = ^(cc1.*|lto1)$\n\
             bias_group.build = ^dup$\n\
             bias_group. = ^x$\n\
             bias_group.empty =\n",
        );
        // first definition wins; the three bad lines each warn and skip
        assert_eq!(
            cfg.bias_groups,
            vec![("build".to_string(), "^(cc1.*|lto1)$".to_string())]
        );
        assert_eq!(cfg.warnings.len(), 3);
    }

    #[test]
    fn collector_socket_and_starved_gate_keys() {
        let d = Config::default();
        assert_eq!(d.bias_collector_socket, "/run/aranicy/collector-stats.sock");
        assert_eq!(d.bias_starved_min_demand, 64);
        assert!((d.bias_starved_ratio - 0.5).abs() < f64::EPSILON);

        let cfg = Config::parse(
            "bias_collector_socket = /run/test/stats.sock\n\
             bias_starved_min_demand = 128\n\
             bias_starved_ratio = 0.75\n",
        );
        assert!(cfg.warnings.is_empty(), "warnings: {:?}", cfg.warnings);
        assert_eq!(cfg.bias_collector_socket, "/run/test/stats.sock");
        assert_eq!(cfg.bias_starved_min_demand, 128);
        assert!((cfg.bias_starved_ratio - 0.75).abs() < f64::EPSILON);

        // The gate thresholds must reach the engine, not stay in the parser.
        let bias = cfg.bias_config();
        assert_eq!(bias.starved_min_demand, 128);
        assert!((bias.starved_ratio - 0.75).abs() < f64::EPSILON);

        // Out-of-range ratio is rejected with a warning, default kept.
        let bad = Config::parse("bias_starved_ratio = 3.0\n");
        assert!((bad.bias_starved_ratio - 0.5).abs() < f64::EPSILON);
        assert_eq!(bad.warnings.len(), 1);
    }

    #[test]
    fn shadow_and_lean_axes_parse_and_reach_the_engine() {
        // Default off, cake's constants: the flip is an explicit decision.
        let d = Config::default();
        assert!(!d.bias_shadow);
        assert_eq!(d.bias_lean_stage_min_ns, crate::classify::STAGE_MIN_NS);
        assert_eq!(d.bias_lean_hop_hz, crate::classify::HOP_MIN_HZ);
        assert!(!d.bias_config().shadow);

        let cfg = Config::parse(
            "bias_shadow = true\n\
             bias_lean_stage_min_ns = 128000\n\
             bias_lean_hop_hz = 250\n",
        );
        assert!(cfg.warnings.is_empty(), "warnings: {:?}", cfg.warnings);
        assert!(cfg.bias_shadow);
        assert_eq!(cfg.bias_lean_stage_min_ns, 128_000);
        assert_eq!(cfg.bias_lean_hop_hz, 250);

        // The knobs must reach the engine, not stay in the parser.
        let bias = cfg.bias_config();
        assert!(bias.shadow);
        assert_eq!(bias.lean_stage_min_ns, 128_000);
        assert_eq!(bias.lean_hop_hz, 250);

        // 0 would divide by zero in log space: warn and keep the default.
        let bad = Config::parse("bias_lean_stage_min_ns = 0\nbias_lean_hop_hz = 0\n");
        assert_eq!(bad.bias_lean_stage_min_ns, crate::classify::STAGE_MIN_NS);
        assert_eq!(bad.bias_lean_hop_hz, crate::classify::HOP_MIN_HZ);
        assert_eq!(bad.warnings.len(), 2);

        // Live on reload (Reconfigurable): applied, never reported deferred.
        let old = Config::default();
        assert!(old.restart_only_changed(&cfg).is_empty());
        assert_eq!(
            old.changed_keys(&cfg),
            vec![
                "bias_lean_hop_hz",
                "bias_lean_stage_min_ns",
                "bias_shadow"
            ]
        );
    }

    #[test]
    fn restart_only_changed_names_exactly_the_deferred_keys() {
        let old = Config::parse("collector_wait_ms = 5000\nloglevel = info\n");
        let new = Config::parse("collector_wait_ms = 9000\nloglevel = debug\n");
        assert_eq!(
            old.restart_only_changed(&new),
            vec!["collector_wait_ms", "loglevel"]
        );
        // …and nothing else is reported as deferred for the same edit
        assert_eq!(old.changed_keys(&new), vec!["collector_wait_ms", "loglevel"]);

        // Reconfigurable and live keys are NOT deferred (a reload applies them)
        let applied = Config::parse("bias_window_s = 5\napply_nice = false\nbias_group.b = ^b$\n");
        assert!(old.restart_only_changed(&applied).is_empty());
        assert_eq!(old.changed_keys(&applied), vec!["apply_nice", "bias_group.*", "bias_window_s"]);

        // Identical configs defer nothing
        assert!(old.restart_only_changed(&old).is_empty());
    }

    /// Every field must have exactly one row in the liveness table — the table
    /// is the only place that decides what a reload can apply. A new field
    /// breaks this literal (compile error) and then this equality (no row).
    #[test]
    fn every_config_field_has_one_row() {
        let sentinel = Config {
            check_freq: 1,
            cgroup_load: false,
            type_load: false,
            rule_load: false,
            apply_nice: false,
            apply_latnice: false,
            apply_ionice: false,
            apply_sched: false,
            apply_oom_score_adj: false,
            apply_cgroup: false,
            apply_cpuset: false,
            apply_autogroup: false,
            cgroup_realtime_workaround: false,
            loglevel: "trace".into(),
            log_applied_rule: true,
            x3d_mode: "cache".into(),
            bias_enable: false,
            bias_collector_socket: "/run/x/stats.sock".into(),
            collector_events_socket: "/run/x/events.sock".into(),
            collector_wait_ms: 1,
            bias_starved_min_demand: 1,
            bias_starved_ratio: 0.1,
            bias_attack_min_util: 2,
            bias_shadow: true,
            bias_lean_stage_min_ns: 2,
            bias_lean_hop_hz: 3,
            bias_min: -10,
            bias_max: 17,
            bias_window_s: 1,
            bias_deadband_pct: 1,
            bias_min_samples: 1,
            bias_cadence_ms: 1,
            bias_max_entries: 1,
            bias_half_life_s: 1,
            bias_state_path: "/var/lib/aranicy/other".into(),
            bias_groups: vec![("g".into(), "^x$".into())],
            bias_protect: vec!["zz".into()],
            warnings: Vec::new(),
        };
        let changed = Config::default().changed_keys(&sentinel);
        assert_eq!(
            changed.len(),
            CONFIG_KEYS.len(),
            "a config field without a liveness row: {changed:?}"
        );
        let mut unique = changed.clone();
        unique.dedup();
        assert_eq!(unique.len(), changed.len(), "duplicate key rows");

        let count = |l: Liveness| CONFIG_KEYS.iter().filter(|s| s.liveness == l).count();
        assert_eq!(count(Liveness::Live), 15);
        assert_eq!(count(Liveness::Reconfigurable), 14);
        assert_eq!(count(Liveness::RestartOnly), 7);
        assert_eq!(count(Liveness::AcceptedOnly), 1);
    }

    #[test]
    fn x3d_mode_warns_that_it_is_not_applied() {
        // Accepted for ananicy-cpp compatibility, read by nothing: the load
        // must say so instead of silently ignoring the key.
        let cfg = Config::parse("x3d_mode = cache\n");
        assert_eq!(cfg.x3d_mode, "cache");
        assert_eq!(cfg.warnings.len(), 1);
        assert!(
            cfg.warnings[0].contains("x3d_mode") && cfg.warnings[0].contains("not applied"),
            "warnings: {:?}",
            cfg.warnings
        );
        // The default (key absent) stays silent.
        assert!(Config::parse("check_freq = 30\n").warnings.is_empty());
    }

    #[test]
    fn toml_parses_all_sections_and_groups() {
        let toml = r#"
[daemon]
check_freq = 15
loglevel = "debug"
log_applied_rule = true
cgroup_load = false
type_load = false
rule_load = true

[apply]
nice = false
latnice = false
ionice = false
sched = false
oom_score_adj = false
cgroup = false
cpuset = false
autogroup = false
cgroup_realtime_workaround = false

[collector]
events_socket = "/run/test/events.sock"
stats_socket = "/run/test/stats.sock"
wait_ms = 1234

[bias]
enable = false
min = -5
max = 10
window_s = 30
deadband_pct = 20
min_samples = 50
cadence_ms = 250
max_entries = 1024
half_life_s = 900
state_path = "/tmp/bias-state"
attack_min_util = 256
starved_min_demand = 128
starved_ratio = 0.75
shadow = true
lean_stage_min_ns = 128000
lean_hop_hz = 250
protect = ["systemd", "sshd"]

[bias.groups]
build = "^(cc1.*|lto1)$"
"my.group" = "^foo\\d+$"
"#;
        let cfg = Config::parse_toml(toml).unwrap();
        assert!(cfg.warnings.is_empty(), "warnings: {:?}", cfg.warnings);
        assert_eq!(cfg.check_freq, 15);
        assert_eq!(cfg.loglevel, "debug");
        assert!(cfg.log_applied_rule);
        assert!(!cfg.cgroup_load);
        assert!(!cfg.type_load);
        assert!(cfg.rule_load);

        assert!(!cfg.apply_nice);
        assert!(!cfg.apply_latnice);
        assert!(!cfg.apply_ionice);
        assert!(!cfg.apply_sched);
        assert!(!cfg.apply_oom_score_adj);
        assert!(!cfg.apply_cgroup);
        assert!(!cfg.apply_cpuset);
        assert!(!cfg.apply_autogroup);
        assert!(!cfg.cgroup_realtime_workaround);

        assert_eq!(cfg.collector_events_socket, "/run/test/events.sock");
        assert_eq!(cfg.bias_collector_socket, "/run/test/stats.sock");
        assert_eq!(cfg.collector_wait_ms, 1234);

        assert!(!cfg.bias_enable);
        assert_eq!(cfg.bias_min, -5);
        assert_eq!(cfg.bias_max, 10);
        assert_eq!(cfg.bias_window_s, 30);
        assert_eq!(cfg.bias_deadband_pct, 20);
        assert_eq!(cfg.bias_min_samples, 50);
        assert_eq!(cfg.bias_cadence_ms, 250);
        assert_eq!(cfg.bias_max_entries, 1024);
        assert_eq!(cfg.bias_half_life_s, 900);
        assert_eq!(cfg.bias_state_path, "/tmp/bias-state");
        assert_eq!(cfg.bias_attack_min_util, 256);
        assert_eq!(cfg.bias_starved_min_demand, 128);
        assert!((cfg.bias_starved_ratio - 0.75).abs() < f64::EPSILON);
        assert!(cfg.bias_shadow);
        assert_eq!(cfg.bias_lean_stage_min_ns, 128_000);
        assert_eq!(cfg.bias_lean_hop_hz, 250);
        assert_eq!(cfg.bias_protect, vec!["systemd", "sshd"]);
        assert_eq!(
            cfg.bias_groups,
            vec![
                ("build".to_string(), "^(cc1.*|lto1)$".to_string()),
                ("my.group".to_string(), "^foo\\d+$".to_string()),
            ]
        );
    }

    #[test]
    fn toml_unknown_sections_and_keys_warn_non_fatally() {
        let toml = r#"
top_level = true

[daemon]
check_freq = 42
bogus_key = "ignored"

[apply]
unknown_apply = true

[collector]
unknown_collector = 1

[bias]
unknown_bias = false

[unknown_section]
foo = "bar"
"#;
        let cfg = Config::parse_toml(toml).unwrap();
        assert_eq!(cfg.check_freq, 42);
        assert_eq!(cfg.warnings.len(), 6, "warnings: {:?}", cfg.warnings);
        assert!(cfg.warnings.iter().any(|w| w.contains("top_level")));
        assert!(cfg.warnings.iter().any(|w| w.contains("[daemon].bogus_key")));
        assert!(cfg.warnings.iter().any(|w| w.contains("[apply].unknown_apply")));
        assert!(cfg.warnings.iter().any(|w| w.contains("[collector].unknown_collector")));
        assert!(cfg.warnings.iter().any(|w| w.contains("[bias].unknown_bias")));
        assert!(cfg.warnings.iter().any(|w| w.contains("[unknown_section]")));
    }

    #[test]
    fn toml_validates_ranges_and_inverted_bounds() {
        let toml = r#"
[bias]
min = 5
max = 2
attack_min_util = 1025
starved_min_demand = 1024
starved_ratio = 2.0
lean_stage_min_ns = 0
lean_hop_hz = 0
state_path = ""

[collector]
events_socket = ""
stats_socket = ""
"#;
        let d = Config::default();
        let cfg = Config::parse_toml(toml).unwrap();
        assert_eq!(cfg.bias_min, d.bias_min);
        assert_eq!(cfg.bias_max, d.bias_max);
        assert_eq!(cfg.bias_attack_min_util, d.bias_attack_min_util);
        assert_eq!(cfg.bias_starved_min_demand, d.bias_starved_min_demand);
        assert!((cfg.bias_starved_ratio - d.bias_starved_ratio).abs() < f64::EPSILON);
        assert_eq!(cfg.bias_lean_stage_min_ns, d.bias_lean_stage_min_ns);
        assert_eq!(cfg.bias_lean_hop_hz, d.bias_lean_hop_hz);
        assert_eq!(cfg.bias_state_path, d.bias_state_path);
        assert_eq!(cfg.collector_events_socket, d.collector_events_socket);
        assert_eq!(cfg.bias_collector_socket, d.bias_collector_socket);
        assert_eq!(cfg.warnings.len(), 9, "warnings: {:?}", cfg.warnings);
    }

    #[test]
    fn toml_roundtrip_preserves_every_field() {
        let original = Config {
            check_freq: 45,
            loglevel: "warn".into(),
            log_applied_rule: true,
            cgroup_load: false,
            apply_nice: false,
            apply_cpuset: false,
            collector_wait_ms: 2500,
            bias_min: -4,
            bias_max: 7,
            bias_starved_ratio: 0.25,
            bias_shadow: true,
            bias_protect: vec!["init".into(), "sshd".into()],
            bias_groups: vec![
                ("build".into(), "^(cc1.*|lto1)$".into()),
                ("dot.name".into(), "^a\\db$".into()),
            ],
            ..Default::default()
        };

        let serialized = original.to_toml();
        let parsed = Config::parse_toml(&serialized).unwrap();
        assert!(parsed.warnings.is_empty(), "warnings: {:?}", parsed.warnings);
        assert!(
            original.changed_keys(&parsed).is_empty(),
            "changed keys after roundtrip: {:?}",
            original.changed_keys(&parsed)
        );
    }

    #[test]
    fn toml_protect_skips_empty_strings_with_warning() {
        let cfg = Config::parse_toml(
            r#"
[bias]
protect = ["systemd", "", "sshd", ""]
"#,
        )
        .unwrap();
        assert_eq!(cfg.bias_protect, vec!["systemd", "sshd"]);
        assert_eq!(cfg.warnings.len(), 2, "warnings: {:?}", cfg.warnings);
        assert!(
            cfg.warnings
                .iter()
                .all(|w| w.contains("bias.protect") && w.contains("empty")),
            "warnings: {:?}",
            cfg.warnings
        );
    }

    #[test]
    fn toml_groups_preserve_declaration_order() {
        let original = Config::parse_toml(
            r#"
[bias.groups]
z_first = "^z.*$"
a_second = "^a.*$"
"#,
        )
        .unwrap();
        assert!(original.warnings.is_empty(), "warnings: {:?}", original.warnings);
        let expected = vec![
            ("z_first".to_string(), "^z.*$".to_string()),
            ("a_second".to_string(), "^a.*$".to_string()),
        ];
        assert_eq!(original.bias_groups, expected);

        let serialized = original.to_toml();
        let roundtrip = Config::parse_toml(&serialized).unwrap();
        assert!(roundtrip.warnings.is_empty(), "warnings: {:?}", roundtrip.warnings);
        assert_eq!(roundtrip.bias_groups, expected);
    }

    #[test]
    fn load_dispatches_on_toml_extension() {
        struct TempDir(std::path::PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let base = std::env::var_os("CARGO_TARGET_TMPDIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("target")
                    .join("test-tmp")
            });
        let dir = TempDir(base.join(format!("aranicy-cfg-load-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&dir.0);
        std::fs::create_dir_all(&dir.0).unwrap();

        let toml_path = dir.0.join("config.toml");
        std::fs::write(&toml_path, "[daemon]\ncheck_freq = 12\n").unwrap();
        let cfg = Config::load(&toml_path).unwrap();
        assert_eq!(cfg.check_freq, 12);
        assert!(cfg.warnings.is_empty());

        let legacy_path = dir.0.join("ananicy.conf");
        std::fs::write(&legacy_path, "check_freq = 24\n").unwrap();
        let cfg = Config::load(&legacy_path).unwrap();
        assert_eq!(cfg.check_freq, 24);
        assert!(cfg.warnings.is_empty());

        let bad_toml = dir.0.join("broken.toml");
        std::fs::write(&bad_toml, "[daemon\ncheck_freq = ").unwrap();
        assert!(Config::load(&bad_toml).is_err());
    }
}
