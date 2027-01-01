pub mod cpu;
pub mod disk;
pub mod iokit;
pub mod processes;
pub mod ram;
pub mod sysctl;

use std::fmt;

pub use cpu::{compute_cpu_delta, CpuCollector, CpuPercentBreakdown, CpuTicks};
pub use disk::{compute_throughput_mb_s, DiskCollector};
pub use iokit::{
    read_agx_performance_stats, read_apple_smart_battery, read_disk_io_totals, IoReportReading,
    IoReportSession, RawBatteryDict, ThermalReader, ThermalReading,
};
pub use processes::{compute_proc_cpu_percent, ProcessCollector};
pub use ram::RamCollector;
pub use sysctl::SysctlInfo;

extern "C" {
    fn mach_port_deallocate(
        task: libc::mach_port_t,
        name: libc::mach_port_t,
    ) -> libc::kern_return_t;
}

/// Owned send right to the Mach host port, released on drop.
pub(crate) struct MachHost(libc::mach_port_t);

impl MachHost {
    pub(crate) fn open() -> Self {
        // SAFETY: `mach_host_self` returns a send right owned by the caller (or 0 on failure).
        #[allow(deprecated)]
        Self(unsafe { libc::mach_host_self() })
    }

    pub(crate) fn raw(&self) -> libc::mach_port_t {
        self.0
    }
}

impl Drop for MachHost {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: `self.0` is an owned send right acquired from `mach_host_self`.
            #[allow(deprecated)]
            unsafe {
                mach_port_deallocate(libc::mach_task_self(), self.0);
            }
        }
    }
}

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
