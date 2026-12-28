//! `aranicy migrate`: convert a legacy `ananicy.d` directory into the TOML layout.
//!
//! Reads `--from` strictly read-only and emits:
//! - `<to>/config.toml` (from `<from>/ananicy.conf`, or `Config::default()`)
//! - `<to>/cgroups.toml` (from all `cgroup` objects sorted lexicographically, last wins)
//! - `<to>/types.toml` (from all `type` objects sorted lexicographically, last wins)
//! - `<to>/rules.d/<rel>.toml` (from all `name`/`name_regex` rule objects, preserving subdirectories)

use anyhow::{bail, Context, Result};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::config::{toml_key, Config};
use crate::load;
use crate::paths::Paths;

const POLICY_KEY_ORDER: &[&str] = &[
    "nice",
    "latency_nice",
    "sched",
    "rtprio",
    "ioclass",
    "ionice",
    "oom_score_adj",
    "cgroup",
    "cpuset",
    "autogroup",
    "bias",
];

const RULE_KEY_ORDER: &[&str] = &[
    "name",
    "name_regex",
    "type",
    "nice",
    "latency_nice",
    "sched",
    "rtprio",
    "ioclass",
    "ionice",
    "oom_score_adj",
    "cgroup",
    "cpuset",
    "autogroup",
    "bias",
];

#[derive(Debug, Default)]
pub struct MigrateSummary {
    pub files_written: usize,
    pub cgroups: usize,
    pub types: usize,
    pub rules: usize,
    pub warnings: Vec<String>,
}

/// CLI entry point for `aranicy migrate`.
pub fn run(from: &Path, to: &Path, dry_run: bool, force: bool) -> Result<()> {
    let summary = migrate_dir(from, to, dry_run, force)?;

    for w in &summary.warnings {
        eprintln!("warning: {w}");
    }

    if dry_run {
        println!(
            "dry-run: would write {} files ({} cgroups, {} types, {} rules, {} warnings) from {} to {}",
            summary.files_written,
            summary.cgroups,
            summary.types,
            summary.rules,
            summary.warnings.len(),
            from.display(),
            to.display()
        );
        return Ok(());
    }

    println!(
        "migrated: {} files written ({} cgroups, {} types, {} rules, {} warnings) to {}",
        summary.files_written,
        summary.cgroups,
        summary.types,
        summary.rules,
        summary.warnings.len(),
        to.display()
    );
    Ok(())
}

/// Convert `from` (legacy ananicy.d layout) into `to` (TOML layout).
pub fn migrate_dir(from: &Path, to: &Path, dry_run: bool, force: bool) -> Result<MigrateSummary> {
    if !from.is_dir() {
        bail!("source directory does not exist or is not a directory: {}", from.display());
    }

    let config_out = to.join("config.toml");

    let mut summary = MigrateSummary::default();

    // 1. Daemon config
    let conf_path = from.join("ananicy.conf");
    let config_toml = if conf_path.is_file() {
        let cfg = Config::load(&conf_path)
            .with_context(|| format!("failed to load {}", conf_path.display()))?;
        for w in &cfg.warnings {
            summary
                .warnings
                .push(format!("{}: {w}", conf_path.display()));
        }
        cfg.to_toml()
    } else {
        Config::default().to_toml()
    };

    // 2. Collect all legacy files sorted lexicographically.
    let mut legacy_files = Vec::new();
    collect_legacy_files(from, &mut legacy_files)?;
    legacy_files.sort();

    // 3. Classify every JSONL object by content across all legacy files
    // (matching `aranicy_rules::parse::classify`).
    let mut cgroups: BTreeMap<String, Option<i64>> = BTreeMap::new();
    let mut types: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    let mut rule_outputs: Vec<(PathBuf, String)> = Vec::new();

    for path in &legacy_files {
        let mut entries: Vec<Map<String, Value>> = Vec::new();
        parse_jsonl_file(path, &mut summary.warnings, |line_no, map, warnings| {
            let is_rule =
                map.get("name").is_some_and(Value::is_string) || map.contains_key("name_regex");
            if is_rule {
                let has_name = map.get("name").is_some_and(Value::is_string);
                let has_regex = map.get("name_regex").is_some_and(Value::is_string);
                if !has_name && !has_regex {
                    warnings.push(format!(
                        "{}:{line_no}: expected string \"name\" or \"name_regex\"; skipped",
                        path.display()
                    ));
                    return;
                }
                let mut fields = Map::new();
                for (k, v) in map {
                    if k == "cmdlines" {
                        warnings.push(format!(
                            "{}:{line_no}: cmdlines accepted but ignored",
                            path.display()
                        ));
                        continue;
                    }
                    if !RULE_KEY_ORDER.contains(&k.as_str()) {
                        warnings.push(format!(
                            "{}:{line_no}: unknown rule key \"{k}\" ignored",
                            path.display()
                        ));
                        continue;
                    }
                    if matches!(v, Value::Array(_) | Value::Object(_)) {
                        warnings.push(format!(
                            "{}:{line_no}: non-scalar value for \"{k}\" not supported in TOML; entry skipped",
                            path.display()
                        ));
                        return;
                    }
                    if v.is_null() {
                        warnings.push(format!(
                            "{}:{line_no}: null value for \"{k}\" omitted (TOML has no null)",
                            path.display()
                        ));
                        continue;
                    }
                    fields.insert(k.clone(), v.clone());
                }
                entries.push(fields);
            } else if let Some(name) = map.get("type").and_then(Value::as_str) {
                let mut fields = Map::new();
                for (k, v) in map {
                    if k == "type" {
                        continue;
                    }
                    if k == "cmdlines" {
                        warnings.push(format!(
                            "{}:{line_no}: cmdlines accepted but ignored",
                            path.display()
                        ));
                        continue;
                    }
                    if !POLICY_KEY_ORDER.contains(&k.as_str()) {
                        warnings.push(format!(
                            "{}:{line_no}: unknown type key \"{k}\" ignored",
                            path.display()
                        ));
                        continue;
                    }
                    if matches!(v, Value::Array(_) | Value::Object(_)) {
                        warnings.push(format!(
                            "{}:{line_no}: non-scalar value for \"{k}\" not supported in TOML; entry skipped",
                            path.display()
                        ));
                        return;
                    }
                    if v.is_null() {
                        warnings.push(format!(
                            "{}:{line_no}: null value for \"{k}\" omitted (TOML has no null)",
                            path.display()
                        ));
                        continue;
                    }
                    fields.insert(k.clone(), v.clone());
                }
                types.insert(name.to_string(), fields);
            } else if let Some(name) = map.get("cgroup").and_then(Value::as_str) {
                let cpu_quota = match map.get("CPUQuota") {
                    None | Some(Value::Null) => None,
                    Some(Value::Number(n)) => match n.as_i64() {
                        Some(v) => Some(v),
                        None => {
                            warnings.push(format!(
                                "{}:{line_no}: CPUQuota must be an integer; omitted",
                                path.display()
                            ));
                            None
                        }
                    },
                    Some(Value::Array(_) | Value::Object(_)) => {
                        warnings.push(format!(
                            "{}:{line_no}: non-scalar value for \"CPUQuota\" not supported in TOML; entry skipped",
                            path.display()
                        ));
                        return;
                    }
                    Some(_) => {
                        warnings.push(format!(
                            "{}:{line_no}: CPUQuota must be an integer; omitted",
                            path.display()
                        ));
                        None
                    }
                };
                for k in map.keys() {
                    if k != "cgroup" && k != "CPUQuota" {
                        warnings.push(format!(
                            "{}:{line_no}: unknown cgroup key \"{k}\" ignored",
                            path.display()
                        ));
                    }
                }
                cgroups.insert(name.to_string(), cpu_quota);
            } else {
                warnings.push(format!(
                    "{}:{line_no}: unclassified object: expected string name/name_regex, type, or cgroup; skipped",
                    path.display()
                ));
            }
        });
        if entries.is_empty() {
            continue;
        }
        summary.rules += entries.len();
        let rel = path.strip_prefix(from).with_context(|| {
            format!(
                "failed to strip prefix {} from {}",
                from.display(),
                path.display()
            )
        })?;
        let mut out_rel = rel.to_path_buf();
        out_rel.set_extension("toml");
        let out_path = to.join("rules.d").join(out_rel);
        rule_outputs.push((out_path, render_rules_toml(&entries)));
    }

    summary.cgroups = cgroups.len();
    let cgroups_toml = if cgroups.is_empty() {
        None
    } else {
        Some(render_cgroups_toml(&cgroups))
    };

    summary.types = types.len();
    let types_toml = if types.is_empty() {
        None
    } else {
        Some(render_types_toml(&types))
    };

    // Plan output files.
    let mut planned: Vec<(PathBuf, String)> = Vec::new();
    planned.push((config_out.clone(), config_toml));
    if let Some(content) = cgroups_toml {
        planned.push((to.join("cgroups.toml"), content));
    }
    if let Some(content) = types_toml {
        planned.push((to.join("types.toml"), content));
    }
    planned.extend(rule_outputs);

    summary.files_written = planned.len();

    if dry_run {
        return Ok(summary);
    }

    if !force
        && let Some((existing, _)) = planned.iter().find(|(p, _)| p.exists()) {
            bail!(
                "refusing to overwrite existing {} (pass --force to overwrite)",
                existing.display()
            );
        }

    // Write all files atomically.
    for (path, content) in &planned {
        write_atomic(path, content)?;
    }

    // Post-migration validation using the same loader as `aranicy lint`.
    let paths = Paths {
        config: config_out,
        config_dir: to.to_path_buf(),
    };
    let (loaded_cfg, loaded_rules) = load::load_all(&paths)
        .with_context(|| format!("post-migration validation failed for {}", to.display()))?;
    let mut lint_warnings = Vec::new();
    for w in &loaded_cfg.warnings {
        if w.contains("not found; using defaults") {
            continue;
        }
        lint_warnings.push(format!("config: {w}"));
    }
    for w in &loaded_rules.warnings {
        lint_warnings.push(format!("{}:{}: {}", w.file.display(), w.line, w.message));
    }
    if loaded_cfg.rule_load
        && load::rule_count(&loaded_rules) == 0
        && loaded_rules.types.is_empty()
        && loaded_rules.cgroups.is_empty()
    {
        lint_warnings.push(format!(
            "0 rules loaded from {}: this corpus will apply nothing",
            to.display()
        ));
    }
    if !lint_warnings.is_empty() {
        for w in &lint_warnings {
            eprintln!("warning: validate: {w}");
        }
        bail!(
            "migrated output failed lint validation ({} warning{}):\n  {}",
            lint_warnings.len(),
            if lint_warnings.len() == 1 { "" } else { "s" },
            lint_warnings.join("\n  ")
        );
    }

    Ok(summary)
}

fn write_atomic(path: &Path, content: &str) -> Result<()> {
    let parent = path
        .parent()
        .with_context(|| format!("output path has no parent directory: {}", path.display()))?;
    std::fs::create_dir_all(parent)
        .with_context(|| format!("failed to create directory {}", parent.display()))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("output");
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}", std::process::id()));
    if let Err(e) = std::fs::write(&tmp_path, content) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e).with_context(|| format!("failed to write temp file {}", tmp_path.display()));
    }
    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e).with_context(|| {
            format!(
                "failed to rename {} to {}",
                tmp_path.display(),
                path.display()
            )
        });
    }
    Ok(())
}

fn collect_legacy_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries = std::fs::read_dir(dir)
        .with_context(|| format!("failed to read directory {}", dir.display()))?;
    for entry in entries {
        let entry = entry
            .with_context(|| format!("failed to read entry in {}", dir.display()))?;
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            collect_legacy_files(&path, out)?;
            continue;
        }
        if let Some("cgroups" | "types" | "rules") = path.extension().and_then(|e| e.to_str()) {
            out.push(path);
        }
    }
    Ok(())
}

/// First `{` to last `}` on a line, matching `aranicy-rules::parse::extract_span`.
fn extract_span(line: &str) -> Option<&str> {
    let start = line.find('{')?;
    let end = line.rfind('}')?;
    if end < start {
        return None;
    }
    Some(&line[start..=end])
}

fn parse_jsonl_file(
    path: &Path,
    warnings: &mut Vec<String>,
    mut on_obj: impl FnMut(usize, &Map<String, Value>, &mut Vec<String>),
) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            warnings.push(format!("{}: failed to read file: {e}", path.display()));
            return;
        }
    };
    for (idx, raw) in text.split('\n').enumerate() {
        let line_no = idx + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some(span) = extract_span(raw) else {
            warnings.push(format!(
                "{}:{line_no}: no JSON object span (missing '{{' or '}}'); skipped",
                path.display()
            ));
            continue;
        };
        let value: Value = match serde_json::from_str(span) {
            Ok(v) => v,
            Err(e) => {
                warnings.push(format!(
                    "{}:{line_no}: invalid JSON in span: {e}; skipped",
                    path.display()
                ));
                continue;
            }
        };
        let Value::Object(map) = value else {
            warnings.push(format!(
                "{}:{line_no}: span is not a JSON object; skipped",
                path.display()
            ));
            continue;
        };
        on_obj(line_no, &map, warnings);
    }
}

fn format_json_as_toml_value(v: &Value) -> Option<String> {
    match v {
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(i.to_string())
            } else if let Some(u) = n.as_u64() {
                Some(u.to_string())
            } else {
                n.as_f64().map(|f| toml::Value::Float(f).to_string())
            }
        }
        Value::String(s) => Some(toml::Value::String(s.clone()).to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

fn render_cgroups_toml(cgroups: &BTreeMap<String, Option<i64>>) -> String {
    let mut out = String::new();
    for (idx, (name, cpu_quota)) in cgroups.iter().enumerate() {
        if idx > 0 {
            writeln!(out).unwrap();
        }
        writeln!(out, "[cgroups.{}]", toml_key(name)).unwrap();
        if let Some(q) = cpu_quota {
            writeln!(out, "cpu_quota = {q}").unwrap();
        }
    }
    out
}

fn render_types_toml(types: &BTreeMap<String, Map<String, Value>>) -> String {
    let mut out = String::new();
    for (idx, (name, fields)) in types.iter().enumerate() {
        if idx > 0 {
            writeln!(out).unwrap();
        }
        writeln!(out, "[types.{}]", toml_key(name)).unwrap();
        for key in POLICY_KEY_ORDER {
            if let Some(val) = fields.get(*key)
                && let Some(rendered) = format_json_as_toml_value(val) {
                    writeln!(out, "{} = {rendered}", toml_key(key)).unwrap();
                }
        }
    }
    out
}

fn render_rules_toml(entries: &[Map<String, Value>]) -> String {
    let mut out = String::new();
    for (idx, fields) in entries.iter().enumerate() {
        if idx > 0 {
            writeln!(out).unwrap();
        }
        writeln!(out, "[[rule]]").unwrap();
        for key in RULE_KEY_ORDER {
            if let Some(val) = fields.get(*key)
                && let Some(rendered) = format_json_as_toml_value(val) {
                    writeln!(out, "{} = {rendered}", toml_key(key)).unwrap();
                }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use aranicy_model::{IoClass, SchedPolicy};
    use aranicy_rules::{load_dir, LoadOptions};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let base = std::env::var_os("CARGO_TARGET_TMPDIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp")
                });
            let dir = base.join(format!("aranicy-migrate-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn migrates_legacy_corpus_and_roundtrips_through_loaders() {
        let src_dir = TempDir::new("src");
        let dst_dir = TempDir::new("dst");
        let src = src_dir.path();
        let dst = dst_dir.path();

        std::fs::create_dir_all(src.join("00-default")).unwrap();
        std::fs::write(
            src.join("ananicy.conf"),
            "check_freq = 42\nloglevel = warn\nbias_enable = false\n",
        )
        .unwrap();
        std::fs::write(
            src.join("00-cgroups.cgroups"),
            "# cgroups\n\
             {\"cgroup\": \"cpu80\", \"CPUQuota\": 80}\n\
             {\"cgroup\": \"special.name\", \"CPUQuota\": 50}\n",
        )
        .unwrap();
        std::fs::write(
            src.join("00-types.types"),
            "# types\n\
             {\"type\": \"Doc-View\", \"nice\": -5, \"latency_nice\": 0, \"sched\": \"rr\", \"rtprio\": 10, \"ioclass\": \"best-effort\", \"ionice\": 0, \"oom_score_adj\": -100, \"cgroup\": \"cpu80\", \"autogroup\": 0, \"bias\": true}\n\
             {\"type\": \"Type With Space\", \"nice\": 5}\n",
        )
        .unwrap();
        std::fs::write(
            src.join("00-default/app.rules"),
            "# browsers\n\
             {\"name\": \"firefox\", \"type\": \"Doc-View\", \"nice\": -7}\n\
             not valid json line\n",
        )
        .unwrap();
        std::fs::write(
            src.join("10-local.rules"),
            "{\"name_regex\": \"^my-worker\", \"type\": \"Type With Space\"}\n",
        )
        .unwrap();

        let summary = migrate_dir(src, dst, false, false).unwrap();
        assert_eq!(summary.cgroups, 2);
        assert_eq!(summary.types, 2);
        assert_eq!(summary.rules, 2);
        assert_eq!(summary.files_written, 5);
        assert!(dst.join("config.toml").is_file());
        assert!(dst.join("cgroups.toml").is_file());
        assert!(dst.join("types.toml").is_file());
        assert!(dst.join("rules.d/00-default/app.toml").is_file());
        assert!(dst.join("rules.d/10-local.toml").is_file());
        // Invalid line warned without aborting.
        assert!(summary.warnings.iter().any(|w| w.contains("no JSON object span")));

        // Verify Config::load round-trip.
        let cfg = Config::load(&dst.join("config.toml")).unwrap();
        assert_eq!(cfg.check_freq, 42);
        assert_eq!(cfg.loglevel, "warn");
        assert!(!cfg.bias_enable);

        // Verify aranicy_rules::load_dir round-trip.
        let rules = load_dir(dst, &LoadOptions::default()).unwrap();
        assert_eq!(rules.cgroups.len(), 2);
        assert_eq!(rules.cgroups.get("cpu80").unwrap().cpu_quota_pct, Some(80));
        assert_eq!(
            rules.cgroups.get("special.name").unwrap().cpu_quota_pct,
            Some(50)
        );
        assert_eq!(rules.types.len(), 2);
        assert!(rules.types.contains_key("Doc-View"));
        assert!(rules.types.contains_key("Type With Space"));

        let (ff, _) = rules.lookup("firefox").expect("firefox rule missing");
        assert_eq!(ff.nice, Some(-7));
        assert_eq!(ff.latency_nice, Some(0));
        assert_eq!(ff.sched, Some(SchedPolicy::Rr));
        assert_eq!(ff.rtprio, Some(10));
        assert_eq!(ff.ioclass, Some(IoClass::BestEffort));
        assert_eq!(ff.ionice, Some(0));
        assert_eq!(ff.oom_score_adj, Some(-100));
        assert_eq!(ff.cgroup.as_deref(), Some("cpu80"));
        assert_eq!(ff.autogroup, Some(0));
        assert_eq!(ff.bias, Some(true));

        let (mw, _) = rules
            .lookup("my-worker-1")
            .expect("regex rule missing");
        assert_eq!(mw.nice, Some(5));
    }

    #[test]
    fn dry_run_writes_nothing() {
        let src_dir = TempDir::new("dry-src");
        let dst_dir = TempDir::new("dry-dst");
        let src = src_dir.path();
        let dst = dst_dir.path();
        let _ = std::fs::remove_dir_all(dst);

        std::fs::write(
            src.join("10-local.rules"),
            "{\"name\": \"vim\", \"nice\": -1}\n",
        )
        .unwrap();

        let summary = migrate_dir(src, dst, true, false).unwrap();
        assert_eq!(summary.rules, 1);
        assert!(!dst.exists());
    }

    #[test]
    fn refuses_overwrite_without_force_and_succeeds_with_force() {
        let src_dir = TempDir::new("ow-src");
        let dst_dir = TempDir::new("ow-dst");
        let src = src_dir.path();
        let dst = dst_dir.path();

        std::fs::write(
            src.join("10-local.rules"),
            "{\"name\": \"vim\", \"nice\": -1}\n",
        )
        .unwrap();
        std::fs::write(dst.join("config.toml"), "# existing\n").unwrap();

        let err = migrate_dir(src, dst, false, false).unwrap_err();
        assert!(err.to_string().contains("refusing to overwrite"));

        let summary = migrate_dir(src, dst, false, true).unwrap();
        assert_eq!(summary.rules, 1);
        assert!(dst.join("rules.d/10-local.toml").is_file());
    }

    #[test]
    fn refuses_overwrite_of_types_or_rules_when_config_absent() {
        let src_dir = TempDir::new("ow-other-src");
        let dst_dir = TempDir::new("ow-other-dst");
        let src = src_dir.path();
        let dst = dst_dir.path();

        std::fs::write(
            src.join("00-types.types"),
            "{\"type\": \"BG\", \"nice\": 10}\n",
        )
        .unwrap();
        std::fs::write(
            src.join("10-local.rules"),
            "{\"name\": \"vim\", \"nice\": -1}\n",
        )
        .unwrap();

        // Existing types.toml without config.toml.
        std::fs::write(dst.join("types.toml"), "# existing types\n").unwrap();
        let err = migrate_dir(src, dst, false, false).unwrap_err();
        assert!(err.to_string().contains("types.toml"));
        assert!(!dst.join("config.toml").exists());

        // Existing rules.d/10-local.toml without config.toml or types.toml.
        std::fs::remove_file(dst.join("types.toml")).unwrap();
        std::fs::create_dir_all(dst.join("rules.d")).unwrap();
        std::fs::write(dst.join("rules.d/10-local.toml"), "# existing rule\n").unwrap();
        let err = migrate_dir(src, dst, false, false).unwrap_err();
        assert!(err.to_string().contains("10-local.toml"));
        assert!(!dst.join("config.toml").exists());
    }

    #[test]
    fn classifies_type_inside_rules_file_into_types_toml() {
        let src_dir = TempDir::new("classify-src");
        let dst_dir = TempDir::new("classify-dst");
        let src = src_dir.path();
        let dst = dst_dir.path();

        std::fs::write(
            src.join("mixed.rules"),
            "{\"type\": \"InlineType\", \"nice\": 7}\n\
             {\"name\": \"worker\", \"type\": \"InlineType\"}\n",
        )
        .unwrap();

        let summary = migrate_dir(src, dst, false, false).unwrap();
        assert_eq!(summary.types, 1);
        assert_eq!(summary.rules, 1);
        assert!(dst.join("types.toml").is_file());
        let types_content = std::fs::read_to_string(dst.join("types.toml")).unwrap();
        assert!(types_content.contains("InlineType"));

        let rules = load_dir(dst, &LoadOptions::default()).unwrap();
        let (worker, _) = rules.lookup("worker").expect("worker rule missing");
        assert_eq!(worker.nice, Some(7));
    }

    #[test]
    fn non_scalar_rule_value_warns_and_skips_entry() {
        let src_dir = TempDir::new("nonscalar-src");
        let dst_dir = TempDir::new("nonscalar-dst");
        let src = src_dir.path();
        let dst = dst_dir.path();

        std::fs::write(
            src.join("bad.rules"),
            "{\"name\": \"bad-arr\", \"nice\": [1, 2]}\n\
             {\"name\": \"bad-obj\", \"cpuset\": {\"a\": 1}}\n\
             {\"name\": \"good\", \"nice\": 5}\n",
        )
        .unwrap();

        let summary = migrate_dir(src, dst, false, false).unwrap();
        assert_eq!(summary.rules, 1);
        assert!(summary.warnings.iter().any(|w| w.contains("non-scalar value for \"nice\"")));
        assert!(summary.warnings.iter().any(|w| w.contains("non-scalar value for \"cpuset\"")));

        let rules_content = std::fs::read_to_string(dst.join("rules.d/bad.toml")).unwrap();
        assert!(!rules_content.contains("bad-arr"));
        assert!(!rules_content.contains("bad-obj"));
        assert!(rules_content.contains("good"));
    }

    #[test]
    fn post_migration_lint_failure_returns_err() {
        let src_dir = TempDir::new("lint-src");
        let dst_dir = TempDir::new("lint-dst");
        let src = src_dir.path();
        let dst = dst_dir.path();

        // Undefined type triggers a lint warning on the generated corpus.
        std::fs::write(
            src.join("10-local.rules"),
            "{\"name\": \"orphan\", \"type\": \"NoSuchType\"}\n",
        )
        .unwrap();

        let err = migrate_dir(src, dst, false, false).unwrap_err();
        assert!(
            err.to_string().contains("failed lint validation"),
            "unexpected error: {err}"
        );
    }
}
