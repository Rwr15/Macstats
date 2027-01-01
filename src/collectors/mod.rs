pub mod battery;
pub mod cpu;
pub mod disk;
pub mod gpu;
pub mod iokit;
pub mod processes;
pub mod ram;
pub mod sysctl;

use std::fmt;
use std::time::{Duration, Instant};

pub use battery::{parse_battery_dict, parse_system_profiler_max_capacity, BatteryCollector};
pub use cpu::{compute_cpu_delta, CpuCollector, CpuPercentBreakdown, CpuTicks};
pub use disk::{compute_throughput_mb_s, DiskCollector};
pub use gpu::{parse_agx_stats, GpuCollector};
pub use iokit::{
    read_agx_performance_stats, read_apple_smart_battery, read_disk_io_totals, IoReportReading,
    IoReportSession, RawBatteryDict, ThermalReader, ThermalReading,
};
pub use processes::{compute_proc_cpu_percent, kill_user_process, KillSignal, ProcessCollector};
pub use ram::RamCollector;
pub use sysctl::SysctlInfo;

use crate::model::{ModuleId, SystemSnapshot};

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

const TOP_PROCESS_LIMIT: usize = 5;
const SHARED_SENSOR_TTL: Duration = Duration::from_millis(200);

/// Bundles all module collectors, history ring buffers, and shared sensor sessions.
pub struct CollectorBundle {
    cpu: CpuCollector,
    gpu: GpuCollector,
    ram: RamCollector,
    disk: DiskCollector,
    battery: BatteryCollector,
    processes: ProcessCollector,
    io_report: Option<IoReportSession>,
    thermal: Option<ThermalReader>,
    last_io_report: Option<IoReportReading>,
    last_thermal: Option<ThermalReading>,
    last_sensor_at: Option<Instant>,
    snapshot: SystemSnapshot,
}

impl Default for CollectorBundle {
    fn default() -> Self {
        Self::new()
    }
}

impl CollectorBundle {
    pub fn new() -> Self {
        Self {
            cpu: CpuCollector::new(),
            gpu: GpuCollector::new(),
            ram: RamCollector::new(),
            disk: DiskCollector::new(),
            battery: BatteryCollector::new(),
            processes: ProcessCollector::new(),
            io_report: IoReportSession::open(),
            thermal: ThermalReader::open(),
            last_io_report: None,
            last_thermal: None,
            last_sensor_at: None,
            snapshot: SystemSnapshot::default(),
        }
    }

    fn sample_shared_sensors(
        &mut self,
        now: Instant,
    ) -> (Option<IoReportReading>, Option<ThermalReading>) {
        let stale = self
            .last_sensor_at
            .map(|prev| now.saturating_duration_since(prev) >= SHARED_SENSOR_TTL)
            .unwrap_or(true);
        if stale {
            self.last_io_report = self.io_report.as_mut().and_then(IoReportSession::sample);
            self.last_thermal = self.thermal.as_ref().map(ThermalReader::read);
            self.last_sensor_at = Some(now);
        }
        (self.last_io_report, self.last_thermal)
    }

    fn refresh_processes(&mut self) {
        let (top_cpu, top_ram) = self.processes.sample_top(TOP_PROCESS_LIMIT);
        self.snapshot.top_cpu_procs = top_cpu;
        self.snapshot.top_ram_procs = top_ram;
    }

    pub fn sample_module(&mut self, id: ModuleId, include_processes: bool) {
        let now = Instant::now();
        match id {
            ModuleId::Cpu => {
                let (io_report, thermal) = self.sample_shared_sensors(now);
                if let Ok(sample) = self
                    .cpu
                    .collect_with_extras(io_report.as_ref(), thermal.as_ref())
                {
                    self.snapshot.cpu_history.push(now, sample.total_pct);
                    self.snapshot.cpu = Some(sample);
                }
                if include_processes {
                    self.refresh_processes();
                }
            }
            ModuleId::Gpu => {
                let (io_report, thermal) = self.sample_shared_sensors(now);
                if let Ok(sample) = self
                    .gpu
                    .collect_with_extras(io_report.as_ref(), thermal.as_ref())
                {
                    if let Some(usage) = sample.usage_pct {
                        self.snapshot.gpu_history.push(now, usage);
                    }
                    self.snapshot.gpu = Some(sample);
                }
            }
            ModuleId::Ram => {
                if let Ok(sample) = self.ram.collect() {
                    self.snapshot.ram_history.push(now, sample.used_pct());
                    self.snapshot.ram = Some(sample);
                }
                if include_processes {
                    self.refresh_processes();
                }
            }
            ModuleId::Disk => {
                if let Ok(sample) = self.disk.collect() {
                    self.snapshot.disk_history.push(now, sample.used_pct());
                    self.snapshot
                        .disk_read_history
                        .push(now, sample.read_mb_s as f32);
                    self.snapshot
                        .disk_write_history
                        .push(now, sample.write_mb_s as f32);
                    self.snapshot.disk = Some(sample);
                }
            }
            ModuleId::Battery => match self.battery.collect() {
                Ok(sample) => {
                    self.snapshot.battery_history.push(now, sample.percent);
                    self.snapshot.battery = Some(sample);
                }
                Err(_) => {
                    self.snapshot.battery = None;
                }
            },
        }
    }

    pub fn snapshot(&self) -> SystemSnapshot {
        self.snapshot.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collector_bundle_skips_processes_when_flag_false() {
        let mut bundle = CollectorBundle::new();
        bundle.sample_module(ModuleId::Cpu, false);
        let snap = bundle.snapshot();
        assert!(snap.cpu.is_some());
        assert!(!snap.cpu_history.is_empty());
        assert!(snap.top_cpu_procs.is_empty());
        assert!(snap.top_ram_procs.is_empty());

        bundle.sample_module(ModuleId::Cpu, true);
        let snap_with_procs = bundle.snapshot();
        assert!(!snap_with_procs.top_ram_procs.is_empty());
    }
}
