use std::ffi::CStr;
use std::mem::{self, MaybeUninit};
use std::ptr;

use crate::model::MemoryPressure;

/// Thin wrapper over macOS `sysctlbyname` queries.
pub struct SysctlInfo;

impl SysctlInfo {
    /// Total physical RAM in bytes (`hw.memsize`).
    pub fn memsize_bytes() -> Option<u64> {
        sysctl_read::<u64>(c"hw.memsize").filter(|&bytes| bytes > 0)
    }

    /// Logical performance core count (`hw.perflevel0.logicalcpu`).
    pub fn perf_core_count() -> Option<usize> {
        sysctl_read_positive_count(c"hw.perflevel0.logicalcpu")
    }

    /// Logical efficiency core count (`hw.perflevel1.logicalcpu`).
    pub fn eff_core_count() -> Option<usize> {
        sysctl_read_positive_count(c"hw.perflevel1.logicalcpu")
    }

    /// Swap space currently in use in bytes (`vm.swapusage`).
    pub fn swap_usage_bytes() -> Option<u64> {
        sysctl_read::<libc::xsw_usage>(c"vm.swapusage").map(|usage| usage.xsu_used)
    }

    /// Kernel memory pressure level (`kern.memorystatus_vm_pressure_level`).
    pub fn memory_pressure() -> MemoryPressure {
        match sysctl_read::<libc::c_int>(c"kern.memorystatus_vm_pressure_level") {
            Some(2) => MemoryPressure::Warning,
            Some(4) => MemoryPressure::Critical,
            _ => MemoryPressure::Normal,
        }
    }
}

fn sysctl_read_positive_count(name: &CStr) -> Option<usize> {
    sysctl_read::<libc::c_int>(name)
        .filter(|&count| count > 0)
        .map(|count| count as usize)
}

fn sysctl_read<T: Copy>(name: &CStr) -> Option<T> {
    let mut value = MaybeUninit::<T>::uninit();
    let mut size = mem::size_of::<T>();
    // SAFETY: `name` is a valid NUL-terminated C string, `value` is writable for `size` bytes,
    // and `oldp` is only assumed initialized when sysctlbyname succeeds with exact size match.
    let status = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            value.as_mut_ptr().cast::<libc::c_void>(),
            &mut size,
            ptr::null_mut(),
            0,
        )
    };
    if status == 0 && size == mem::size_of::<T>() {
        Some(unsafe { value.assume_init() })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sysctl_reads_nonzero_memsize_and_core_counts() {
        let mem = SysctlInfo::memsize_bytes().unwrap_or(0);
        let cores = SysctlInfo::perf_core_count().unwrap_or(0)
            + SysctlInfo::eff_core_count().unwrap_or(0);
        assert!(mem > 0, "expected positive hw.memsize, got {mem}");
        assert!(cores > 0, "expected positive P+E core count, got {cores}");
    }

    #[test]
    fn sysctl_swap_and_pressure_succeed_without_panic() {
        assert!(SysctlInfo::swap_usage_bytes().is_some());
        let _ = SysctlInfo::memory_pressure();
    }
}
