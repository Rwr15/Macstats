use std::process::Command;
use std::time::{Duration, Instant};

use crate::collectors::{read_apple_smart_battery, CollectorError, MetricCollector, RawBatteryDict};
use crate::model::{BatterySample, BatteryState};

const TIME_REMAINING_SENTINEL: i64 = 65_535;
const HEALTH_CACHE_TTL: Duration = Duration::from_secs(600);

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOPSGetTimeRemainingEstimate() -> f64;
}

fn ratio_pct(numerator: i64, denominator: i64) -> f32 {
    if denominator <= 0 {
        return 0.0;
    }
    ((numerator.max(0) as f64 / denominator as f64) * 100.0).clamp(0.0, 100.0) as f32
}

fn resolve_battery_state(raw: &RawBatteryDict) -> BatteryState {
    if raw.is_charging == Some(true) {
        return BatteryState::Charging;
    }
    if raw.external_connected == Some(true) {
        return BatteryState::AcPower;
    }
    if raw.external_connected == Some(false) {
        return BatteryState::Discharging;
    }
    if raw.fully_charged == Some(true) {
        return BatteryState::AcPower;
    }
    match raw.amperage_ma {
        Some(ma) if ma < 0 => BatteryState::Discharging,
        Some(ma) if ma > 0 => BatteryState::Charging,
        _ => BatteryState::Unknown,
    }
}

fn iops_time_remaining_mins() -> Option<u32> {
    // SAFETY: `IOPSGetTimeRemainingEstimate` takes no arguments and returns seconds, -1.0, or -2.0.
    let secs = unsafe { IOPSGetTimeRemainingEstimate() };
    if secs.is_finite() && secs > 0.0 {
        let mins = (secs / 60.0).round();
        (mins >= 1.0 && mins <= u32::MAX as f64).then_some(mins as u32)
    } else {
        None
    }
}

/// Converts raw `AppleSmartBattery` registry properties into a normalized `BatterySample`.
pub fn parse_battery_dict(raw: &RawBatteryDict) -> BatterySample {
    // Prefer `(CurrentCapacity, MaxCapacity)` so `percent` matches macOS's displayed charge %
    // (on M3, `MaxCapacity` is 100 and `CurrentCapacity` is smoothed vs raw Coulomb counts).
    let percent = match (raw.current_capacity, raw.max_capacity) {
        (Some(curr), Some(max)) if max > 0 => ratio_pct(curr, max),
        _ => match (raw.raw_current_capacity, raw.raw_max_capacity) {
            (Some(curr), Some(max)) if max > 0 => ratio_pct(curr, max),
            _ => 0.0,
        },
    };

    // On Apple Silicon (e.g. M3 Mac15,12), `MaxCapacity` reports percentage (100)
    // while `AppleRawMaxCapacity` holds real mAh capacity.
    let effective_max_cap = raw.raw_max_capacity.or(raw.max_capacity);
    let health_pct = match (effective_max_cap, raw.design_capacity) {
        (Some(max), Some(design)) if max > 0 && design > 0 => Some(ratio_pct(max, design)),
        _ => None,
    };

    let voltage_v = raw
        .voltage_mv
        .filter(|&mv| mv >= 0)
        .map(|mv| (mv as f64 / 1000.0) as f32)
        .filter(|v| v.is_finite());

    let current_ma = raw.amperage_ma.and_then(|ma| i32::try_from(ma).ok());

    let power_watts = match (raw.voltage_mv, raw.amperage_ma) {
        (Some(mv), Some(ma)) if mv >= 0 => {
            let watts = (mv as f64 / 1000.0) * (ma.unsigned_abs() as f64) / 1000.0;
            (watts.is_finite() && watts >= 0.0).then_some(watts as f32)
        }
        _ => None,
    };

    let time_remaining_mins = raw
        .time_remaining_mins
        .filter(|&mins| mins > 0 && mins < TIME_REMAINING_SENTINEL)
        .and_then(|mins| u32::try_from(mins).ok());

    let cycle_count = raw
        .cycle_count
        .filter(|&c| c >= 0)
        .and_then(|c| u32::try_from(c).ok());

    let temp_celsius = raw
        .temperature_centi_c
        .map(|t| (t as f64 / 100.0) as f32)
        .filter(|t| t.is_finite());

    BatterySample {
        percent,
        state: resolve_battery_state(raw),
        time_remaining_mins,
        power_watts,
        voltage_v,
        current_ma,
        health_pct,
        cycle_count,
        temp_celsius,
    }
}

/// Extracts Apple's calibrated battery maximum capacity `%` from `system_profiler SPPowerDataType -json`.
pub fn parse_system_profiler_max_capacity(output: &str) -> Option<f32> {
    let key = "\"sppower_battery_health_maximum_capacity\"";
    let rest = output.split_once(key)?.1;
    let after_colon = rest.trim_start().strip_prefix(':')?.trim_start();
    let quoted = after_colon.strip_prefix('"')?;
    let end = quoted.find('"')?;
    let value = quoted[..end].trim().strip_suffix('%')?.trim();
    let pct: f32 = value.parse().ok()?;
    (pct.is_finite() && (0.0..=100.0).contains(&pct)).then_some(pct)
}

fn read_system_profiler_max_capacity() -> Option<f32> {
    let out = Command::new("/usr/sbin/system_profiler")
        .args(["SPPowerDataType", "-json"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    parse_system_profiler_max_capacity(&text)
}

/// Polls battery status from `AppleSmartBattery` (with `IOPowerSources` time-remaining fallback).
///
/// Overrides `health_pct` with macOS's calibrated `system_profiler` value (cached 10 min)
/// so Battery Health matches System Settings on Apple Silicon.
pub struct BatteryCollector {
    cached_macos_health: Option<f32>,
    last_health_check: Option<Instant>,
}

impl Default for BatteryCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl BatteryCollector {
    pub fn new() -> Self {
        Self {
            cached_macos_health: None,
            last_health_check: None,
        }
    }

    fn macos_health_pct(&mut self) -> Option<f32> {
        let now = Instant::now();
        let stale = self
            .last_health_check
            .is_none_or(|t| now.saturating_duration_since(t) >= HEALTH_CACHE_TTL);
        if stale {
            self.cached_macos_health = read_system_profiler_max_capacity();
            self.last_health_check = Some(now);
        }
        self.cached_macos_health
    }
}

impl MetricCollector for BatteryCollector {
    type Sample = BatterySample;

    fn collect(&mut self) -> Result<Self::Sample, CollectorError> {
        let raw = read_apple_smart_battery()
            .ok_or(CollectorError::Unavailable("AppleSmartBattery"))?;
        let mut sample = parse_battery_dict(&raw);
        if let Some(health) = self.macos_health_pct() {
            sample.health_pct = Some(health);
        }
        if sample.time_remaining_mins.is_none() && sample.state != BatteryState::AcPower {
            sample.time_remaining_mins = iops_time_remaining_mins();
        }
        Ok(sample)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_battery_dict_computes_health_watts_and_state() {
        let raw = RawBatteryDict {
            current_capacity: Some(3600),
            max_capacity: Some(4500),
            design_capacity: Some(5000),
            voltage_mv: Some(12_000),
            amperage_ma: Some(-1000),
            cycle_count: Some(80),
            temperature_centi_c: Some(3125),
            time_remaining_mins: Some(185),
            is_charging: Some(false),
            external_connected: Some(false),
            fully_charged: Some(false),
            ..RawBatteryDict::default()
        };

        let sample = parse_battery_dict(&raw);
        assert!((sample.percent - 80.0).abs() < 0.01, "got {}", sample.percent);
        assert_eq!(sample.health_pct, Some(90.0));
        assert_eq!(sample.power_watts, Some(12.0));
        assert_eq!(sample.voltage_v, Some(12.0));
        assert_eq!(sample.current_ma, Some(-1000));
        assert_eq!(sample.state, BatteryState::Discharging);
        assert_eq!(sample.temp_celsius, Some(31.25));
        assert_eq!(sample.cycle_count, Some(80));
        assert_eq!(sample.time_remaining_mins, Some(185));
    }

    #[test]
    fn parse_battery_dict_prefers_raw_max_capacity_and_filters_time_sentinel() {
        let m3_charging = RawBatteryDict {
            current_capacity: Some(65),
            max_capacity: Some(100),
            raw_current_capacity: Some(2608),
            raw_max_capacity: Some(4210),
            design_capacity: Some(4563),
            voltage_mv: Some(12_500),
            amperage_ma: Some(2000),
            time_remaining_mins: Some(65_535),
            is_charging: Some(true),
            external_connected: Some(true),
            fully_charged: Some(false),
            ..RawBatteryDict::default()
        };
        let charging = parse_battery_dict(&m3_charging);
        assert!((charging.percent - 65.0).abs() < 0.01);
        let expected_health = (4210.0_f32 / 4563.0_f32) * 100.0;
        assert!(
            charging
                .health_pct
                .is_some_and(|h| (h - expected_health).abs() < 0.01),
            "got {:?}",
            charging.health_pct
        );
        assert_eq!(charging.time_remaining_mins, None);
        assert_eq!(charging.state, BatteryState::Charging);
        assert_eq!(charging.power_watts, Some(25.0));

        let ac_full = RawBatteryDict {
            is_charging: Some(false),
            external_connected: Some(true),
            fully_charged: Some(true),
            time_remaining_mins: Some(0),
            ..m3_charging
        };
        let ac = parse_battery_dict(&ac_full);
        assert_eq!(ac.state, BatteryState::AcPower);
        assert_eq!(ac.time_remaining_mins, None);
    }

    #[test]
    fn parse_system_profiler_max_capacity_extracts_apple_health_pct() {
        let json_100 = r#"{"SPPowerDataType":[{"sppower_battery_health_info":{"sppower_battery_health_maximum_capacity":"100%"}}]}"#;
        assert_eq!(parse_system_profiler_max_capacity(json_100), Some(100.0));

        let json_87 = r#"{ "sppower_battery_health_maximum_capacity" : "87%" }"#;
        assert_eq!(parse_system_profiler_max_capacity(json_87), Some(87.0));

        assert_eq!(parse_system_profiler_max_capacity("{}"), None);
        assert_eq!(
            parse_system_profiler_max_capacity(
                r#"{"sppower_battery_health_maximum_capacity": "N/A"}"#
            ),
            None
        );
        assert_eq!(
            parse_system_profiler_max_capacity(
                r#"{"sppower_battery_health_maximum_capacity": "105%"}"#
            ),
            None
        );
    }

    #[test]
    fn battery_collector_reports_sane_values_when_present() {
        let mut collector = BatteryCollector::new();
        if let Ok(sample) = collector.collect() {
            assert!(sample.percent.is_finite() && (0.0..=100.0).contains(&sample.percent));
            if let Some(h) = sample.health_pct {
                assert!(h.is_finite() && (0.0..=100.0).contains(&h), "bad health: {h}");
            }
            if let Some(w) = sample.power_watts {
                assert!(w.is_finite() && w >= 0.0, "bad watts: {w}");
            }
        }
    }
}
