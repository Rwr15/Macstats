use std::collections::HashMap;
use std::mem::{self, MaybeUninit};
use std::ptr;
use std::time::{Duration, Instant};

use crate::model::ProcessEntry;

const PROC_ALL_PIDS: u32 = 1;
const MIN_PID_BUF_LEN: usize = 64;
const PID_BUF_HEADROOM: usize = 64;

/// Termination signal sent to a user-owned process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillSignal {
    /// Graceful termination (`SIGTERM`).
    Terminate,
    /// Immediate forced kill (`SIGKILL`).
    ForceKill,
}

/// Safely sends `signal` to `pid` only if it is a live, non-system, non-self process owned by the current UID.
pub fn kill_user_process(pid: i32, signal: KillSignal) -> Result<(), String> {
    if pid <= 1 {
        return Err("PID sistem tidak boleh diakhiri".to_string());
    }
    if pid == std::process::id() as i32 {
        return Err("Tidak bisa mengakhiri Macstats sendiri".to_string());
    }

    let mut bsd = MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let expected = mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `bsd` is writable for `expected` bytes.
    let ret = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            bsd.as_mut_ptr().cast::<libc::c_void>(),
            expected,
        )
    };
    if ret != expected {
        return Err(match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::EPERM) => "Hanya proses milik user sendiri yang dapat diakhiri".to_string(),
            _ => "Proses sudah berhenti".to_string(),
        });
    }
    let bsd = unsafe { bsd.assume_init() };
    let uid = unsafe { libc::getuid() };
    if bsd.pbi_uid != uid {
        return Err("Hanya proses milik user sendiri yang dapat diakhiri".to_string());
    }

    let sig = match signal {
        KillSignal::Terminate => libc::SIGTERM,
        KillSignal::ForceKill => libc::SIGKILL,
    };
    // SAFETY: `pid` has been validated > 1, != self, and owned by the current UID.
    if unsafe { libc::kill(pid, sig) } == 0 {
        Ok(())
    } else {
        let err = std::io::Error::last_os_error();
        Err(match err.raw_os_error() {
            Some(libc::ESRCH) => "Proses sudah berhenti".to_string(),
            Some(libc::EPERM) => "Tidak memiliki izin untuk mengakhiri proses ini".to_string(),
            _ => format!("Gagal mengakhiri proses: {err}"),
        })
    }
}

/// Computes single-process CPU utilization percentage from cumulative CPU nanoseconds.
///
/// May exceed `100.0` on multi-threaded processes; zero `dt` or regressions clamp to `0.0`.
pub fn compute_proc_cpu_percent(prev_ns: u64, curr_ns: u64, dt: Duration) -> f32 {
    if dt.is_zero() || curr_ns <= prev_ns {
        return 0.0;
    }
    let dt_ns = dt.as_secs_f64() * 1_000_000_000.0;
    if !dt_ns.is_finite() || dt_ns <= 0.0 {
        return 0.0;
    }
    let pct = ((curr_ns - prev_ns) as f64 / dt_ns) * 100.0;
    if pct.is_finite() && pct >= 0.0 {
        pct as f32
    } else {
        0.0
    }
}

fn ticks_to_ns(ticks: u64, numer: u64, denom: u64) -> u64 {
    if denom == 0 {
        return 0;
    }
    let ns = (ticks as u128).saturating_mul(numer as u128) / (denom as u128);
    ns.min(u64::MAX as u128) as u64
}

#[allow(deprecated)]
fn read_timebase() -> (u64, u64) {
    let mut info = MaybeUninit::<libc::mach_timebase_info>::uninit();
    // SAFETY: `info` is writable; only assumed initialized when return code is `KERN_SUCCESS`.
    let kr = unsafe { libc::mach_timebase_info(info.as_mut_ptr()) };
    if kr == libc::KERN_SUCCESS {
        let tb = unsafe { info.assume_init() };
        if tb.numer > 0 && tb.denom > 0 {
            return (tb.numer as u64, tb.denom as u64);
        }
    }
    (1, 1)
}

fn c_chars_to_nonempty(chars: &[libc::c_char]) -> Option<String> {
    let bytes: Vec<u8> = chars
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    if bytes.is_empty() {
        return None;
    }
    let name = String::from_utf8_lossy(&bytes).trim().to_owned();
    (!name.is_empty()).then_some(name)
}

fn read_process_name(pid: libc::pid_t, bsd: &libc::proc_bsdinfo) -> Option<String> {
    c_chars_to_nonempty(&bsd.pbi_name)
        .or_else(|| c_chars_to_nonempty(&bsd.pbi_comm))
        .or_else(|| {
            let mut buf = [0 as libc::c_char; 64];
            // SAFETY: `buf` is writable for `buf.len()` bytes.
            let len = unsafe {
                libc::proc_name(
                    pid,
                    buf.as_mut_ptr().cast::<libc::c_void>(),
                    buf.len() as u32,
                )
            };
            (len > 0).then(|| c_chars_to_nonempty(&buf)).flatten()
        })
}

fn list_all_pids() -> Vec<libc::pid_t> {
    // SAFETY: Passing null queries the estimated buffer size in bytes.
    let estimated_bytes = unsafe { libc::proc_listpids(PROC_ALL_PIDS, 0, ptr::null_mut(), 0) };
    if estimated_bytes <= 0 {
        return Vec::new();
    }

    let pid_size = mem::size_of::<libc::pid_t>();
    let cap = (estimated_bytes as usize / pid_size)
        .max(MIN_PID_BUF_LEN)
        .saturating_add(PID_BUF_HEADROOM);
    let mut pids = vec![0 as libc::pid_t; cap];
    let buf_bytes = (pids.len().saturating_mul(pid_size)).min(libc::c_int::MAX as usize) as libc::c_int;

    // SAFETY: `pids` is writable for `buf_bytes` bytes.
    let actual_bytes = unsafe {
        libc::proc_listpids(
            PROC_ALL_PIDS,
            0,
            pids.as_mut_ptr().cast::<libc::c_void>(),
            buf_bytes,
        )
    };
    if actual_bytes <= 0 {
        return Vec::new();
    }
    let count = (actual_bytes as usize / pid_size).min(pids.len());
    pids.truncate(count);
    pids
}

/// Samples top CPU and RAM processes owned by the current UID via `libproc`.
pub struct ProcessCollector {
    uid: libc::uid_t,
    timebase_numer: u64,
    timebase_denom: u64,
    // Keyed by `(pid, ri_proc_start_abstime)` to guard against PID reuse.
    prev_times: HashMap<(libc::pid_t, u64), u64>,
    prev_sample_time: Option<Instant>,
}

impl Default for ProcessCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessCollector {
    pub fn new() -> Self {
        let (timebase_numer, timebase_denom) = read_timebase();
        Self {
            // SAFETY: `getuid` has no preconditions.
            uid: unsafe { libc::getuid() },
            timebase_numer,
            timebase_denom,
            prev_times: HashMap::new(),
            prev_sample_time: None,
        }
    }

    /// Returns `(top_cpu, top_ram)` for current-UID processes, each truncated to `limit`.
    pub fn sample_top(&mut self, limit: usize) -> (Vec<ProcessEntry>, Vec<ProcessEntry>) {
        if limit == 0 {
            return (Vec::new(), Vec::new());
        }

        let pids = list_all_pids();
        let now = Instant::now();
        let dt = self
            .prev_sample_time
            .map(|prev| now.saturating_duration_since(prev))
            .unwrap_or(Duration::ZERO);

        let bsd_size = mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let mut next_times = HashMap::with_capacity(self.prev_times.len());
        let mut entries = Vec::with_capacity(pids.len().min(256));

        for pid in pids {
            if pid <= 0 {
                continue;
            }

            let mut bsd_uninit = MaybeUninit::<libc::proc_bsdinfo>::uninit();
            // SAFETY: `bsd_uninit` is writable for `bsd_size` bytes; assumed initialized only on exact size match.
            let bsd_ret = unsafe {
                libc::proc_pidinfo(
                    pid,
                    libc::PROC_PIDTBSDINFO,
                    0,
                    bsd_uninit.as_mut_ptr().cast::<libc::c_void>(),
                    bsd_size,
                )
            };
            if bsd_ret != bsd_size {
                continue;
            }
            let bsd = unsafe { bsd_uninit.assume_init() };
            if bsd.pbi_uid != self.uid {
                continue;
            }

            let mut rusage_uninit = MaybeUninit::<libc::rusage_info_v4>::uninit();
            // SAFETY: `rusage_uninit` holds `rusage_info_v4` matching `RUSAGE_INFO_V4`.
            let ru_ret = unsafe {
                libc::proc_pid_rusage(
                    pid,
                    libc::RUSAGE_INFO_V4,
                    rusage_uninit.as_mut_ptr().cast::<libc::rusage_info_t>(),
                )
            };
            if ru_ret != 0 {
                continue;
            }
            let rusage = unsafe { rusage_uninit.assume_init() };

            let key = (pid, rusage.ri_proc_start_abstime);
            if next_times.contains_key(&key) {
                continue;
            }

            let total_ticks = rusage.ri_user_time.saturating_add(rusage.ri_system_time);
            let curr_ns = ticks_to_ns(total_ticks, self.timebase_numer, self.timebase_denom);
            let cpu_percent = self
                .prev_times
                .get(&key)
                .map(|&prev_ns| compute_proc_cpu_percent(prev_ns, curr_ns, dt))
                .unwrap_or(0.0);
            next_times.insert(key, curr_ns);

            let Some(name) = read_process_name(pid, &bsd) else {
                continue;
            };
            entries.push(ProcessEntry {
                pid,
                name,
                cpu_percent,
                memory_bytes: rusage.ri_phys_footprint,
            });
        }

        self.prev_times = next_times;
        self.prev_sample_time = Some(now);

        entries.sort_unstable_by(|a, b| {
            b.cpu_percent
                .total_cmp(&a.cpu_percent)
                .then_with(|| a.pid.cmp(&b.pid))
        });
        let top_cpu = entries.iter().take(limit).cloned().collect();

        entries.sort_unstable_by(|a, b| {
            b.memory_bytes
                .cmp(&a.memory_bytes)
                .then_with(|| a.pid.cmp(&b.pid))
        });
        entries.truncate(limit);

        (top_cpu, entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn kill_user_process_rejects_invalid_and_self_pids() {
        assert!(kill_user_process(0, KillSignal::Terminate).is_err());
        assert!(kill_user_process(-1, KillSignal::ForceKill).is_err());
        assert!(kill_user_process(1, KillSignal::Terminate).is_err());
        assert!(kill_user_process(std::process::id() as i32, KillSignal::Terminate).is_err());
    }

    #[test]
    fn proc_cpu_percent_clamps_on_regression() {
        assert_eq!(
            compute_proc_cpu_percent(1000, 500, Duration::from_secs(1)),
            0.0
        );
        assert_eq!(compute_proc_cpu_percent(0, 500_000_000, Duration::ZERO), 0.0);
        let pct = compute_proc_cpu_percent(0, 500_000_000, Duration::from_secs(1));
        assert!(pct.is_finite() && (pct - 50.0).abs() < 0.01, "got {pct}");
    }

    #[test]
    fn processes_collector_returns_only_current_uid_without_sudo() {
        let mut collector = ProcessCollector::new();
        let (cpu_first, ram_first) = collector.sample_top(5);
        assert!(cpu_first.len() <= 5);
        assert!(ram_first.len() <= 5);
        assert!(!ram_first.is_empty(), "expected at least current test process");

        thread::sleep(Duration::from_millis(50));
        let (cpu, ram) = collector.sample_top(5);
        assert!(cpu.len() <= 5);
        assert!(ram.len() <= 5);

        let uid = unsafe { libc::getuid() };
        for entry in cpu.iter().chain(ram.iter()) {
            assert!(!entry.name.is_empty(), "empty name for pid {}", entry.pid);
            assert!(entry.cpu_percent.is_finite() && entry.cpu_percent >= 0.0);
            let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
            let size = mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
            let ret = unsafe {
                libc::proc_pidinfo(
                    entry.pid,
                    libc::PROC_PIDTBSDINFO,
                    0,
                    info.as_mut_ptr().cast::<libc::c_void>(),
                    size,
                )
            };
            if ret == size {
                let info = unsafe { info.assume_init() };
                assert_eq!(info.pbi_uid, uid, "non-user pid {} leaked", entry.pid);
            }
        }
    }
}
