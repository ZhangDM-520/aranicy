//! Rules loading and matching — the ananicy compatibility surface.
//!
//! Compatibility contract (docs/COMPATIBILITY.md) in brief:
//! * `$ARANICY_CONFDIR` (compat: `ANANICY_RS_CONFDIR`/`ANANICY_CPP_CONFDIR`,
//!   default `/etc/aranicy`), scanned recursively; `cgroups.toml`,
//!   `cgroups.d/*.toml`, `types.toml`, `types.d/*.toml`, `rules.d/**/*.toml`,
//!   and legacy `*.rules` / `*.types` / `*.cgroups`, each gated by
//!   `rule_load` / `type_load` / `cgroup_load`.
//! * One JSON object per line ("JSONL"); blank lines and `#` comments skipped;
//!   text from the first `{` to the *last* `}` on the line is parsed (trailing
//!   garbage after `}` is ignored — ananicy-cpp parity); CRLF tolerated; a bad
//!   line logs a warning and is skipped, it does not abort the file.
//! * Classification by content: `name`/`name_regex` → program rule, else
//!   `type` → type rule, else `cgroup` → cgroup definition.
//! * Duplicate `name`: the later-loaded rule replaces outright (no field
//!   merging). Files are loaded in *sorted* path order (determinism superset).
//! * Type merge: rule fields override the referenced type's fields; an
//!   explicit `null` suppresses the type value (RFC 7396 merge_patch
//!   semantics). The result is flattened into [`arany_model::Policy`] once,
//!   at load.
//! * Match key: exact `name` == `basename(/proc/<pid>/exe)` (then
//!   `basename(argv[0])`, then the comm), case-sensitive. Only when no exact
//!   rule matches is `name_regex` tried — unanchored substring semantics,
//!   first match in load order wins. Regexes are compiled ONCE at load
//!   (Phase 0 root cause #1 in docs/BENCHMARKS.md was per-event recompilation
//!   in ananicy-cpp).
//! * `cmdlines` (Python-fork legacy) is accepted and ignored (lint note).

use aranicy_model::{CgroupDef, CpuSet, Policy};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod parse;
mod toml_parse;

/// Host-dependent cpuset resolution: `Ok` when the value maps to CPUs on this
/// host, `Err(reason)` otherwise.
pub type CpusetCheck = fn(&aranicy_model::CpuSet) -> Result<(), String>;

/// Which file kinds to load (ananicy.conf gates).
#[derive(Debug, Clone, Copy)]
pub struct LoadOptions {
    pub rule_load: bool,
    pub type_load: bool,
    pub cgroup_load: bool,
    /// Host-dependent cpuset resolution. The sysfs topology reads live in
    /// `aranicy-apply`, so the loader takes them as a function: `None` means
    /// static checks only, and the daemon passes `resolve_cpuset` so `lint`
    /// warns about an alias *this host* cannot resolve (`big-cores` on a
    /// uniform box, an out-of-range `node-N`), not just the aliases no host
    /// can.
    pub cpuset_check: Option<CpusetCheck>,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self {
            rule_load: true,
            type_load: true,
            cgroup_load: true,
            cpuset_check: None,
        }
    }
}

/// The host-dependent half of the cpuset check (`LoadOptions::cpuset_check`):
/// `None` when this corpus is not being resolved against a host (a pure parse
/// test) or when the value resolves here.
fn host_cpuset_warning(
    file: &std::path::Path,
    line: usize,
    cs: &CpuSet,
    opts: &LoadOptions,
) -> Option<LoadWarning> {
    let check = opts.cpuset_check?;
    match check(cs) {
        Ok(()) => None,
        Err(e) => Some(LoadWarning {
            file: file.to_path_buf(),
            line,
            message: format!(
                "cpuset {} cannot be resolved on this host ({e}); this rule's cpuset \
                 will be rejected at apply time",
                cpuset_label(cs)
            ),
        }),
    }
}

fn cpuset_label(cs: &CpuSet) -> String {
    match cs {
        CpuSet::Alias(a) => format!("alias \"{a}\""),
        CpuSet::Explicit(s) => format!("\"{s}\""),
    }
}

/// Load-time problems that did not abort the load (per-line recovery).
#[derive(Debug)]
pub struct LoadWarning {
    pub file: std::path::PathBuf,
    pub line: usize,
    pub message: String,
}

/// The compiled rule tables. Everything here is immutable after load; reload
/// builds a new `RuleSet` and swaps it in.
pub struct RuleSet {
    /// Exact-name rules (`name` field).
    pub exact: HashMap<Arc<str>, Arc<Policy>>,
    /// Regex rules in load order (`name_regex` field), compiled once. The
    /// middle element is the rule's `name` when present, else the pattern
    /// (stable identity for `log_applied_rule` reporting).
    pub regexes: Vec<(regex::Regex, Arc<str>, Arc<Policy>)>,
    /// Type bundle definitions (`*.types`), flattened without a base.
    /// Extension over the skeleton: kept so `aranicy dump types` can render
    /// them; matching never consults this map (inference is done at load).
    pub types: BTreeMap<Arc<str>, Arc<Policy>>,
    pub cgroups: BTreeMap<Arc<str>, CgroupDef>,
    pub warnings: Vec<LoadWarning>,
}

impl RuleSet {
    pub fn empty() -> Self {
        Self {
            exact: HashMap::new(),
            regexes: Vec::new(),
            types: BTreeMap::new(),
            cgroups: BTreeMap::new(),
            warnings: Vec::new(),
        }
    }

    /// Exact name first (O(1)), then regex list in load order (ananicy-cpp
    /// parity). Returns the policy and which kind of rule matched.
    pub fn lookup(&self, name: &str) -> Option<(&Arc<Policy>, MatchKind)> {
        if let Some(policy) = self.exact.get(name) {
            return Some((policy, MatchKind::Exact));
        }
        self.regexes
            .iter()
            .find(|(re, _, _)| re.is_match(name))
            .map(|(_, _, policy)| (policy, MatchKind::Regex))
    }
}

// Note: there is deliberately no comm-based prescreen. The match key is
// `basename(/proc/<pid>/exe)`, falling back to `basename(argv[0])` and then
// the comm, and `exec -a` lets argv[0] differ from comm entirely (verified: a
// `sleep` process matched a rule named `gsa-smoke-uniq`). Any filter that
// skips name resolution based on comm would silently miss rules, breaking the
// compatibility contract. The hot path instead resolves the name with
// stack-buffered /proc reads (no allocations), then does the O(1) lookup above.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchKind {
    Exact,
    Regex,
}

/// Load every rules file under `dir` (recursive, sorted paths), flattening
/// type inheritance. Warnings are collected, not printed — the caller decides.
///
/// Two passes: every object is parsed first (all type defs and cgroup defs,
/// regardless of which file sorts first), then rules are flattened against the
/// final type table — a rule in `00.rules` can reference a type defined in
/// `99.types`. Parse warnings come first in load order, then type-resolution
/// warnings in load order.
pub fn load_dir(dir: &Path, opts: &LoadOptions) -> std::io::Result<RuleSet> {
    let mut warnings = Vec::new();
    let paths = collect_files(dir, opts, &mut warnings)?;

    let mut types: BTreeMap<Arc<str>, parse::PartialPolicy> = BTreeMap::new();
    let mut cgroups: BTreeMap<Arc<str>, CgroupDef> = BTreeMap::new();
    let mut drafts: Vec<parse::RuleDraft> = Vec::new();

    for (path, kind) in &paths {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) => {
                warnings.push(LoadWarning {
                    file: path.clone(),
                    line: 0,
                    message: format!("failed to read file: {e}"),
                });
                continue;
            }
        };
        match kind {
            FileKind::CgroupsToml => {
                toml_parse::parse_cgroups_toml(path, &text, &mut cgroups, &mut warnings);
                continue;
            }
            FileKind::TypesToml => {
                toml_parse::parse_types_toml(path, &text, &mut types, &mut warnings);
                continue;
            }
            FileKind::RulesToml => {
                toml_parse::parse_rules_toml(path, &text, &mut drafts, &mut warnings);
                continue;
            }
            FileKind::RulesJsonl | FileKind::TypesJsonl | FileKind::CgroupsJsonl => {}
        }
        for (idx, raw) in text.split('\n').enumerate() {
            let line = idx + 1;
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Some(span) = parse::extract_span(raw) else {
                warnings.push(LoadWarning {
                    file: path.clone(),
                    line,
                    message: "no JSON object span (missing '{' or '}')".to_string(),
                });
                continue;
            };
            let value: serde_json::Value = match serde_json::from_str(span) {
                Ok(value) => value,
                Err(e) => {
                    warnings.push(LoadWarning {
                        file: path.clone(),
                        line,
                        message: format!("invalid JSON in span: {e}"),
                    });
                    continue;
                }
            };
            let serde_json::Value::Object(map) = value else {
                warnings.push(LoadWarning {
                    file: path.clone(),
                    line,
                    message: "span is not a JSON object".to_string(),
                });
                continue;
            };
            match parse::classify(&map) {
                Ok((object, notes)) => {
                    for message in notes {
                        warnings.push(LoadWarning {
                            file: path.clone(),
                            line,
                            message,
                        });
                    }
                    match object {
                        parse::Object::Rule(mut draft) => {
                            if let Some(pattern) = &draft.pattern {
                                match regex::Regex::new(pattern) {
                                    Ok(re) => draft.regex = Some(re),
                                    Err(e) => warnings.push(LoadWarning {
                                        file: path.clone(),
                                        line,
                                        message: format!("invalid name_regex \"{pattern}\": {e}"),
                                    }),
                                }
                            }
                            draft.file = path.clone();
                            draft.line = line;
                            drafts.push(draft);
                        }
                        parse::Object::Type { key, partial } => {
                            // Duplicate type keys: later load replaces outright.
                            types.insert(key, partial);
                        }
                        parse::Object::Cgroup(def) => {
                            // Duplicate cgroup keys: later load replaces outright.
                            cgroups.insert(def.name.clone(), def);
                        }
                    }
                }
                Err(message) => warnings.push(LoadWarning {
                    file: path.clone(),
                    line,
                    message,
                }),
            }
        }
    }

    let mut out = RuleSet::empty();
    out.cgroups = cgroups;
    out.types = types
        .iter()
        .map(|(key, partial)| (key.clone(), Arc::new(partial.flatten())))
        .collect();

    let mut resolve_warnings = Vec::new();
    for draft in drafts {
        let base = match &draft.type_ref {
            None => parse::PartialPolicy::default(),
            Some(type_ref) => match types.get(type_ref) {
                Some(partial) => partial.clone(),
                None => {
                    resolve_warnings.push(LoadWarning {
                        file: draft.file.clone(),
                        line: draft.line,
                        message: format!(
                            "unknown type \"{type_ref}\" referenced; rule keeps its own fields"
                        ),
                    });
                    parse::PartialPolicy::default()
                }
            },
        };
        let policy = Arc::new(parse::PartialPolicy::merge(&base, &draft.partial));
        // A rule naming a cgroup nobody defined is a silent no-op at apply
        // time (the assignment fails and is counted, not logged): say it at
        // load, where a corpus author will see it.
        if let Some(cg) = policy.cgroup.as_deref()
            && !out.cgroups.contains_key(cg) {
                resolve_warnings.push(LoadWarning {
                    file: draft.file.clone(),
                    line: draft.line,
                    message: format!(
                        "unknown cgroup {:?} referenced; the assignment will fail at apply time",
                        cg
                    ),
                });
            }
        // A cpuset that cannot resolve is dropped at apply time: the process
        // keeps its affinity and the rejection is only counted. Say it at
        // load, where the corpus author sees it (round-3 ivy-17).
        match policy.cpuset.as_ref() {
            Some(CpuSet::Alias(alias)) if aranicy_model::cpuset_alias_unusable(alias) => {
                resolve_warnings.push(LoadWarning {
                    file: draft.file.clone(),
                    line: draft.line,
                    message: format!(
                        "cpuset alias \"{alias}\" is not usable on any host; this rule's \
                         cpuset will be rejected at apply time"
                    ),
                });
            }
            // Syntax first, then the host: a well-formed list can still name
            // no CPU this machine has online, which `sched_setaffinity`
            // answers with EINVAL — the same silent no-op as an unusable
            // alias, so it needs the same warning.
            Some(cs @ CpuSet::Explicit(list)) => {
                match aranicy_model::parse_cpu_list(list) {
                    Err(e) => resolve_warnings.push(LoadWarning {
                        file: draft.file.clone(),
                        line: draft.line,
                        message: format!(
                            "invalid cpuset \"{list}\" ({e}); this rule's cpuset will be \
                             rejected at apply time"
                        ),
                    }),
                    Ok(_) => resolve_warnings
                        .extend(host_cpuset_warning(&draft.file, draft.line, cs, opts)),
                }
            }
            // Aliases can only be judged against this host's topology — the
            // caller's resolver is the only thing that knows whether one
            // resolves here.
            Some(cs) => resolve_warnings
                .extend(host_cpuset_warning(&draft.file, draft.line, cs, opts)),
            None => {}
        }
        if let Some(name) = &draft.name {
            // The match key is a basename (exe, then argv[0]) or a comm. A comm
            // is the key only when neither of those yields a basename, so a
            // separator-bearing key comes from the kernel-thread shape (never
            // touched), a zombie, or a task whose exe is unreadable and whose
            // argv[0] yields no basename; the name is dead weight for every
            // process whose exe or argv[0] yields a basename.
            //
            // Only when the rule has no *compiled* `name_regex`: with one, the
            // exact key is dead but the definition may still apply through the
            // pattern, and a red `lint` on a working rule is a false alarm. An
            // uncompiled pattern is no such escape (the rule already warns
            // about it), so the dead exact key is still named.
            //
            // What a compiled pattern matches is not decidable from its text
            // (`^(/usr/bin/)?foo$` contains a separator and matches `foo`), so
            // a rule whose pattern also needs one stays silent — a known limit.
            if draft.regex.is_none() && name.contains('/') {
                resolve_warnings.push(LoadWarning {
                    file: draft.file.clone(),
                    line: draft.line,
                    message: format!(
                        "name {name:?} contains a path separator; a match key is a basename \
                         (\"foo\", not \"/usr/bin/foo\") and comm is the key only when neither \
                         exe nor argv[0] yields one, so only a task whose comm is exactly \
                         this string and that yields neither can match this rule"
                    ),
                });
            }
            // Duplicate exact names: later load replaces outright. That is
            // ananicy-cpp parity, but silence is not: a corpus that grew a
            // second definition of the same name is a thing to be told.
            if out.exact.insert(name.clone(), policy.clone()).is_some() {
                resolve_warnings.push(LoadWarning {
                    file: draft.file.clone(),
                    line: draft.line,
                    message: format!(
                        "duplicate name {:?}; this definition replaces the earlier one",
                        name
                    ),
                });
            }
        }
        if let (Some(pattern), Some(re)) = (&draft.pattern, &draft.regex) {
            // Both exact and regex registration when the rule has both keys.
            let label = draft.name.clone().unwrap_or_else(|| pattern.clone());
            out.regexes.push((re.clone(), label, policy));
        }
    }
    warnings.extend(resolve_warnings);
    out.warnings = warnings;
    Ok(out)
}

/// Recursive walk collecting candidate rule files in sorted full-path order.
/// The root walk's errors propagate; nested entry errors degrade to warnings.
fn collect_files(
    dir: &Path,
    opts: &LoadOptions,
    warnings: &mut Vec<LoadWarning>,
) -> std::io::Result<Vec<(PathBuf, FileKind)>> {
    let mut out = Vec::new();
    collect_recursive(dir, dir, true, opts, warnings, &mut out)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn collect_recursive(
    root: &Path,
    dir: &Path,
    top: bool,
    opts: &LoadOptions,
    warnings: &mut Vec<LoadWarning>,
    out: &mut Vec<(PathBuf, FileKind)>,
) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if top => return Err(e),
        Err(e) => {
            warnings.push(LoadWarning {
                file: dir.to_path_buf(),
                line: 0,
                message: format!("cannot read directory: {e}"),
            });
            return Ok(());
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                warnings.push(LoadWarning {
                    file: dir.to_path_buf(),
                    line: 0,
                    message: format!("cannot read directory entry: {e}"),
                });
                continue;
            }
        };
        let path = entry.path();
        // Only real directories are recursed (symlinked dirs are not followed,
        // so a link loop cannot hang the load).
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            collect_recursive(root, &path, false, opts, warnings, out)?;
        } else if let Some(kind) = file_kind(root, &path) {
            let enabled = match kind {
                FileKind::RulesJsonl | FileKind::RulesToml => opts.rule_load,
                FileKind::TypesJsonl | FileKind::TypesToml => opts.type_load,
                FileKind::CgroupsJsonl | FileKind::CgroupsToml => opts.cgroup_load,
            };
            if enabled {
                out.push((path, kind));
            }
        } else if looks_like_a_rule_file(root, &path) {
            // A `.json` corpus or a restored `.bak` next to the live rules is
            // the classic "my rules loaded" false positive: nothing is read and
            // the load still looks healthy. Say it out loud.
            warnings.push(LoadWarning {
                file: path.clone(),
                line: 0,
                message: "skipped: only *.rules /*.types /*.cgroups and cgroups.toml/cgroups.d/*.toml/types.toml/types.d/*.toml/rules.d/**/*.toml are loaded".to_string(),
            });
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileKind {
    RulesJsonl,
    TypesJsonl,
    CgroupsJsonl,
    RulesToml,
    TypesToml,
    CgroupsToml,
}

/// Files a user plausibly believes are loaded although [`file_kind`] rejects
/// them. Scoped deliberately: a README or an editor swap file in the rules
/// directory is not a mistake, a `.json` corpus or a `.rules.bak` restore is.
fn looks_like_a_rule_file(root: &Path, path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if name.starts_with('.') {
        return false;
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if ext == "toml" {
        let rel = path.strip_prefix(root).unwrap_or(path);
        return rel != Path::new("config.toml");
    }
    matches!(ext, "json" | "jsonl" | "bak" | "old") || name.contains(".rules.")
}

fn file_kind(root: &Path, path: &Path) -> Option<FileKind> {
    let ext = path.extension()?.to_str()?;
    match ext {
        "rules" => Some(FileKind::RulesJsonl),
        "types" => Some(FileKind::TypesJsonl),
        "cgroups" => Some(FileKind::CgroupsJsonl),
        "toml" => {
            let rel = path.strip_prefix(root).unwrap_or(path);
            let in_dir = |target: &str| {
                rel.parent().is_some_and(|p| {
                    p.components()
                        .any(|c| c.as_os_str() == std::ffi::OsStr::new(target))
                })
            };
            if rel == Path::new("cgroups.toml") || in_dir("cgroups.d") {
                Some(FileKind::CgroupsToml)
            } else if rel == Path::new("types.toml") || in_dir("types.d") {
                Some(FileKind::TypesToml)
            } else if in_dir("rules.d") {
                Some(FileKind::RulesToml)
            } else {
                None
            }
        }
        _ => None,
    }
}
