//! End-to-end CLI tests against the compiled `aranicy` binary.
//!
//! Synthetic fixtures live under `CARGO_TARGET_TMPDIR` (never `/tmp`) and are
//! removed on drop.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let base = std::env::var_os("CARGO_TARGET_TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("target")
                    .join("test-tmp")
            });
        let dir = base.join(format!(
            "cli-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.0.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dir");
        }
        std::fs::write(&path, content).expect("write fixture file");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn run_cli(confdir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_aranicy"))
        .args(args)
        .env("ARANICY_CONFDIR", confdir)
        .env_remove("ARANICY_CONF")
        .env_remove("ANANICY_RS_CONFDIR")
        .env_remove("ANANICY_RS_CONF")
        .env_remove("ANANICY_CPP_CONFDIR")
        .env_remove("ANANICY_CPP_CONF")
        .output()
        .expect("execute aranicy binary")
}

#[test]
fn lint_passes_on_the_shipped_config_directory() {
    let config = repo_root().join("config");
    let out = run_cli(&config, &["lint"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "expected lint to pass on {}\nstdout: {stdout}\nstderr: {stderr}",
        config.display()
    );
    assert!(
        stdout.contains("OK:"),
        "expected OK summary, got stdout={stdout:?} stderr={stderr:?}"
    );
}

#[test]
fn lint_fails_on_an_empty_config_directory() {
    let empty = TempDir::new("empty");
    let out = run_cli(empty.path(), &["lint"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "expected lint to fail on empty dir; stderr={stderr:?}"
    );
    assert!(
        stderr.contains("0 rules loaded"),
        "expected empty-corpus warning, got stderr={stderr:?}"
    );
}

#[test]
fn match_test_reports_known_rule_and_fails_on_unknown_name() {
    let config = repo_root().join("config");

    let hit = run_cli(&config, &["match-test", "brave"]);
    let stdout = String::from_utf8_lossy(&hit.stdout);
    let stderr = String::from_utf8_lossy(&hit.stderr);
    assert!(
        hit.status.success(),
        "expected brave to match\nstdout: {stdout}\nstderr: {stderr}"
    );
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout).expect("match-test stdout is valid JSON");
    assert_eq!(parsed["name"], "brave");
    assert_eq!(parsed["match"], "exact");
    assert!(parsed["policy"].is_object());

    let miss = run_cli(&config, &["match-test", "__aranicy_no_such_process__"]);
    assert!(
        !miss.status.success(),
        "expected unknown process name to exit non-zero"
    );
    assert!(
        String::from_utf8_lossy(&miss.stderr).contains("no rule matches"),
        "expected miss diagnostic on stderr"
    );
}

#[test]
fn dump_commands_emit_valid_json_for_shipped_config() {
    let config = repo_root().join("config");
    for what in ["rules", "types", "cgroups"] {
        let out = run_cli(&config, &["dump", what]);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "dump {what} failed\nstdout: {stdout}\nstderr: {stderr}"
        );
        let val: serde_json::Value =
            serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("dump {what} bad JSON: {e}"));
        match &val {
            serde_json::Value::Array(items) => {
                assert!(!items.is_empty(), "dump {what} returned empty array");
            }
            serde_json::Value::Object(map) => {
                assert!(!map.is_empty(), "dump {what} returned empty object");
            }
            other => panic!("dump {what} returned unexpected JSON: {other}"),
        }
    }
}

#[test]
fn migrate_converts_legacy_fixture_to_a_lint_clean_toml_directory() {
    let legacy = TempDir::new("legacy");
    let toml_out = TempDir::new("migrated");

    legacy.write(
        "00-cgroups.cgroups",
        "{\"cgroup\": \"cpu80\", \"CPUQuota\": 80}\n",
    );
    legacy.write(
        "00-types.types",
        "{\"type\": \"Game\", \"nice\": -5, \"cgroup\": \"cpu80\"}\n",
    );
    legacy.write(
        "00-default/games.rules",
        "{\"name\": \"sample-game\", \"type\": \"Game\"}\n\
         {\"name_regex\": \"^worker-[0-9]+$\", \"nice\": 5}\n",
    );

    let mig = Command::new(env!("CARGO_BIN_EXE_aranicy"))
        .args(["migrate", "--from"])
        .arg(legacy.path())
        .arg("--to")
        .arg(toml_out.path())
        .output()
        .expect("run aranicy migrate");
    let mig_stdout = String::from_utf8_lossy(&mig.stdout);
    let mig_stderr = String::from_utf8_lossy(&mig.stderr);
    assert!(
        mig.status.success(),
        "migrate failed\nstdout: {mig_stdout}\nstderr: {mig_stderr}"
    );

    let lint = run_cli(toml_out.path(), &["lint"]);
    let lint_stdout = String::from_utf8_lossy(&lint.stdout);
    let lint_stderr = String::from_utf8_lossy(&lint.stderr);
    assert!(
        lint.status.success(),
        "migrated TOML failed lint\nstdout: {lint_stdout}\nstderr: {lint_stderr}"
    );
    assert!(
        lint_stdout.contains("OK:"),
        "expected OK summary on migrated corpus, got stdout={lint_stdout:?}"
    );
}
