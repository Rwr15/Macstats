pub mod iokit;
pub mod sysctl;

use std::fmt;

pub use iokit::{
    read_agx_performance_stats, read_apple_smart_battery, read_disk_io_totals, IoReportReading,
    IoReportSession, RawBatteryDict, ThermalReader, ThermalReading,
};
pub use sysctl::SysctlInfo;

/// Errors returned by metric collectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectorError {
    Unavailable(&'static str),
    SysCall(i32),
}

impl fmt::Display for CollectorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CollectorError::Unavailable(msg) => write!(f, "collector unavailable: {msg}"),
            CollectorError::SysCall(code) => write!(f, "system call failed with code {code}"),
        }
    }
}

impl std::error::Error for CollectorError {}

/// Common interface implemented by polling metric collectors.
pub trait MetricCollector {
    type Sample;

    fn collect(&mut self) -> Result<Self::Sample, CollectorError>;
}
