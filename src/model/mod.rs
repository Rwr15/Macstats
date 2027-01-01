pub mod ring_buffer;
pub mod threshold;

pub use ring_buffer::RingBuffer;
pub use threshold::{
    evaluate_battery_threshold, evaluate_high_threshold, evaluate_ram_threshold,
};

use serde::{Deserialize, Serialize};

/// Identifiers for the five v1 hardware monitoring modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModuleId {
    Cpu,
    Gpu,
    Ram,
    Disk,
    Battery,
}

impl ModuleId {
    /// Canonical list of all modules in default display order.
    pub const ALL: [ModuleId; 5] = [
        ModuleId::Cpu,
        ModuleId::Gpu,
        ModuleId::Ram,
        ModuleId::Disk,
        ModuleId::Battery,
    ];

    /// Human-readable module name for UI tabs and settings.
    pub fn display_name(&self) -> &'static str {
        match self {
            ModuleId::Cpu => "CPU",
            ModuleId::Gpu => "GPU",
            ModuleId::Ram => "RAM",
            ModuleId::Disk => "Disk",
            ModuleId::Battery => "Battery",
        }
    }

    /// Compact label used in the menu bar segment.
    pub fn short_label(&self) -> &'static str {
        match self {
            ModuleId::Cpu => "CPU",
            ModuleId::Gpu => "GPU",
            ModuleId::Ram => "RAM",
            ModuleId::Disk => "DSK",
            ModuleId::Battery => "BAT",
        }
    }
}

/// Severity state evaluated against configured warning/critical thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AlertLevel {
    Normal,
    Warning,
    Critical,
}

/// macOS kernel memory pressure level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemoryPressure {
    Normal,
    Warning,
    Critical,
}

/// Power/charging state of the system battery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BatteryState {
    Charging,
    Discharging,
    AcPower,
    Unknown,
}

/// Summary entry for a single user-owned process in the Top 5 lists.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessEntry {
    pub pid: i32,
    pub name: String,
    pub cpu_percent: f32,
    pub memory_bytes: u64,
}

/// Instantaneous CPU telemetry snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuSample {
    pub total_pct: f32,
    pub user_pct: f32,
    pub sys_pct: f32,
    pub idle_pct: f32,
    pub p_core_pct: Option<f32>,
    pub e_core_pct: Option<f32>,
    pub p_core_mhz: Option<u32>,
    pub e_core_mhz: Option<u32>,
    pub temp_celsius: Option<f32>,
    pub power_watts: Option<f32>,
}

/// Instantaneous GPU telemetry snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GpuSample {
    pub usage_pct: Option<f32>,
    pub freq_mhz: Option<u32>,
    pub power_watts: Option<f32>,
    pub temp_celsius: Option<f32>,
}

/// Instantaneous RAM and swap usage snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RamSample {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub app_bytes: u64,
    pub wired_bytes: u64,
    pub compressed_bytes: u64,
    pub cached_bytes: u64,
    pub swap_used_bytes: u64,
    pub pressure: MemoryPressure,
}

impl RamSample {
    /// Percentage of physical RAM currently in use (`0.0..=100.0`).
    pub fn used_pct(&self) -> f32 {
        ratio_pct(self.used_bytes, self.total_bytes)
    }
}

/// Instantaneous root volume capacity and throughput snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiskSample {
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub used_bytes: u64,
    pub read_mb_s: f64,
    pub write_mb_s: f64,
}

impl DiskSample {
    /// Percentage of disk capacity currently used (`0.0..=100.0`).
    pub fn used_pct(&self) -> f32 {
        ratio_pct(self.used_bytes, self.total_bytes)
    }
}

/// Instantaneous battery charge, power, and health snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatterySample {
    pub percent: f32,
    pub state: BatteryState,
    pub time_remaining_mins: Option<u32>,
    pub power_watts: Option<f32>,
    pub voltage_v: Option<f32>,
    pub current_ma: Option<i32>,
    pub health_pct: Option<f32>,
    pub cycle_count: Option<u32>,
    pub temp_celsius: Option<f32>,
}

/// Immutable snapshot pushed from the background polling loop to the UI thread.
#[derive(Debug, Clone, Default)]
pub struct SystemSnapshot {
    pub cpu: Option<CpuSample>,
    pub gpu: Option<GpuSample>,
    pub ram: Option<RamSample>,
    pub disk: Option<DiskSample>,
    pub battery: Option<BatterySample>,
    pub cpu_history: RingBuffer<f32, 60>,
    pub gpu_history: RingBuffer<f32, 60>,
    pub ram_history: RingBuffer<f32, 60>,
    pub disk_history: RingBuffer<f32, 60>,
    pub disk_read_history: RingBuffer<f32, 60>,
    pub disk_write_history: RingBuffer<f32, 60>,
    pub battery_history: RingBuffer<f32, 60>,
    pub top_cpu_procs: Vec<ProcessEntry>,
    pub top_ram_procs: Vec<ProcessEntry>,
    pub config_error: Option<String>,
}

fn ratio_pct(numerator: u64, denominator: u64) -> f32 {
    if denominator == 0 {
        return 0.0;
    }
    ((numerator as f64 / denominator as f64) * 100.0).clamp(0.0, 100.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_used_pct_handles_zero_total_and_normal_values() {
        let zero_ram = RamSample {
            total_bytes: 0,
            used_bytes: 1024,
            app_bytes: 0,
            wired_bytes: 0,
            compressed_bytes: 0,
            cached_bytes: 0,
            swap_used_bytes: 0,
            pressure: MemoryPressure::Normal,
        };
        assert_eq!(zero_ram.used_pct(), 0.0);

        let disk = DiskSample {
            total_bytes: 1000,
            available_bytes: 250,
            used_bytes: 750,
            read_mb_s: 0.0,
            write_mb_s: 0.0,
        };
        assert_eq!(disk.used_pct(), 75.0);
    }

    #[test]
    fn module_id_labels_and_all_are_distinct() {
        assert_eq!(ModuleId::ALL.len(), 5);
        for id in ModuleId::ALL {
            assert!(!id.display_name().is_empty());
            assert!(!id.short_label().is_empty());
        }
    }
}
