use std::mem::MaybeUninit;
use std::time::{Duration, Instant};

use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2_foundation::{
    NSNumber, NSString, NSURLResourceKey, NSURLVolumeAvailableCapacityForImportantUsageKey,
    NSURLVolumeTotalCapacityKey, NSURL,
};

use crate::collectors::{read_disk_io_totals, CollectorError, MetricCollector};
use crate::model::DiskSample;

const MIB: f64 = 1024.0 * 1024.0;

/// Computes disk throughput in MiB/s between `prev_bytes` and `curr_bytes`.
///
/// Zero elapsed time or counter resets clamp cleanly to `0.0`.
pub fn compute_throughput_mb_s(prev_bytes: u64, curr_bytes: u64, dt: Duration) -> f64 {
    if dt.is_zero() || curr_bytes <= prev_bytes {
        return 0.0;
    }
    let delta_bytes = (curr_bytes - prev_bytes) as f64;
    let mb_s = (delta_bytes / MIB) / dt.as_secs_f64();
    if mb_s.is_finite() && mb_s >= 0.0 {
        mb_s
    } else {
        0.0
    }
}

fn nsurl_resource_u64(url: &NSURL, key: &NSURLResourceKey) -> Option<u64> {
    let mut value: Option<Retained<AnyObject>> = None;
    // SAFETY: Volume capacity resource keys yield `NSNumber` values on macOS.
    unsafe { url.getResourceValue_forKey_error(&mut value, key) }.ok()?;
    let obj = value?;
    let number = obj.downcast_ref::<NSNumber>()?;
    let raw = number.longLongValue();
    (raw >= 0).then_some(raw as u64)
}

fn read_statvfs_capacity() -> Result<(u64, u64), CollectorError> {
    let mut stat = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: Path is a valid NUL-terminated string and `stat` is writable.
    let rc = unsafe { libc::statvfs(c"/".as_ptr(), stat.as_mut_ptr()) };
    if rc != 0 {
        return Err(CollectorError::SysCall(rc));
    }
    let s = unsafe { stat.assume_init() };
    let block_size = s.f_frsize as u64;
    let total = (s.f_blocks as u64).saturating_mul(block_size);
    let avail = (s.f_bavail as u64).saturating_mul(block_size).min(total);
    if total == 0 {
        return Err(CollectorError::Unavailable("zero root volume capacity"));
    }
    Ok((total, avail))
}

fn read_root_capacity() -> Result<(u64, u64), CollectorError> {
    let (avail_opt, total_opt) = autoreleasepool(|_| {
        let root = NSString::from_str("/");
        let url = NSURL::fileURLWithPath(&root);
        // SAFETY: External Foundation resource key constants are valid immutable strings.
        unsafe {
            (
                nsurl_resource_u64(&url, NSURLVolumeAvailableCapacityForImportantUsageKey),
                nsurl_resource_u64(&url, NSURLVolumeTotalCapacityKey),
            )
        }
    });

    match (total_opt.filter(|&t| t > 0), avail_opt) {
        (Some(total), Some(avail)) => Ok((total, avail.min(total))),
        (None, Some(avail)) => {
            let (total, _) = read_statvfs_capacity()?;
            Ok((total, avail.min(total)))
        }
        _ => read_statvfs_capacity(),
    }
}

/// Polls root volume capacity and aggregate block storage I/O throughput.
pub struct DiskCollector {
    prev_io: Option<(u64, u64, Instant)>,
}

impl Default for DiskCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl DiskCollector {
    pub fn new() -> Self {
        Self { prev_io: None }
    }
}

impl MetricCollector for DiskCollector {
    type Sample = DiskSample;

    fn collect(&mut self) -> Result<Self::Sample, CollectorError> {
        let (total_bytes, available_bytes) = read_root_capacity()?;
        let used_bytes = total_bytes.saturating_sub(available_bytes);

        let now = Instant::now();
        let (read_mb_s, write_mb_s) = match read_disk_io_totals() {
            Some((curr_read, curr_write)) => {
                let rates = match self.prev_io {
                    Some((prev_read, prev_write, prev_time)) => {
                        let dt = now.saturating_duration_since(prev_time);
                        (
                            compute_throughput_mb_s(prev_read, curr_read, dt),
                            compute_throughput_mb_s(prev_write, curr_write, dt),
                        )
                    }
                    None => (0.0, 0.0),
                };
                self.prev_io = Some((curr_read, curr_write, now));
                rates
            }
            None => (0.0, 0.0),
        };

        Ok(DiskSample {
            total_bytes,
            available_bytes,
            used_bytes,
            read_mb_s,
            write_mb_s,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn disk_throughput_handles_zero_dt_and_counter_reset() {
        let ten_mib = 10 * 1024 * 1024;
        assert_eq!(compute_throughput_mb_s(0, ten_mib, Duration::ZERO), 0.0);
        assert_eq!(
            compute_throughput_mb_s(ten_mib, 1024, Duration::from_secs(1)),
            0.0
        );
        let rate = compute_throughput_mb_s(0, ten_mib, Duration::from_secs(1));
        assert!(rate.is_finite() && (rate - 10.0).abs() < 0.01, "got {rate}");
    }

    #[test]
    fn disk_collector_reports_sane_root_capacity_on_macos() {
        let mut collector = DiskCollector::new();
        let first = collector.collect().expect("first disk sample");
        assert!(first.total_bytes > 0);
        assert!(first.available_bytes <= first.total_bytes);
        assert!(first.used_bytes <= first.total_bytes);
        assert_eq!(first.read_mb_s, 0.0);
        assert_eq!(first.write_mb_s, 0.0);

        thread::sleep(Duration::from_millis(50));
        let second = collector.collect().expect("second disk sample");
        assert!(second.read_mb_s.is_finite() && second.read_mb_s >= 0.0);
        assert!(second.write_mb_s.is_finite() && second.write_mb_s >= 0.0);
    }
}
