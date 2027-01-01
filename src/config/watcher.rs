use crate::config::Config;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Result of polling the configuration file for external changes.
#[derive(Debug, Clone, PartialEq)]
pub enum ReloadOutcome {
    Unchanged,
    Reloaded(Config),
    Error(String),
}

/// Polls a config file using `(modified, len)` metadata without external watcher dependencies.
#[derive(Debug)]
pub struct ConfigWatcher {
    path: PathBuf,
    last_stamp: Option<(SystemTime, u64)>,
}

impl ConfigWatcher {
    /// Creates a new watcher for `path`, snapshotting its current metadata if present.
    pub fn new(path: PathBuf) -> Self {
        let last_stamp = read_stamp(&path).ok().flatten();
        Self { path, last_stamp }
    }

    /// Checks whether the watched config file changed and reloads/validates it if needed.
    pub fn poll_reload(&mut self) -> ReloadOutcome {
        let current_stamp = match read_stamp(&self.path) {
            Ok(stamp) => stamp,
            Err(err) => return ReloadOutcome::Error(format!("failed to stat config: {err}")),
        };

        if current_stamp == self.last_stamp {
            return ReloadOutcome::Unchanged;
        }

        let contents = match fs::read_to_string(&self.path) {
            Ok(contents) => contents,
            Err(err) => return ReloadOutcome::Error(format!("failed to read config: {err}")),
        };
        self.last_stamp = current_stamp;

        let mut config: Config = match toml::from_str(&contents) {
            Ok(config) => config,
            Err(err) => return ReloadOutcome::Error(format!("invalid config TOML: {err}")),
        };

        if let Err(err) = config.validate() {
            return ReloadOutcome::Error(err.to_string());
        }

        ReloadOutcome::Reloaded(config)
    }

    /// Updates the watcher's stored stamp after the application writes the config file itself.
    pub fn mark_saved(&mut self) {
        self.last_stamp = read_stamp(&self.path).ok().flatten();
    }
}

fn read_stamp(path: &Path) -> io::Result<Option<(SystemTime, u64)>> {
    match fs::metadata(path) {
        Ok(meta) => Ok(Some((meta.modified()?, meta.len()))),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "macstats_watcher_test_{}_{}_{}",
                prefix,
                std::process::id(),
                seq
            ));
            fs::create_dir_all(&dir).expect("create temp test dir");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn watcher_keeps_last_valid_config_on_broken_toml() {
        let dir = TempDir::new("broken_toml");
        let path = dir.0.join("config.toml");

        let mut watcher = ConfigWatcher::new(path.clone());

        let mut valid = Config::default();
        valid.general.refresh_interval_secs = 4;
        valid.save_atomic(&path).expect("write initial valid config");

        match watcher.poll_reload() {
            ReloadOutcome::Reloaded(cfg) => assert_eq!(cfg, valid),
            other => panic!("expected Reloaded, got {other:?}"),
        }
        assert_eq!(watcher.poll_reload(), ReloadOutcome::Unchanged);

        let broken = "not = [valid toml\n";
        fs::write(&path, broken).expect("write broken TOML");

        match watcher.poll_reload() {
            ReloadOutcome::Error(msg) => assert!(!msg.is_empty()),
            other => panic!("expected Error, got {other:?}"),
        }
        // Broken file on disk must not be overwritten.
        assert_eq!(fs::read_to_string(&path).unwrap(), broken);

        let mut recovered = Config::default();
        recovered.general.refresh_interval_secs = 6;
        recovered.save_atomic(&path).expect("write recovered valid config");

        match watcher.poll_reload() {
            ReloadOutcome::Reloaded(cfg) => assert_eq!(cfg, recovered),
            other => panic!("expected Reloaded after recovery, got {other:?}"),
        }

        // Self-save followed by mark_saved must report Unchanged.
        recovered.general.popover_refresh_secs = 3;
        recovered.save_atomic(&path).expect("self save");
        watcher.mark_saved();
        assert_eq!(watcher.poll_reload(), ReloadOutcome::Unchanged);
    }

    #[cfg(unix)]
    #[test]
    fn watcher_retries_after_transient_read_error_with_same_stamp() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new("read_retry");
        let path = dir.0.join("config.toml");

        let mut watcher = ConfigWatcher::new(path.clone());

        let mut cfg = Config::default();
        cfg.general.refresh_interval_secs = 5;
        cfg.save_atomic(&path).expect("write config");

        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).expect("remove read perms");
        let first = watcher.poll_reload();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("restore read perms");

        match first {
            ReloadOutcome::Error(msg) => assert!(msg.contains("failed to read config"), "{msg}"),
            other => panic!("expected read Error, got {other:?}"),
        }

        match watcher.poll_reload() {
            ReloadOutcome::Reloaded(reloaded) => assert_eq!(reloaded, cfg),
            other => panic!("expected Reloaded on retry, got {other:?}"),
        }
    }
}
