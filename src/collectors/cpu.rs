use std::mem;
use std::ptr;

use crate::collectors::{CollectorError, IoReportReading, MachHost, SysctlInfo, ThermalReading};
use crate::model::CpuSample;

const IDLE_BREAKDOWN: CpuPercentBreakdown = CpuPercentBreakdown {
    total_pct: 0.0,
    user_pct: 0.0,
    sys_pct: 0.0,
    idle_pct: 100.0,
};

/// Cumulative CPU tick counters for one core or aggregated cluster.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTicks {
    pub user: u64,
    pub system: u64,
    pub idle: u64,
    pub nice: u64,
}

/// CPU utilization percentages computed from two tick snapshots.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CpuPercentBreakdown {
    pub total_pct: f32,
    pub user_pct: f32,
    pub sys_pct: f32,
    pub idle_pct: f32,
}

/// Computes CPU utilization percentages between `prev` and `curr` ticks.
///
/// Any counter regression, wrap-around, or zero total delta clamps cleanly to idle `100.0%`.
pub fn compute_cpu_delta(prev: CpuTicks, curr: CpuTicks) -> CpuPercentBreakdown {
    let (Some(du), Some(ds), Some(di), Some(dn)) = (
        curr.user.checked_sub(prev.user),
        curr.system.checked_sub(prev.system),
        curr.idle.checked_sub(prev.idle),
        curr.nice.checked_sub(prev.nice),
    ) else {
        return IDLE_BREAKDOWN;
    };

    let total = du.saturating_add(ds).saturating_add(di).saturating_add(dn);
    if total == 0 {
        return IDLE_BREAKDOWN;
    }

    let user = du.saturating_add(dn);
    let busy = user.saturating_add(ds);
    let denom = total as f64;
    let pct = |ticks: u64| ((ticks as f64 / denom) * 100.0).clamp(0.0, 100.0) as f32;

    CpuPercentBreakdown {
        total_pct: pct(busy),
        user_pct: pct(user),
        sys_pct: pct(ds),
        idle_pct: pct(di),
    }
}

fn sum_ticks(slice: &[CpuTicks]) -> CpuTicks {
    slice.iter().fold(CpuTicks::default(), |acc, t| CpuTicks {
        user: acc.user.saturating_add(t.user),
        system: acc.system.saturating_add(t.system),
        idle: acc.idle.saturating_add(t.idle),
        nice: acc.nice.saturating_add(t.nice),
    })
}

/// Ensures kernel-allocated `host_processor_info` buffers are always released via `vm_deallocate`.
struct ProcessorInfoBuffer {
    ptr: libc::processor_info_array_t,
    count: libc::mach_msg_type_number_t,
}

impl Drop for ProcessorInfoBuffer {
    fn drop(&mut self) {
        if !self.ptr.is_null() && self.count > 0 {
            let size = (self.count as usize).saturating_mul(mem::size_of::<libc::integer_t>());
            // SAFETY: `self.ptr` and `self.count` came from a successful `host_processor_info` call.
            #[allow(deprecated)]
            unsafe {
                libc::vm_deallocate(
                    libc::mach_task_self(),
                    self.ptr as libc::vm_address_t,
                    size as libc::vm_size_t,
                );
            }
        }
    }
}

fn read_core_ticks(host: libc::mach_port_t) -> Result<Vec<CpuTicks>, CollectorError> {
    let mut cpu_count: libc::natural_t = 0;
    let mut info_ptr: libc::processor_info_array_t = ptr::null_mut();
    let mut info_count: libc::mach_msg_type_number_t = 0;

    // SAFETY: Out pointers are valid writable locals; returned buffer is guarded by `ProcessorInfoBuffer`.
    let kr = unsafe {
        libc::host_processor_info(
            host,
            libc::PROCESSOR_CPU_LOAD_INFO,
            &mut cpu_count,
            &mut info_ptr,
            &mut info_count,
        )
    };
    if kr != libc::KERN_SUCCESS {
        return Err(CollectorError::SysCall(kr));
    }

    let buf = ProcessorInfoBuffer {
        ptr: info_ptr,
        count: info_count,
    };
    if buf.ptr.is_null() || cpu_count == 0 {
        return Err(CollectorError::Unavailable("empty processor load info"));
    }

    let stride = libc::CPU_STATE_MAX as usize;
    let expected = (cpu_count as usize).saturating_mul(stride);
    if (buf.count as usize) < expected {
        return Err(CollectorError::Unavailable("truncated processor load info"));
    }

    // SAFETY: Verified non-null and length >= `expected`.
    let raw = unsafe { std::slice::from_raw_parts(buf.ptr, buf.count as usize) };
    let mut cores = Vec::with_capacity(cpu_count as usize);
    for idx in 0..cpu_count as usize {
        let base = idx * stride;
        // Cast via `u32` so unsigned tick counts >= 2^31 are not sign-extended from `integer_t`.
        cores.push(CpuTicks {
            user: raw[base + libc::CPU_STATE_USER as usize] as u32 as u64,
            system: raw[base + libc::CPU_STATE_SYSTEM as usize] as u32 as u64,
            idle: raw[base + libc::CPU_STATE_IDLE as usize] as u32 as u64,
            nice: raw[base + libc::CPU_STATE_NICE as usize] as u32 as u64,
        });
    }
    Ok(cores)
}

/// Polls per-core CPU load via Mach `host_processor_info`.
pub struct CpuCollector {
    host: MachHost,
    prev_cores: Option<Vec<CpuTicks>>,
    p_core_count: usize,
    e_core_count: usize,
}

impl Default for CpuCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl CpuCollector {
    pub fn new() -> Self {
        Self {
            host: MachHost::open(),
            prev_cores: None,
            p_core_count: SysctlInfo::perf_core_count().unwrap_or(0),
            e_core_count: SysctlInfo::eff_core_count().unwrap_or(0),
        }
    }

    pub fn collect_with_extras(
        &mut self,
        io_report: Option<&IoReportReading>,
        thermal: Option<&ThermalReading>,
    ) -> Result<CpuSample, CollectorError> {
        let curr = read_core_ticks(self.host.raw())?;
        let prev = self
            .prev_cores
            .as_deref()
            .filter(|p| p.len() == curr.len())
            .unwrap_or(&curr);

        let breakdown = compute_cpu_delta(sum_ticks(prev), sum_ticks(&curr));

        // On Apple Silicon (verified on M3), `host_processor_info` orders E-cluster (`cpu0..`)
        // before P-cluster (`cpu{e_count}..`).
        let (e_core_pct, p_core_pct) = if self.e_core_count > 0
            && self.p_core_count > 0
            && self.e_core_count.saturating_add(self.p_core_count) == curr.len()
        {
            let e_end = self.e_core_count;
            let e_pct = compute_cpu_delta(sum_ticks(&prev[..e_end]), sum_ticks(&curr[..e_end]));
            let p_pct = compute_cpu_delta(sum_ticks(&prev[e_end..]), sum_ticks(&curr[e_end..]));
            (Some(e_pct.total_pct), Some(p_pct.total_pct))
        } else {
            (None, None)
        };

        self.prev_cores = Some(curr);

        Ok(CpuSample {
            total_pct: breakdown.total_pct,
            user_pct: breakdown.user_pct,
            sys_pct: breakdown.sys_pct,
            idle_pct: breakdown.idle_pct,
            p_core_pct,
            e_core_pct,
            p_core_mhz: io_report.and_then(|r| r.p_core_freq_mhz),
            e_core_mhz: io_report.and_then(|r| r.e_core_freq_mhz),
            temp_celsius: thermal.and_then(|t| t.cpu_celsius),
            power_watts: io_report.and_then(|r| r.cpu_watts),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn cpu_delta_handles_zero_and_wraparound_without_nan() {
        let same = CpuTicks {
            user: 100,
            system: 50,
            idle: 500,
            nice: 10,
        };
        let zero = compute_cpu_delta(same, same);
        assert!(zero.total_pct.is_finite());
        assert!(zero.user_pct.is_finite());
        assert!(zero.sys_pct.is_finite());
        assert!(zero.idle_pct.is_finite());
        assert_eq!(zero.total_pct, 0.0);
        assert_eq!(zero.idle_pct, 100.0);

        let wrapped = CpuTicks {
            user: 50,
            system: 20,
            idle: 100,
            nice: 0,
        };
        let regressed = compute_cpu_delta(same, wrapped);
        assert!(regressed.total_pct.is_finite());
        assert!(regressed.user_pct.is_finite());
        assert!(regressed.sys_pct.is_finite());
        assert!(regressed.idle_pct.is_finite());
        assert_eq!(regressed.total_pct, 0.0);
        assert_eq!(regressed.idle_pct, 100.0);

        // Partial wrap (only user wrapped below prev) must also clamp safely.
        let partial = CpuTicks {
            user: 50,
            system: 200,
            idle: 600,
            nice: 10,
        };
        let partial_res = compute_cpu_delta(same, partial);
        assert!(partial_res.total_pct.is_finite());
        assert_eq!(partial_res.total_pct, 0.0);
        assert_eq!(partial_res.idle_pct, 100.0);

        let curr = CpuTicks {
            user: 120,
            system: 75,
            idle: 550,
            nice: 15,
        };
        let normal = compute_cpu_delta(same, curr);
        assert!((normal.total_pct - 50.0).abs() < 0.01);
        assert!((normal.user_pct - 25.0).abs() < 0.01);
        assert!((normal.sys_pct - 25.0).abs() < 0.01);
        assert!((normal.idle_pct - 50.0).abs() < 0.01);
    }

    #[test]
    fn cpu_collector_reports_finite_percentages_on_macos() {
        let mut collector = CpuCollector::new();
        let first = collector
            .collect_with_extras(None, None)
            .expect("first cpu sample");
        assert!(first.total_pct.is_finite() && (0.0..=100.0).contains(&first.total_pct));
        assert_eq!(first.total_pct, 0.0);
        assert_eq!(first.idle_pct, 100.0);

        thread::sleep(Duration::from_millis(120));
        let second = collector
            .collect_with_extras(None, None)
            .expect("second cpu sample");
        assert!(second.total_pct.is_finite() && (0.0..=100.0).contains(&second.total_pct));
        assert!(second.user_pct.is_finite() && (0.0..=100.0).contains(&second.user_pct));
        assert!(second.sys_pct.is_finite() && (0.0..=100.0).contains(&second.sys_pct));
        assert!(second.idle_pct.is_finite() && (0.0..=100.0).contains(&second.idle_pct));
        if let Some(p) = second.p_core_pct {
            assert!(p.is_finite() && (0.0..=100.0).contains(&p));
        }
        if let Some(e) = second.e_core_pct {
            assert!(e.is_finite() && (0.0..=100.0).contains(&e));
        }
    }
}
