//! Config/rules path resolution and the pidfile location.
//!
//! Resolution order (docs/COMPATIBILITY.md): flags > `ARANICY_CONF*` >
//! `ANANICY_RS_CONF*` > `ANANICY_CPP_CONF*` (compat) > defaults. The config
//! file default inside `config_dir` prefers `config.toml` unless only legacy
//! `ananicy.conf` exists there; for the default rules root (`/etc/aranicy`)
//! this resolves to `/etc/aranicy/config.toml`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub const DEFAULT_CONFDIR: &str = "/etc/aranicy";
pub const DEFAULT_RUN_DIR: &str = "/run";

/// Fully resolved daemon input paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// Daemon config file (`config.toml` or legacy `ananicy.conf`).
    pub config: PathBuf,
    /// Rules root (`cgroups.toml`, `types.toml`, `rules.d/**/*.toml`, or legacy
    /// `*.rules` / `*.types` / `*.cgroups`).
    pub config_dir: PathBuf,
}

fn default_config_in(config_dir: &Path) -> PathBuf {
    let toml = config_dir.join("config.toml");
    let legacy = config_dir.join("ananicy.conf");
    if toml.exists() || !legacy.exists() {
        toml
    } else {
        legacy
    }
}

/// Resolve with an injected environment lookup (testable without mutating
/// process env). Precedence per key: CLI flag > `ARANICY_*` > `ANANICY_RS_*`
/// > `ANANICY_CPP_*` > default.
pub fn resolve(
    cli_config: Option<PathBuf>,
    cli_config_dir: Option<PathBuf>,
    env: impl Fn(&str) -> Option<OsString>,
) -> Paths {
    let config_dir = cli_config_dir
        .or_else(|| {
            env("ARANICY_CONFDIR")
                .or_else(|| env("ANANICY_RS_CONFDIR"))
                .or_else(|| env("ANANICY_CPP_CONFDIR"))
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| PathBuf::from(DEFAULT_CONFDIR));
    let config = cli_config
        .or_else(|| {
            env("ARANICY_CONF")
                .or_else(|| env("ANANICY_RS_CONF"))
                .or_else(|| env("ANANICY_CPP_CONF"))
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| default_config_in(&config_dir));
    Paths { config, config_dir }
}

/// Same, reading the real process environment.
pub fn resolve_from_env(cli_config: Option<PathBuf>, cli_config_dir: Option<PathBuf>) -> Paths {
    resolve(cli_config, cli_config_dir, |key| std::env::var_os(key))
}

/// Pidfile location helper (`<run_dir>/aranicy.pid`).
pub fn pidfile_path_in(run_dir: &Path) -> PathBuf {
    run_dir.join("aranicy.pid")
}

/// The daemon's singleton pidfile path.
pub fn pidfile_path() -> PathBuf {
    pidfile_path_in(Path::new(DEFAULT_RUN_DIR))
}

/// Record of the cgroups the daemon created, kept next to the persisted bias
/// history: a cgroup directory is not a package file, so an uninstall must
/// read this list to release what the daemon pinned (see
/// `contrib/aranicy.install`). Default `/var/lib/aranicy/cgroups`; a custom
/// `bias_state_path` moves it, and the package hook then finds nothing.
pub fn cgroup_record_path(bias_state_path: &Path) -> PathBuf {
    bias_state_path.with_file_name("cgroups")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(map: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: Vec<(String, String)> = map
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        move |key: &str| {
            map.iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| OsString::from(v))
        }
    }

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_test_dir(tag: &str) -> TempDir {
        let base = std::env::var_os("CARGO_TARGET_TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("target")
                    .join("test-tmp")
            });
        let dir = base.join(format!("aranicy-paths-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    #[test]
    fn defaults_when_no_flags_or_env() {
        let p = resolve(None, None, env(&[]));
        assert_eq!(p.config_dir, PathBuf::from("/etc/aranicy"));
        assert_eq!(p.config, PathBuf::from("/etc/aranicy/config.toml"));
    }

    #[test]
    fn config_default_follows_rules_root() {
        let p = resolve(None, Some(PathBuf::from("/nonexistent/aranicy-rules")), env(&[]));
        assert_eq!(
            p.config,
            PathBuf::from("/nonexistent/aranicy-rules/config.toml")
        );
    }

    #[test]
    fn config_default_uses_legacy_when_only_ananicy_conf_exists() {
        let dir = temp_test_dir("legacy-only");
        std::fs::write(dir.0.join("ananicy.conf"), "check_freq = 30\n").unwrap();

        let p = resolve(None, Some(dir.0.clone()), env(&[]));
        assert_eq!(p.config, dir.0.join("ananicy.conf"));
    }

    #[test]
    fn config_default_prefers_config_toml_when_both_exist() {
        let dir = temp_test_dir("both-exist");
        std::fs::write(dir.0.join("ananicy.conf"), "check_freq = 30\n").unwrap();
        std::fs::write(dir.0.join("config.toml"), "[daemon]\ncheck_freq = 30\n").unwrap();

        let p = resolve(None, Some(dir.0.clone()), env(&[]));
        assert_eq!(p.config, dir.0.join("config.toml"));
    }

    #[test]
    fn aranicy_env_beats_rs_and_cpp_and_flags_beat_env() {
        let vars = [
            ("ARANICY_CONFDIR", "/aranicy/dir"),
            ("ANANICY_RS_CONFDIR", "/rs/dir"),
            ("ANANICY_CPP_CONFDIR", "/cpp/dir"),
            ("ARANICY_CONF", "/aranicy/conf"),
            ("ANANICY_RS_CONF", "/rs/conf"),
            ("ANANICY_CPP_CONF", "/cpp/conf"),
        ];
        let p = resolve(None, None, env(&vars));
        assert_eq!(p.config_dir, PathBuf::from("/aranicy/dir"));
        assert_eq!(p.config, PathBuf::from("/aranicy/conf"));

        let p = resolve(
            Some(PathBuf::from("/flag/conf")),
            Some(PathBuf::from("/flag/dir")),
            env(&vars),
        );
        assert_eq!(p.config_dir, PathBuf::from("/flag/dir"));
        assert_eq!(p.config, PathBuf::from("/flag/conf"));
    }

    #[test]
    fn rs_env_beats_cpp_env_and_flags_beat_env() {
        let vars = [
            ("ANANICY_RS_CONFDIR", "/rs/dir"),
            ("ANANICY_CPP_CONFDIR", "/cpp/dir"),
            ("ANANICY_RS_CONF", "/rs/conf"),
            ("ANANICY_CPP_CONF", "/cpp/conf"),
        ];
        let p = resolve(None, None, env(&vars));
        assert_eq!(p.config_dir, PathBuf::from("/rs/dir"));
        assert_eq!(p.config, PathBuf::from("/rs/conf"));

        let p = resolve(
            Some(PathBuf::from("/flag/conf")),
            Some(PathBuf::from("/flag/dir")),
            env(&vars),
        );
        assert_eq!(p.config_dir, PathBuf::from("/flag/dir"));
        assert_eq!(p.config, PathBuf::from("/flag/conf"));
    }

    #[test]
    fn cpp_env_is_compat_fallback() {
        let e = env(&[
            ("ANANICY_CPP_CONFDIR", "/cpp/dir"),
            ("ANANICY_CPP_CONF", "/cpp/conf"),
        ]);
        let p = resolve(None, None, e);
        assert_eq!(p.config_dir, PathBuf::from("/cpp/dir"));
        assert_eq!(p.config, PathBuf::from("/cpp/conf"));
    }

    #[test]
    fn pidfile_path_helper() {
        assert_eq!(
            pidfile_path_in(Path::new("/run")),
            PathBuf::from("/run/aranicy.pid")
        );
        assert_eq!(pidfile_path(), PathBuf::from("/run/aranicy.pid"));
    }

    #[test]
    fn the_cgroup_record_sits_next_to_the_bias_history() {
        assert_eq!(
            cgroup_record_path(Path::new("/var/lib/aranicy/bias-state")),
            PathBuf::from("/var/lib/aranicy/cgroups")
        );
    }
}
