use super::{AlertLevel, BatteryState, MemoryPressure};

/// Evaluates high-is-bad percentage thresholds (CPU, GPU, Disk).
pub fn evaluate_high_threshold(value: f32, warning: f32, critical: f32) -> AlertLevel {
    if value.is_nan() {
        return AlertLevel::Normal;
    }
    if value >= critical {
        AlertLevel::Critical
    } else if value >= warning {
        AlertLevel::Warning
    } else {
        AlertLevel::Normal
    }
}

/// Evaluates RAM alert level using either kernel memory pressure or usage percentage.
pub fn evaluate_ram_threshold(
    used_pct: f32,
    pressure: MemoryPressure,
    use_pressure: bool,
    warning: f32,
    critical: f32,
) -> AlertLevel {
    if use_pressure {
        match pressure {
            MemoryPressure::Normal => AlertLevel::Normal,
            MemoryPressure::Warning => AlertLevel::Warning,
            MemoryPressure::Critical => AlertLevel::Critical,
        }
    } else {
        evaluate_high_threshold(used_pct, warning, critical)
    }
}

/// Evaluates inverted low-battery thresholds, suppressing alerts while charging or on AC power.
pub fn evaluate_battery_threshold(
    percent: f32,
    state: BatteryState,
    warning: f32,
    critical: f32,
) -> AlertLevel {
    if matches!(state, BatteryState::Charging | BatteryState::AcPower) || percent.is_nan() {
        return AlertLevel::Normal;
    }
    if percent <= critical {
        AlertLevel::Critical
    } else if percent <= warning {
        AlertLevel::Warning
    } else {
        AlertLevel::Normal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threshold_high_is_bad_cpu_gpu_disk() {
        assert_eq!(evaluate_high_threshold(69.9, 70.0, 90.0), AlertLevel::Normal);
        assert_eq!(evaluate_high_threshold(70.0, 70.0, 90.0), AlertLevel::Warning);
        assert_eq!(evaluate_high_threshold(89.9, 70.0, 90.0), AlertLevel::Warning);
        assert_eq!(evaluate_high_threshold(90.0, 70.0, 90.0), AlertLevel::Critical);
    }

    #[test]
    fn threshold_ram_percent_and_pressure_mode() {
        assert_eq!(
            evaluate_ram_threshold(74.9, MemoryPressure::Critical, false, 75.0, 90.0),
            AlertLevel::Normal
        );
        assert_eq!(
            evaluate_ram_threshold(75.0, MemoryPressure::Normal, false, 75.0, 90.0),
            AlertLevel::Warning
        );
        assert_eq!(
            evaluate_ram_threshold(90.0, MemoryPressure::Normal, false, 75.0, 90.0),
            AlertLevel::Critical
        );

        assert_eq!(
            evaluate_ram_threshold(95.0, MemoryPressure::Normal, true, 75.0, 90.0),
            AlertLevel::Normal
        );
        assert_eq!(
            evaluate_ram_threshold(20.0, MemoryPressure::Warning, true, 75.0, 90.0),
            AlertLevel::Warning
        );
        assert_eq!(
            evaluate_ram_threshold(20.0, MemoryPressure::Critical, true, 75.0, 90.0),
            AlertLevel::Critical
        );
    }

    #[test]
    fn threshold_battery_inverted_and_suppressed_on_ac() {
        assert_eq!(
            evaluate_battery_threshold(21.0, BatteryState::Discharging, 20.0, 10.0),
            AlertLevel::Normal
        );
        assert_eq!(
            evaluate_battery_threshold(20.0, BatteryState::Discharging, 20.0, 10.0),
            AlertLevel::Warning
        );
        assert_eq!(
            evaluate_battery_threshold(10.0, BatteryState::Discharging, 20.0, 10.0),
            AlertLevel::Critical
        );
        assert_eq!(
            evaluate_battery_threshold(5.0, BatteryState::Charging, 20.0, 10.0),
            AlertLevel::Normal
        );
        assert_eq!(
            evaluate_battery_threshold(5.0, BatteryState::AcPower, 20.0, 10.0),
            AlertLevel::Normal
        );
    }
}
