pub mod watcher;

pub use watcher::{ConfigWatcher, ReloadOutcome};

use crate::model::ModuleId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Menu bar display style for a module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetStyle {
    #[default]
    Label,
    MiniBar,
    Sparkline,
    Combined,
}

/// Color mode for menu bar metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorMode {
    #[default]
    Monochrome,
    Threshold,
}

/// Formatting options for RAM display in the menu bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RamMenuFormat {
    #[default]
    Percent,
    Gigabytes,
}

/// Formatting options for Disk display in the menu bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiskMenuFormat {
    #[default]
    PercentUsed,
    FreeGb,
    ReadWrite,
}

/// Global application configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub refresh_interval_secs: u64,
    pub popover_refresh_secs: u64,
    pub launch_at_login: bool,
    pub color_mode: ColorMode,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            refresh_interval_secs: 2,
            popover_refresh_secs: 1,
            launch_at_login: false,
            color_mode: ColorMode::Monochrome,
        }
    }
}

/// Per-module configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModuleConfig {
    pub enabled: bool,
    pub widget_style: WidgetStyle,
    pub refresh_interval_secs: Option<u64>,
    pub warning_threshold: f32,
    pub critical_threshold: f32,
    pub show_temp_in_popover: bool,
    pub show_power_in_popover: bool,
    pub show_extra_in_menu_bar: bool,
    pub ram_format: RamMenuFormat,
    pub ram_use_memory_pressure: bool,
    pub disk_format: DiskMenuFormat,
}

impl Default for ModuleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            widget_style: WidgetStyle::Label,
            refresh_interval_secs: None,
            warning_threshold: 70.0,
            critical_threshold: 90.0,
            show_temp_in_popover: true,
            show_power_in_popover: true,
            show_extra_in_menu_bar: false,
            ram_format: RamMenuFormat::Percent,
            ram_use_memory_pressure: false,
            disk_format: DiskMenuFormat::PercentUsed,
        }
    }
}

impl ModuleConfig {
    /// Returns the default configuration tailored for a specific module.
    pub fn default_for(id: ModuleId) -> Self {
        let (warning_threshold, critical_threshold) = match id {
            ModuleId::Cpu | ModuleId::Gpu => (70.0, 90.0),
            ModuleId::Ram => (75.0, 90.0),
            ModuleId::Disk => (80.0, 90.0),
            ModuleId::Battery => (20.0, 10.0),
        };
        Self {
            warning_threshold,
            critical_threshold,
            ..Self::default()
        }
    }
}

/// Root configuration persisted to `config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: GeneralConfig,
    pub module_order: Vec<ModuleId>,
    #[serde(deserialize_with = "deserialize_modules")]
    pub modules: BTreeMap<ModuleId, ModuleConfig>,
}

fn deserialize_modules<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<ModuleId, ModuleConfig>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = BTreeMap::<ModuleId, toml::Table>::deserialize(deserializer)?;
    let mut modules = BTreeMap::new();
    for (id, overrides) in raw {
        let mut merged = match toml::Value::try_from(ModuleConfig::default_for(id)) {
            Ok(toml::Value::Table(table)) => table,
            Ok(_) => {
                return Err(serde::de::Error::custom(
                    "default module config did not serialize to a table",
                ))
            }
            Err(err) => return Err(serde::de::Error::custom(err)),
        };
        for (key, value) in overrides {
            merged.insert(key, value);
        }
        let module = toml::Value::Table(merged)
            .try_into::<ModuleConfig>()
            .map_err(serde::de::Error::custom)?;
        modules.insert(id, module);
    }
    Ok(modules)
}

impl Default for Config {
    fn default() -> Self {
        let mut modules = BTreeMap::new();
        for id in ModuleId::ALL {
            modules.insert(id, ModuleConfig::default_for(id));
        }
        Self {
            general: GeneralConfig::default(),
            module_order: ModuleId::ALL.to_vec(),
            modules,
        }
    }
}

/// Errors returned when loading, parsing, validating, or saving configuration.
#[derive(Debug)]
pub enum ConfigError {
    Io(io::Error),
    Parse(toml::de::Error),
    Validation(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io(err) => write!(f, "config I/O error: {err}"),
            ConfigError::Parse(err) => write!(f, "config TOML parse error: {err}"),
            ConfigError::Validation(msg) => write!(f, "config validation error: {msg}"),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ConfigError::Io(err) => Some(err),
            ConfigError::Parse(err) => Some(err),
            ConfigError::Validation(_) => None,
        }
    }
}

impl From<io::Error> for ConfigError {
    fn from(err: io::Error) -> Self {
        ConfigError::Io(err)
    }
}

impl From<toml::de::Error> for ConfigError {
    fn from(err: toml::de::Error) -> Self {
        ConfigError::Parse(err)
    }
}

impl Config {
    /// Returns the default configuration file path (`~/.config/macstats/config.toml`).
    pub fn default_path() -> PathBuf {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        home.join(".config").join("macstats").join("config.toml")
    }

    /// Validates configuration invariants and normalizes `module_order`.
    pub fn validate(&mut self) -> Result<(), ConfigError> {
        if self.general.refresh_interval_secs < 1 {
            return Err(ConfigError::Validation(
                "general.refresh_interval_secs must be >= 1".to_string(),
            ));
        }
        if self.general.popover_refresh_secs < 1 {
            return Err(ConfigError::Validation(
                "general.popover_refresh_secs must be >= 1".to_string(),
            ));
        }

        for id in ModuleId::ALL {
            self.modules
                .entry(id)
                .or_insert_with(|| ModuleConfig::default_for(id));
        }

        for (&id, module) in &self.modules {
            validate_module(id, module)?;
        }

        let mut normalized = Vec::with_capacity(ModuleId::ALL.len());
        for &id in &self.module_order {
            if !normalized.contains(&id) {
                normalized.push(id);
            }
        }
        for id in ModuleId::ALL {
            if !normalized.contains(&id) {
                normalized.push(id);
            }
        }
        self.module_order = normalized;

        Ok(())
    }

    /// Loads configuration from `path`, or creates and persists the default config if missing.
    pub fn load_or_create(path: &Path) -> Result<Config, ConfigError> {
        match fs::read_to_string(path) {
            Ok(contents) => {
                let mut config: Config = toml::from_str(&contents)?;
                config.validate()?;
                Ok(config)
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let mut config = Config::default();
                config.validate()?;
                config.save_atomic(path)?;
                Ok(config)
            }
            Err(err) => Err(ConfigError::Io(err)),
        }
    }

    /// Atomically writes configuration to `path` via a same-directory temp file, fsync, and rename.
    pub fn save_atomic(&self, path: &Path) -> Result<(), ConfigError> {
        static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        fs::create_dir_all(parent)?;

        let contents = toml::to_string_pretty(self)
            .map_err(|err| ConfigError::Validation(format!("failed to serialize config: {err}")))?;

        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("config.toml");
        let tmp_path = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

        let write_result = (|| -> io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            file.write_all(contents.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp_path, path)?;
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(ConfigError::Io(err));
        }

        Ok(())
    }
}

fn validate_module(id: ModuleId, module: &ModuleConfig) -> Result<(), ConfigError> {
    let name = id.display_name();
    if module.refresh_interval_secs.is_some_and(|v| v < 1) {
        return Err(ConfigError::Validation(format!(
            "{name} refresh_interval_secs must be >= 1"
        )));
    }
    if !module.warning_threshold.is_finite() || !module.critical_threshold.is_finite() {
        return Err(ConfigError::Validation(format!(
            "{name} thresholds must be finite numbers"
        )));
    }
    if !(0.0..=100.0).contains(&module.warning_threshold)
        || !(0.0..=100.0).contains(&module.critical_threshold)
    {
        return Err(ConfigError::Validation(format!(
            "{name} thresholds must be within 0.0..=100.0"
        )));
    }
    match id {
        ModuleId::Battery => {
            if module.warning_threshold < module.critical_threshold {
                return Err(ConfigError::Validation(
                    "Battery warning_threshold must be >= critical_threshold".to_string(),
                ));
            }
        }
        ModuleId::Cpu | ModuleId::Gpu | ModuleId::Ram | ModuleId::Disk => {
            if module.warning_threshold > module.critical_threshold {
                return Err(ConfigError::Validation(format!(
                    "{name} warning_threshold must be <= critical_threshold"
                )));
            }
        }
    }
    Ok(())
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
                "macstats_config_test_{}_{}_{}",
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
    fn default_config_roundtrips_toml() {
        let mut cfg = Config::default();
        assert_eq!(cfg.general.refresh_interval_secs, 2);
        assert_eq!(cfg.general.popover_refresh_secs, 1);
        assert_eq!(cfg.general.color_mode, ColorMode::Monochrome);
        assert_eq!(cfg.module_order, ModuleId::ALL.to_vec());
        assert_eq!(cfg.modules.len(), 5);
        assert!(cfg.modules[&ModuleId::Cpu].show_temp_in_popover);
        assert!(cfg.modules[&ModuleId::Cpu].show_power_in_popover);
        assert!(!cfg.modules[&ModuleId::Cpu].show_extra_in_menu_bar);

        cfg.validate().expect("default config should validate");

        let serialized = toml::to_string_pretty(&cfg).expect("serialize default config");
        let mut parsed: Config = toml::from_str(&serialized).expect("deserialize default config");
        parsed.validate().expect("parsed default config should validate");
        assert_eq!(parsed, cfg);
    }

    #[test]
    fn validate_rejects_zero_interval_and_bad_polarities() {
        let mut zero_refresh = Config::default();
        zero_refresh.general.refresh_interval_secs = 0;
        assert!(matches!(
            zero_refresh.validate(),
            Err(ConfigError::Validation(_))
        ));

        let mut zero_popover = Config::default();
        zero_popover.general.popover_refresh_secs = 0;
        assert!(matches!(
            zero_popover.validate(),
            Err(ConfigError::Validation(_))
        ));

        let mut zero_module_interval = Config::default();
        zero_module_interval
            .modules
            .get_mut(&ModuleId::Cpu)
            .unwrap()
            .refresh_interval_secs = Some(0);
        assert!(matches!(
            zero_module_interval.validate(),
            Err(ConfigError::Validation(_))
        ));

        let mut bad_cpu = Config::default();
        let cpu = bad_cpu.modules.get_mut(&ModuleId::Cpu).unwrap();
        cpu.warning_threshold = 95.0;
        cpu.critical_threshold = 70.0;
        assert!(matches!(bad_cpu.validate(), Err(ConfigError::Validation(_))));

        let mut bad_battery = Config::default();
        let battery = bad_battery.modules.get_mut(&ModuleId::Battery).unwrap();
        battery.warning_threshold = 10.0;
        battery.critical_threshold = 25.0;
        assert!(matches!(
            bad_battery.validate(),
            Err(ConfigError::Validation(_))
        ));

        let mut nan_threshold = Config::default();
        nan_threshold
            .modules
            .get_mut(&ModuleId::Gpu)
            .unwrap()
            .warning_threshold = f32::NAN;
        assert!(matches!(
            nan_threshold.validate(),
            Err(ConfigError::Validation(_))
        ));

        let mut out_of_bounds = Config::default();
        out_of_bounds
            .modules
            .get_mut(&ModuleId::Disk)
            .unwrap()
            .critical_threshold = 105.0;
        assert!(matches!(
            out_of_bounds.validate(),
            Err(ConfigError::Validation(_))
        ));
    }

    #[test]
    fn validate_normalizes_duplicate_or_missing_module_order() {
        let mut cfg = Config::default();
        cfg.module_order = vec![ModuleId::Gpu, ModuleId::Gpu, ModuleId::Cpu];
        cfg.validate().expect("normalization should succeed");
        assert_eq!(
            cfg.module_order,
            vec![
                ModuleId::Gpu,
                ModuleId::Cpu,
                ModuleId::Ram,
                ModuleId::Disk,
                ModuleId::Battery,
            ]
        );
    }

    #[test]
    fn atomic_save_survives_overwrite() {
        let dir = TempDir::new("atomic");
        let path = dir.0.join("config.toml");

        let mut first = Config::default();
        first.general.refresh_interval_secs = 3;
        first.save_atomic(&path).expect("first atomic save");

        let mut second = Config::default();
        second.general.refresh_interval_secs = 7;
        second.general.color_mode = ColorMode::Threshold;
        second.save_atomic(&path).expect("second atomic save");

        let entries: Vec<String> = fs::read_dir(&dir.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["config.toml".to_string()]);

        let loaded = Config::load_or_create(&path).expect("reload saved config");
        assert_eq!(loaded, second);
    }

    #[test]
    fn load_or_create_creates_default_and_preserves_broken_file() {
        let dir = TempDir::new("load_or_create");
        let missing_path = dir.0.join("nested").join("config.toml");

        let created = Config::load_or_create(&missing_path).expect("create default config");
        assert_eq!(created, Config::default());
        assert!(missing_path.exists());

        let broken = "general = [broken\n";
        fs::write(&missing_path, broken).expect("overwrite with broken TOML");
        assert!(matches!(
            Config::load_or_create(&missing_path),
            Err(ConfigError::Parse(_))
        ));
        assert_eq!(fs::read_to_string(&missing_path).unwrap(), broken);

        assert!(Config::default_path().ends_with(".config/macstats/config.toml"));
    }

    #[test]
    fn partial_module_tables_keep_per_module_defaults() {
        let partial_toml = r#"
[modules.battery]
enabled = false

[modules.ram]
ram_format = "gigabytes"

[modules.disk]
disk_format = "free_gb"
"#;
        let mut cfg: Config = toml::from_str(partial_toml).expect("parse partial TOML");
        cfg.validate().expect("partial module tables should validate");

        let battery = &cfg.modules[&ModuleId::Battery];
        assert!(!battery.enabled);
        assert_eq!(battery.warning_threshold, 20.0);
        assert_eq!(battery.critical_threshold, 10.0);

        let ram = &cfg.modules[&ModuleId::Ram];
        assert_eq!(ram.ram_format, RamMenuFormat::Gigabytes);
        assert_eq!(ram.warning_threshold, 75.0);
        assert_eq!(ram.critical_threshold, 90.0);

        let disk = &cfg.modules[&ModuleId::Disk];
        assert_eq!(disk.disk_format, DiskMenuFormat::FreeGb);
        assert_eq!(disk.warning_threshold, 80.0);
        assert_eq!(disk.critical_threshold, 90.0);

        assert_eq!(cfg.modules.len(), 5);
    }
}
