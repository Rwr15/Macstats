use std::mem::MaybeUninit;

use crate::collectors::{CollectorError, MachHost, MetricCollector, SysctlInfo};
use crate::model::RamSample;

fn query_page_size() -> u64 {
    // SAFETY: `sysconf(_SC_PAGESIZE)` has no preconditions.
    let sc = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if sc > 0 {
        return sc as u64;
    }
    // SAFETY: `vm_page_size` is initialized by libSystem at process start.
    unsafe { libc::vm_page_size as u64 }
}

/// Polls system memory breakdown via Mach `host_statistics64`.
pub struct RamCollector {
    host: MachHost,
    page_size: u64,
}

impl Default for RamCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl RamCollector {
    pub fn new() -> Self {
        Self {
            host: MachHost::open(),
            page_size: query_page_size(),
        }
    }
}

impl MetricCollector for RamCollector {
    type Sample = RamSample;

    fn collect(&mut self) -> Result<Self::Sample, CollectorError> {
        if self.page_size == 0 {
            return Err(CollectorError::Unavailable("invalid page size"));
        }
        let total_bytes =
            SysctlInfo::memsize_bytes().ok_or(CollectorError::Unavailable("hw.memsize"))?;

        let mut stats = MaybeUninit::<libc::vm_statistics64>::uninit();
        let mut count = libc::HOST_VM_INFO64_COUNT;
        // SAFETY: `stats` has room for `HOST_VM_INFO64_COUNT` `integer_t` elements and is only
        // assumed initialized on `KERN_SUCCESS`.
        let kr = unsafe {
            libc::host_statistics64(
                self.host.raw(),
                libc::HOST_VM_INFO64,
                stats.as_mut_ptr().cast::<libc::integer_t>(),
                &mut count,
            )
        };
        if kr != libc::KERN_SUCCESS {
            return Err(CollectorError::SysCall(kr));
        }
        let vm = unsafe { stats.assume_init() };

        let app_bytes = (vm.internal_page_count as u64)
            .saturating_sub(vm.purgeable_count as u64)
            .saturating_mul(self.page_size);
        let wired_bytes = (vm.wire_count as u64).saturating_mul(self.page_size);
        let compressed_bytes = (vm.compressor_page_count as u64).saturating_mul(self.page_size);
        let cached_bytes = (vm.external_page_count as u64)
            .saturating_add(vm.purgeable_count as u64)
            .saturating_mul(self.page_size);
        let used_bytes = app_bytes
            .saturating_add(wired_bytes)
            .saturating_add(compressed_bytes)
            .min(total_bytes);

        Ok(RamSample {
            total_bytes,
            used_bytes,
            app_bytes,
            wired_bytes,
            compressed_bytes,
            cached_bytes,
            swap_used_bytes: SysctlInfo::swap_usage_bytes().unwrap_or(0),
            pressure: SysctlInfo::memory_pressure(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ram_collector_reports_sane_breakdown_on_macos() {
        let mut collector = RamCollector::new();
        let sample = collector.collect().expect("ram sample");
        assert!(sample.total_bytes > 0);
        assert!(sample.used_bytes > 0);
        assert!(sample.used_bytes <= sample.total_bytes);
        let used_pct = sample.used_pct();
        assert!(used_pct.is_finite() && (0.0..=100.0).contains(&used_pct));
        let expected_used = sample
            .app_bytes
            .saturating_add(sample.wired_bytes)
            .saturating_add(sample.compressed_bytes)
            .min(sample.total_bytes);
        assert_eq!(sample.used_bytes, expected_used);
    }
}
