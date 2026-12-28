//! TOML parsing for `cgroups.toml`, `types.toml`, and `rules.d/**/*.toml`.
//!
//! Converts each TOML table into a `serde_json::Map<String, Value>` and reuses
//! the exact same field validators (`parse::int_field`, `parse::parse_policy_fields`,
//! `parse::parse_rule_map`) as the JSONL loader so validation and warnings stay
//! identical across both formats.

use crate::{parse, LoadWarning};
use aranicy_model::CgroupDef;
use serde_json::{Map, Number, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

fn toml_value_to_json(v: toml::Value) -> Result<Value, String> {
    Ok(match v {
        toml::Value::String(s) => Value::String(s),
        toml::Value::Integer(i) => Value::Number(Number::from(i)),
        toml::Value::Float(f) => {
            let n = Number::from_f64(f).ok_or_else(|| format!("non-finite float {f}"))?;
            Value::Number(n)
        }
        toml::Value::Boolean(b) => Value::Bool(b),
        toml::Value::Datetime(d) => Value::String(d.to_string()),
        toml::Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(toml_value_to_json(item)?);
            }
            Value::Array(out)
        }
        toml::Value::Table(tbl) => Value::Object(toml_table_to_json_map(tbl)?),
    })
}

fn toml_table_to_json_map(tbl: toml::Table) -> Result<Map<String, Value>, String> {
    let mut map = Map::with_capacity(tbl.len());
    for (k, v) in tbl {
        map.insert(k, toml_value_to_json(v)?);
    }
    Ok(map)
}

fn parse_doc(path: &Path, text: &str, warnings: &mut Vec<LoadWarning>) -> Option<toml::Table> {
    match toml::from_str::<toml::Table>(text) {
        Ok(tbl) => Some(tbl),
        Err(e) => {
            warnings.push(LoadWarning {
                file: path.to_path_buf(),
                line: 0,
                message: format!("invalid TOML: {e}"),
            });
            None
        }
    }
}

/// Parse a `cgroups.toml` (or `cgroups.d/**/*.toml`) file.
///
/// Schema:
/// ```toml
/// [cgroups.<name>]
/// cpu_quota = 80
/// ```
pub(crate) fn parse_cgroups_toml(
    path: &Path,
    text: &str,
    cgroups: &mut BTreeMap<Arc<str>, CgroupDef>,
    warnings: &mut Vec<LoadWarning>,
) {
    let Some(doc) = parse_doc(path, text, warnings) else {
        return;
    };
    for (top_key, top_val) in doc {
        if top_key != "cgroups" {
            warnings.push(LoadWarning {
                file: path.to_path_buf(),
                line: 0,
                message: format!("unknown key \"{top_key}\" ignored"),
            });
            continue;
        }
        let toml::Value::Table(entries) = top_val else {
            warnings.push(LoadWarning {
                file: path.to_path_buf(),
                line: 0,
                message: "\"cgroups\" must be a table".to_string(),
            });
            continue;
        };
        for (name, val) in entries {
            let toml::Value::Table(fields) = val else {
                warnings.push(LoadWarning {
                    file: path.to_path_buf(),
                    line: 0,
                    message: format!("cgroups.{name}: must be a table"),
                });
                continue;
            };
            let map = match toml_table_to_json_map(fields) {
                Ok(m) => m,
                Err(e) => {
                    warnings.push(LoadWarning {
                        file: path.to_path_buf(),
                        line: 0,
                        message: format!("cgroups.{name}: {e}"),
                    });
                    continue;
                }
            };
            let cpu_quota_pct = match map.get("cpu_quota") {
                None => None,
                Some(v) => match parse::int_field(v, "cpu_quota", 0, 100) {
                    Ok(n) => n.map(|n| n as u8),
                    Err(e) => {
                        warnings.push(LoadWarning {
                            file: path.to_path_buf(),
                            line: 0,
                            message: format!("cgroups.{name}: {e}"),
                        });
                        continue;
                    }
                },
            };
            for k in map.keys().filter(|k| k.as_str() != "cpu_quota") {
                warnings.push(LoadWarning {
                    file: path.to_path_buf(),
                    line: 0,
                    message: format!("cgroups.{name}: unknown key \"{k}\" ignored"),
                });
            }
            let key: Arc<str> = Arc::from(name);
            cgroups.insert(
                key.clone(),
                CgroupDef {
                    name: key,
                    cpu_quota_pct,
                },
            );
        }
    }
}

/// Parse a `types.toml` (or `types.d/**/*.toml`) file.
///
/// Schema:
/// ```toml
/// [types.<name>]
/// nice = -5
/// ioclass = "best-effort"
/// ionice = 0
/// sched = "rr"
/// oom_score_adj = -100
/// cgroup = "cpu80"
/// ```
pub(crate) fn parse_types_toml(
    path: &Path,
    text: &str,
    types: &mut BTreeMap<Arc<str>, parse::PartialPolicy>,
    warnings: &mut Vec<LoadWarning>,
) {
    let Some(doc) = parse_doc(path, text, warnings) else {
        return;
    };
    for (top_key, top_val) in doc {
        if top_key != "types" {
            warnings.push(LoadWarning {
                file: path.to_path_buf(),
                line: 0,
                message: format!("unknown key \"{top_key}\" ignored"),
            });
            continue;
        }
        let toml::Value::Table(entries) = top_val else {
            warnings.push(LoadWarning {
                file: path.to_path_buf(),
                line: 0,
                message: "\"types\" must be a table".to_string(),
            });
            continue;
        };
        for (name, val) in entries {
            let toml::Value::Table(fields) = val else {
                warnings.push(LoadWarning {
                    file: path.to_path_buf(),
                    line: 0,
                    message: format!("types.{name}: must be a table"),
                });
                continue;
            };
            let map = match toml_table_to_json_map(fields) {
                Ok(m) => m,
                Err(e) => {
                    warnings.push(LoadWarning {
                        file: path.to_path_buf(),
                        line: 0,
                        message: format!("types.{name}: {e}"),
                    });
                    continue;
                }
            };
            match parse::parse_policy_fields(&map, &[]) {
                Ok((partial, notes)) => {
                    for message in notes {
                        warnings.push(LoadWarning {
                            file: path.to_path_buf(),
                            line: 0,
                            message: format!("types.{name}: {message}"),
                        });
                    }
                    types.insert(Arc::from(name), partial);
                }
                Err(e) => {
                    warnings.push(LoadWarning {
                        file: path.to_path_buf(),
                        line: 0,
                        message: format!("types.{name}: {e}"),
                    });
                }
            }
        }
    }
}

/// Parse a `rules.d/**/*.toml` file.
///
/// Schema:
/// ```toml
/// [[rule]]
/// name = "firefox"
/// type = "Doc-View"
/// ```
pub(crate) fn parse_rules_toml(
    path: &Path,
    text: &str,
    drafts: &mut Vec<parse::RuleDraft>,
    warnings: &mut Vec<LoadWarning>,
) {
    let Some(doc) = parse_doc(path, text, warnings) else {
        return;
    };
    for (top_key, top_val) in doc {
        if top_key != "rule" {
            warnings.push(LoadWarning {
                file: path.to_path_buf(),
                line: 0,
                message: format!("unknown key \"{top_key}\" ignored"),
            });
            continue;
        }
        let toml::Value::Array(entries) = top_val else {
            warnings.push(LoadWarning {
                file: path.to_path_buf(),
                line: 0,
                message: "\"rule\" must be an array of tables ([[rule]])".to_string(),
            });
            continue;
        };
        for (idx, val) in entries.into_iter().enumerate() {
            let toml::Value::Table(fields) = val else {
                warnings.push(LoadWarning {
                    file: path.to_path_buf(),
                    line: 0,
                    message: format!("rule[{idx}]: must be a table"),
                });
                continue;
            };
            let map = match toml_table_to_json_map(fields) {
                Ok(m) => m,
                Err(e) => {
                    warnings.push(LoadWarning {
                        file: path.to_path_buf(),
                        line: 0,
                        message: format!("rule[{idx}]: {e}"),
                    });
                    continue;
                }
            };
            match parse::parse_rule_map(&map) {
                Ok((mut draft, notes)) => {
                    for message in notes {
                        warnings.push(LoadWarning {
                            file: path.to_path_buf(),
                            line: 0,
                            message,
                        });
                    }
                    if draft.name.is_none() && draft.pattern.is_none() {
                        warnings.push(LoadWarning {
                            file: path.to_path_buf(),
                            line: 0,
                            message: format!(
                                "rule[{idx}]: expected string name or name_regex"
                            ),
                        });
                        continue;
                    }
                    if let Some(pattern) = &draft.pattern {
                        match regex::Regex::new(pattern) {
                            Ok(re) => draft.regex = Some(re),
                            Err(e) => warnings.push(LoadWarning {
                                file: path.to_path_buf(),
                                line: 0,
                                message: format!("invalid name_regex \"{pattern}\": {e}"),
                            }),
                        }
                    }
                    draft.file = path.to_path_buf();
                    draft.line = 0;
                    drafts.push(draft);
                }
                Err(e) => {
                    warnings.push(LoadWarning {
                        file: path.to_path_buf(),
                        line: 0,
                        message: format!("rule[{idx}]: {e}"),
                    });
                }
            }
        }
    }
}
