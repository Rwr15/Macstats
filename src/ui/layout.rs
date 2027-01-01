use crate::config::{
    ColorMode, Config, DiskMenuFormat, ModuleConfig, RamMenuFormat, WidgetStyle,
};
use crate::model::{
    evaluate_battery_threshold, evaluate_high_threshold, evaluate_ram_threshold, AlertLevel,
    BatteryState, ModuleId, RingBuffer, SystemSnapshot,
};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

pub(crate) const SEGMENT_PAD_X: f64 = 4.5;
pub(crate) const WIDGET_GAP: f64 = 4.0;
pub(crate) const MINI_BAR_WIDTH: f64 = 18.0;
pub(crate) const SPARKLINE_WIDTH: f64 = 24.0;
const CHAR_ADVANCE: f64 = 5.9;
const BRAND_ICON_WIDTH: f64 = 20.0;
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
const FALLBACK_LABEL: &str = "MS";

/// Positioned visual segment in the macOS menu bar status item.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuBarSegment {
    pub module: Option<ModuleId>,
    pub x: f64,
    pub width: f64,
    pub text: String,
    pub style: WidgetStyle,
    pub alert: AlertLevel,
    pub mini_value: Option<f32>,
    pub sparkline: Vec<f32>,
}

/// Complete deterministic layout and render-dirty key for the menu bar.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuBarLayout {
    pub total_width: f64,
    pub segments: Vec<MenuBarSegment>,
    pub render_key: u64,
}

/// Computes the ordered menu bar segments, positions, and dirty-check key.
pub fn compute_menu_bar_layout(snapshot: &SystemSnapshot, config: &Config) -> MenuBarLayout {
    let mut segments = Vec::with_capacity(ModuleId::ALL.len() + 1);
    let mut seen = Vec::with_capacity(ModuleId::ALL.len());

    // Leading compact brand icon segment (also serves as fallback when 0 modules are enabled).
    segments.push(MenuBarSegment {
        module: None,
        x: 0.0,
        width: BRAND_ICON_WIDTH,
        text: FALLBACK_LABEL.to_string(),
        style: WidgetStyle::Label,
        alert: AlertLevel::Normal,
        mini_value: None,
        sparkline: Vec::new(),
    });
    let mut cursor_x = BRAND_ICON_WIDTH;

    for &id in &config.module_order {
        if seen.contains(&id) {
            continue;
        }
        seen.push(id);

        let default_cfg;
        let module_cfg = match config.modules.get(&id) {
            Some(cfg) => cfg,
            None => {
                default_cfg = ModuleConfig::default_for(id);
                &default_cfg
            }
        };
        if !module_cfg.enabled {
            continue;
        }

        let segment = build_module_segment(
            id,
            cursor_x,
            snapshot,
            module_cfg,
            config.general.color_mode,
        );
        cursor_x += segment.width;
        segments.push(segment);
    }

    let render_key = compute_render_key(&segments);
    MenuBarLayout {
        total_width: cursor_x,
        segments,
        render_key,
    }
}

/// Maps a local horizontal coordinate `x` (in points) to a segment's module or fallback icon.
pub fn hit_test_segment(layout: &MenuBarLayout, x: f64) -> Option<Option<ModuleId>> {
    if x.is_nan() || x < 0.0 || x >= layout.total_width {
        return None;
    }
    for seg in &layout.segments {
        if x >= seg.x && x < seg.x + seg.width {
            return Some(seg.module);
        }
    }
    None
}

fn build_module_segment(
    id: ModuleId,
    x: f64,
    snapshot: &SystemSnapshot,
    cfg: &ModuleConfig,
    color_mode: ColorMode,
) -> MenuBarSegment {
    let text = format_module_text(id, snapshot, cfg);
    let (pct_value, raw_alert) = module_metric_and_alert(id, snapshot, cfg);
    let alert = match color_mode {
        ColorMode::Monochrome => AlertLevel::Normal,
        ColorMode::Threshold => raw_alert,
    };
    let mini_value = match cfg.widget_style {
        WidgetStyle::MiniBar | WidgetStyle::Combined => pct_value,
        WidgetStyle::Label | WidgetStyle::Sparkline => None,
    };
    let sparkline = match cfg.widget_style {
        WidgetStyle::Sparkline | WidgetStyle::Combined => collect_sparkline(id, snapshot),
        WidgetStyle::Label | WidgetStyle::MiniBar => Vec::new(),
    };
    let width = segment_width_with_min(&text, min_module_chars(id, cfg), cfg.widget_style);

    MenuBarSegment {
        module: Some(id),
        x,
        width,
        text,
        style: cfg.widget_style,
        alert,
        mini_value,
        sparkline,
    }
}

fn format_module_text(id: ModuleId, snapshot: &SystemSnapshot, cfg: &ModuleConfig) -> String {
    let label = id.short_label();
    match id {
        ModuleId::Cpu => match snapshot.cpu {
            Some(cpu) => {
                let mut s = format!("{label} {}", format_pct(cpu.total_pct));
                if cfg.show_extra_in_menu_bar {
                    append_extra(&mut s, cpu.temp_celsius, cpu.power_watts);
                }
                s
            }
            None => format!("{label} N/A"),
        },
        ModuleId::Gpu => match snapshot.gpu {
            Some(gpu) => {
                let core = gpu
                    .usage_pct
                    .map_or_else(|| "N/A".to_string(), format_pct);
                let mut s = format!("{label} {core}");
                if cfg.show_extra_in_menu_bar {
                    append_extra(&mut s, gpu.temp_celsius, gpu.power_watts);
                }
                s
            }
            None => format!("{label} N/A"),
        },
        ModuleId::Ram => match snapshot.ram {
            Some(ram) => match cfg.ram_format {
                RamMenuFormat::Percent => format!("{label} {}", format_pct(ram.used_pct())),
                RamMenuFormat::Gigabytes => {
                    let used_gb = ram.used_bytes as f64 / GIB;
                    format!("{label} {used_gb:.1}G")
                }
            },
            None => format!("{label} N/A"),
        },
        ModuleId::Disk => match snapshot.disk {
            Some(disk) => match cfg.disk_format {
                DiskMenuFormat::PercentUsed => format!("{label} {}", format_pct(disk.used_pct())),
                DiskMenuFormat::FreeGb => {
                    let free_gb = disk.available_bytes as f64 / GIB;
                    if free_gb >= 100.0 {
                        format!("{label} {free_gb:.0}G")
                    } else {
                        format!("{label} {free_gb:.1}G")
                    }
                }
                DiskMenuFormat::ReadWrite => {
                    let r = sanitize_non_neg(disk.read_mb_s);
                    let w = sanitize_non_neg(disk.write_mb_s);
                    format!("{label} {r:.1}/{w:.1}M")
                }
            },
            None => format!("{label} N/A"),
        },
        ModuleId::Battery => match snapshot.battery {
            Some(bat) => {
                let suffix = match bat.state {
                    BatteryState::Charging => "+",
                    BatteryState::AcPower => "=",
                    BatteryState::Discharging | BatteryState::Unknown => "",
                };
                let mut s = format!("{label} {}{suffix}", format_pct(bat.percent));
                if cfg.show_extra_in_menu_bar {
                    append_extra(&mut s, bat.temp_celsius, bat.power_watts.map(f32::abs));
                }
                s
            }
            None => format!("{label} N/A"),
        },
    }
}

fn format_pct(value: f32) -> String {
    if value.is_finite() {
        format!("{:.0}%", value.clamp(0.0, 100.0) + 0.0)
    } else {
        "N/A".to_string()
    }
}

fn sanitize_non_neg(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0) + 0.0
    } else {
        0.0
    }
}

fn format_fixed_no_neg_zero(value: f32, decimals: usize) -> String {
    let formatted = match decimals {
        0 => format!("{:.0}", value + 0.0),
        1 => format!("{:.1}", value + 0.0),
        _ => unreachable!(),
    };
    if formatted == "-0" || formatted == "-0.0" {
        formatted[1..].to_string()
    } else {
        formatted
    }
}

fn append_extra(target: &mut String, temp_celsius: Option<f32>, power_watts: Option<f32>) {
    if let Some(temp) = temp_celsius.filter(|v| v.is_finite()) {
        target.push_str(&format!(" {}°", format_fixed_no_neg_zero(temp, 0)));
    }
    if let Some(watts) = power_watts.filter(|v| v.is_finite()) {
        target.push_str(&format!(" {}W", format_fixed_no_neg_zero(watts, 1)));
    }
}

fn module_metric_and_alert(
    id: ModuleId,
    snapshot: &SystemSnapshot,
    cfg: &ModuleConfig,
) -> (Option<f32>, AlertLevel) {
    match id {
        ModuleId::Cpu => match snapshot.cpu {
            Some(cpu) if cpu.total_pct.is_finite() => (
                Some(cpu.total_pct.clamp(0.0, 100.0)),
                evaluate_high_threshold(cpu.total_pct, cfg.warning_threshold, cfg.critical_threshold),
            ),
            _ => (None, AlertLevel::Normal),
        },
        ModuleId::Gpu => match snapshot.gpu.and_then(|g| g.usage_pct) {
            Some(pct) if pct.is_finite() => (
                Some(pct.clamp(0.0, 100.0)),
                evaluate_high_threshold(pct, cfg.warning_threshold, cfg.critical_threshold),
            ),
            _ => (None, AlertLevel::Normal),
        },
        ModuleId::Ram => match snapshot.ram {
            Some(ram) => {
                let pct = ram.used_pct();
                let alert = evaluate_ram_threshold(
                    pct,
                    ram.pressure,
                    cfg.ram_use_memory_pressure,
                    cfg.warning_threshold,
                    cfg.critical_threshold,
                );
                (Some(pct.clamp(0.0, 100.0)), alert)
            }
            None => (None, AlertLevel::Normal),
        },
        ModuleId::Disk => match snapshot.disk {
            Some(disk) => {
                let pct = disk.used_pct();
                let alert = evaluate_high_threshold(
                    pct,
                    cfg.warning_threshold,
                    cfg.critical_threshold,
                );
                (Some(pct.clamp(0.0, 100.0)), alert)
            }
            None => (None, AlertLevel::Normal),
        },
        ModuleId::Battery => match snapshot.battery {
            Some(bat) if bat.percent.is_finite() => (
                Some(bat.percent.clamp(0.0, 100.0)),
                evaluate_battery_threshold(
                    bat.percent,
                    bat.state,
                    cfg.warning_threshold,
                    cfg.critical_threshold,
                ),
            ),
            _ => (None, AlertLevel::Normal),
        },
    }
}

fn collect_sparkline(id: ModuleId, snapshot: &SystemSnapshot) -> Vec<f32> {
    let buffer: &RingBuffer<f32, 60> = match id {
        ModuleId::Cpu => &snapshot.cpu_history,
        ModuleId::Gpu => &snapshot.gpu_history,
        ModuleId::Ram => &snapshot.ram_history,
        ModuleId::Disk => &snapshot.disk_history,
        ModuleId::Battery => &snapshot.battery_history,
    };
    buffer.iter().map(|(_, v)| v).collect()
}

fn min_module_chars(id: ModuleId, cfg: &ModuleConfig) -> usize {
    let base = match id {
        ModuleId::Cpu | ModuleId::Gpu => "CPU 100%".len(),
        ModuleId::Ram => match cfg.ram_format {
            RamMenuFormat::Percent => "RAM 100%".len(),
            RamMenuFormat::Gigabytes => "RAM 99.9G".len(),
        },
        ModuleId::Disk => match cfg.disk_format {
            DiskMenuFormat::PercentUsed => "DSK 100%".len(),
            DiskMenuFormat::FreeGb => "DSK 99.9G".len(),
            DiskMenuFormat::ReadWrite => "DSK 99.9/99.9M".len(),
        },
        ModuleId::Battery => "BAT 100%".len(),
    };
    let extra = if cfg.show_extra_in_menu_bar
        && matches!(id, ModuleId::Cpu | ModuleId::Gpu | ModuleId::Battery)
    {
        " 100° 99.9W".chars().count()
    } else {
        0
    };
    base + extra
}

fn segment_width_with_min(text: &str, min_chars: usize, style: WidgetStyle) -> f64 {
    let chars = text.chars().count().max(min_chars);
    let text_width = chars as f64 * CHAR_ADVANCE;
    let widget_width = match style {
        WidgetStyle::Label => 0.0,
        WidgetStyle::MiniBar => WIDGET_GAP + MINI_BAR_WIDTH,
        WidgetStyle::Sparkline => WIDGET_GAP + SPARKLINE_WIDTH,
        WidgetStyle::Combined => WIDGET_GAP + MINI_BAR_WIDTH + WIDGET_GAP + SPARKLINE_WIDTH,
    };
    SEGMENT_PAD_X * 2.0 + text_width + widget_width
}

fn compute_render_key(segments: &[MenuBarSegment]) -> u64 {
    let mut hasher = DefaultHasher::new();
    segments.len().hash(&mut hasher);
    for seg in segments {
        seg.module.hash(&mut hasher);
        seg.width.to_bits().hash(&mut hasher);
        seg.text.hash(&mut hasher);
        style_discriminant(seg.style).hash(&mut hasher);
        seg.alert.hash(&mut hasher);
        seg.mini_value.map(quantize_value).hash(&mut hasher);
        seg.sparkline.len().hash(&mut hasher);
        for &pt in &seg.sparkline {
            quantize_sparkline_point(pt).hash(&mut hasher);
        }
    }
    hasher.finish()
}

fn style_discriminant(style: WidgetStyle) -> u8 {
    match style {
        WidgetStyle::Label => 0,
        WidgetStyle::MiniBar => 1,
        WidgetStyle::Sparkline => 2,
        WidgetStyle::Combined => 3,
    }
}

fn quantize_value(v: f32) -> i32 {
    if v.is_finite() {
        v.round() as i32
    } else {
        i32::MIN
    }
}

fn quantize_sparkline_point(v: f32) -> i32 {
    if v.is_finite() {
        (v * 2.0).round() as i32
    } else {
        i32::MIN
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ColorMode, DiskMenuFormat, RamMenuFormat};
    use crate::model::{
        BatterySample, BatteryState, CpuSample, DiskSample, GpuSample, MemoryPressure, RamSample,
    };
    use std::time::Instant;

    fn sample_snapshot() -> SystemSnapshot {
        let mut snap = SystemSnapshot {
            cpu: Some(CpuSample {
                total_pct: 42.0,
                user_pct: 30.0,
                sys_pct: 12.0,
                idle_pct: 58.0,
                p_core_pct: Some(50.0),
                e_core_pct: Some(20.0),
                p_core_mhz: Some(3200),
                e_core_mhz: Some(1800),
                temp_celsius: Some(52.4),
                power_watts: Some(4.82),
            }),
            gpu: Some(GpuSample {
                usage_pct: Some(15.0),
                freq_mhz: Some(900),
                power_watts: Some(2.1),
                temp_celsius: Some(45.0),
            }),
            ram: Some(RamSample {
                total_bytes: 16 * 1024 * 1024 * 1024,
                used_bytes: 8 * 1024 * 1024 * 1024,
                app_bytes: 5 * 1024 * 1024 * 1024,
                wired_bytes: 2 * 1024 * 1024 * 1024,
                compressed_bytes: 1024 * 1024 * 1024,
                cached_bytes: 2 * 1024 * 1024 * 1024,
                swap_used_bytes: 0,
                pressure: MemoryPressure::Normal,
            }),
            disk: Some(DiskSample {
                total_bytes: 500 * 1024 * 1024 * 1024,
                available_bytes: 200 * 1024 * 1024 * 1024,
                used_bytes: 300 * 1024 * 1024 * 1024,
                read_mb_s: 12.4,
                write_mb_s: 5.6,
            }),
            battery: Some(BatterySample {
                percent: 84.0,
                state: BatteryState::Discharging,
                time_remaining_mins: Some(240),
                power_watts: Some(7.5),
                voltage_v: Some(12.2),
                current_ma: Some(-615),
                health_pct: Some(96.0),
                cycle_count: Some(42),
                temp_celsius: Some(31.0),
            }),
            ..SystemSnapshot::default()
        };
        let now = Instant::now();
        snap.cpu_history.push(now, 35.0);
        snap.cpu_history.push(now, 42.0);
        snap
    }

    #[test]
    fn layout_follows_config_order_and_skips_disabled() {
        let snapshot = sample_snapshot();
        let mut config = Config::default();
        config.module_order = vec![
            ModuleId::Battery,
            ModuleId::Ram,
            ModuleId::Cpu,
            ModuleId::Gpu,
            ModuleId::Disk,
        ];
        config.modules.get_mut(&ModuleId::Ram).unwrap().enabled = false;
        config.modules.get_mut(&ModuleId::Gpu).unwrap().enabled = false;
        config.modules.get_mut(&ModuleId::Disk).unwrap().enabled = false;

        let layout = compute_menu_bar_layout(&snapshot, &config);
        let modules: Vec<Option<ModuleId>> = layout.segments.iter().map(|s| s.module).collect();
        assert_eq!(
            modules,
            vec![None, Some(ModuleId::Battery), Some(ModuleId::Cpu)]
        );
        assert_eq!(layout.segments[0].x, 0.0);
        assert!(layout.segments[1].x > layout.segments[0].x);
        assert!(
            (layout.segments[0].x + layout.segments[0].width - layout.segments[1].x).abs() < 1e-6
        );
        assert!(
            (layout.segments[1].x + layout.segments[1].width - layout.segments[2].x).abs() < 1e-6
        );
        assert!(layout.total_width >= layout.segments[2].x + layout.segments[2].width);
    }

    #[test]
    fn layout_renders_fallback_icon_when_zero_modules_enabled() {
        let snapshot = sample_snapshot();
        let mut config = Config::default();
        for id in ModuleId::ALL {
            config.modules.get_mut(&id).unwrap().enabled = false;
        }

        let layout = compute_menu_bar_layout(&snapshot, &config);
        assert_eq!(layout.segments.len(), 1);
        assert_eq!(layout.segments[0].module, None);
        assert!(layout.segments[0].width > 0.0);
        assert!(layout.total_width > 0.0);
    }

    #[test]
    fn hit_test_maps_x_to_exact_segment_and_handles_oob() {
        let snapshot = sample_snapshot();
        let mut config = Config::default();
        config.module_order = vec![
            ModuleId::Cpu,
            ModuleId::Battery,
            ModuleId::Ram,
            ModuleId::Gpu,
            ModuleId::Disk,
        ];
        config.modules.get_mut(&ModuleId::Ram).unwrap().enabled = false;
        config.modules.get_mut(&ModuleId::Gpu).unwrap().enabled = false;
        config.modules.get_mut(&ModuleId::Disk).unwrap().enabled = false;

        let layout = compute_menu_bar_layout(&snapshot, &config);
        assert_eq!(hit_test_segment(&layout, -1.0), None);
        assert_eq!(hit_test_segment(&layout, layout.total_width), None);
        assert_eq!(hit_test_segment(&layout, layout.total_width + 5.0), None);
        assert_eq!(hit_test_segment(&layout, f64::NAN), None);

        for seg in &layout.segments {
            let mid = seg.x + seg.width * 0.5;
            assert_eq!(hit_test_segment(&layout, mid), Some(seg.module));
        }

        let mut all_off = Config::default();
        for id in ModuleId::ALL {
            all_off.modules.get_mut(&id).unwrap().enabled = false;
        }
        let fallback_layout = compute_menu_bar_layout(&snapshot, &all_off);
        let fallback_mid = fallback_layout.segments[0].x + fallback_layout.segments[0].width * 0.5;
        assert_eq!(hit_test_segment(&fallback_layout, fallback_mid), Some(None));
    }

    #[test]
    fn layout_formats_optional_temp_watt_suffix_and_dirty_key_changes() {
        let mut snapshot = sample_snapshot();
        let mut config = Config::default();
        for id in ModuleId::ALL {
            config.modules.get_mut(&id).unwrap().enabled = id == ModuleId::Cpu;
        }

        let base_layout = compute_menu_bar_layout(&snapshot, &config);
        let base_text = &base_layout.segments[1].text;
        assert_eq!(base_text, "CPU 42%");
        assert!(!base_text.contains("52°"));
        assert!(!base_text.contains("4.8W"));

        config
            .modules
            .get_mut(&ModuleId::Cpu)
            .unwrap()
            .show_extra_in_menu_bar = true;
        let extra_layout = compute_menu_bar_layout(&snapshot, &config);
        let extra_text = &extra_layout.segments[1].text;
        assert!(extra_text.contains("52°"), "expected 52° in {extra_text}");
        assert!(extra_text.contains("4.8W"), "expected 4.8W in {extra_text}");
        assert_ne!(base_layout.render_key, extra_layout.render_key);

        // Threshold mode vs Monochrome alert level and dirty key changes.
        snapshot.cpu.as_mut().unwrap().total_pct = 95.0;
        config.general.color_mode = ColorMode::Threshold;
        let alert_layout = compute_menu_bar_layout(&snapshot, &config);
        assert_eq!(alert_layout.segments[1].alert, AlertLevel::Critical);
        assert_ne!(extra_layout.render_key, alert_layout.render_key);

        config.general.color_mode = ColorMode::Monochrome;
        let mono_layout = compute_menu_bar_layout(&snapshot, &config);
        assert_eq!(mono_layout.segments[1].alert, AlertLevel::Normal);
        assert_ne!(alert_layout.render_key, mono_layout.render_key);

        // Style widths and missing GPU usage_pct -> N/A.
        config
            .modules
            .get_mut(&ModuleId::Cpu)
            .unwrap()
            .widget_style = WidgetStyle::Combined;
        let combined_layout = compute_menu_bar_layout(&snapshot, &config);
        assert_eq!(combined_layout.segments[1].mini_value, Some(95.0));
        assert_eq!(combined_layout.segments[1].sparkline, vec![35.0, 42.0]);
        assert!(combined_layout.segments[1].width > mono_layout.segments[1].width);

        // Exercise RAM/Disk formats and GPU N/A.
        snapshot.gpu.as_mut().unwrap().usage_pct = None;
        config.modules.get_mut(&ModuleId::Gpu).unwrap().enabled = true;
        config.modules.get_mut(&ModuleId::Ram).unwrap().enabled = true;
        config.modules.get_mut(&ModuleId::Ram).unwrap().ram_format = RamMenuFormat::Gigabytes;
        config.modules.get_mut(&ModuleId::Disk).unwrap().enabled = true;
        config.modules.get_mut(&ModuleId::Disk).unwrap().disk_format = DiskMenuFormat::FreeGb;
        let multi = compute_menu_bar_layout(&snapshot, &config);
        assert_eq!(multi.segments[2].text, "GPU N/A");
        assert_eq!(multi.segments[3].text, "RAM 8.0G");
        assert_eq!(multi.segments[4].text, "DSK 200G");
    }

    #[test]
    fn layout_normalizes_negative_zero_readings() {
        let mut snapshot = sample_snapshot();
        let cpu = snapshot.cpu.as_mut().unwrap();
        cpu.total_pct = -0.0;
        cpu.temp_celsius = Some(-0.4);
        cpu.power_watts = Some(-0.04);

        let mut config = Config::default();
        for id in ModuleId::ALL {
            config.modules.get_mut(&id).unwrap().enabled = id == ModuleId::Cpu;
        }
        config
            .modules
            .get_mut(&ModuleId::Cpu)
            .unwrap()
            .show_extra_in_menu_bar = true;

        let layout = compute_menu_bar_layout(&snapshot, &config);
        assert_eq!(layout.segments[1].text, "CPU 0% 0° 0.0W");
        assert!(!format_pct(-0.0).contains('-'));
        assert!(!format_pct(-0.3).contains('-'));
    }

    #[test]
    fn layout_keeps_fixed_min_width_across_digit_counts() {
        let mut config = Config::default();
        config.module_order = vec![
            ModuleId::Cpu,
            ModuleId::Battery,
            ModuleId::Gpu,
            ModuleId::Ram,
            ModuleId::Disk,
        ];
        for id in ModuleId::ALL {
            config.modules.get_mut(&id).unwrap().enabled =
                matches!(id, ModuleId::Cpu | ModuleId::Battery);
        }

        let mut low = sample_snapshot();
        low.cpu.as_mut().unwrap().total_pct = 9.0;
        low.battery.as_mut().unwrap().percent = 9.0;
        low.battery.as_mut().unwrap().state = BatteryState::Discharging;

        let mut high = sample_snapshot();
        high.cpu.as_mut().unwrap().total_pct = 100.0;
        high.battery.as_mut().unwrap().percent = 100.0;
        high.battery.as_mut().unwrap().state = BatteryState::Charging;

        let low_layout = compute_menu_bar_layout(&low, &config);
        let high_layout = compute_menu_bar_layout(&high, &config);

        assert_eq!(low_layout.segments[1].width, high_layout.segments[1].width);
        assert!(high_layout.segments[2].width >= low_layout.segments[2].width);
        assert_eq!(low_layout.segments[2].x, high_layout.segments[2].x);
        assert!(high_layout.total_width >= low_layout.total_width);
    }
}
