use std::collections::BTreeMap;

use crate::collectors::{read_agx_performance_stats, CollectorError, IoReportReading, ThermalReading};
use crate::model::GpuSample;

/// Extracts GPU utilization percentage from `IOAccelerator`'s `PerformanceStatistics` map.
///
/// Prefers `"Device Utilization %"` and falls back to `"Renderer Utilization %"`.
pub fn parse_agx_stats(stats: &BTreeMap<String, i64>) -> Option<f32> {
    let raw = stats
        .get("Device Utilization %")
        .or_else(|| stats.get("Renderer Utilization %"))?;
    Some((*raw as f32).clamp(0.0, 100.0))
}

/// Polls Apple Silicon GPU metrics via `IOAccelerator`, shared `IOReport`, and `IOHID`.
pub struct GpuCollector;

impl Default for GpuCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl GpuCollector {
    pub fn new() -> Self {
        Self
    }

    pub fn collect_with_extras(
        &mut self,
        io_report: Option<&IoReportReading>,
        thermal: Option<&ThermalReading>,
    ) -> Result<GpuSample, CollectorError> {
        let usage_pct = read_agx_performance_stats().and_then(|stats| parse_agx_stats(&stats));
        Ok(GpuSample {
            usage_pct,
            freq_mhz: io_report.and_then(|r| r.gpu_freq_mhz),
            power_watts: io_report.and_then(|r| r.gpu_watts),
            temp_celsius: thermal.and_then(|t| t.gpu_celsius),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_agx_stats_handles_missing_keys_gracefully() {
        let mut stats = BTreeMap::new();
        assert_eq!(parse_agx_stats(&stats), None);

        stats.insert("Renderer Utilization %".to_owned(), 42);
        assert_eq!(parse_agx_stats(&stats), Some(42.0));

        stats.insert("Device Utilization %".to_owned(), 37);
        assert_eq!(parse_agx_stats(&stats), Some(37.0));

        stats.insert("Device Utilization %".to_owned(), 140);
        assert_eq!(parse_agx_stats(&stats), Some(100.0));

        stats.insert("Device Utilization %".to_owned(), -5);
        assert_eq!(parse_agx_stats(&stats), Some(0.0));
    }

    #[test]
    fn gpu_collector_samples_without_panic_on_macos() {
        let mut collector = GpuCollector::new();
        let sample = collector
            .collect_with_extras(None, None)
            .expect("gpu sample");
        if let Some(usage) = sample.usage_pct {
            assert!(usage.is_finite() && (0.0..=100.0).contains(&usage));
        }
    }
}
