use crate::config::{ColorMode, Config, DiskMenuFormat, ModuleConfig, RamMenuFormat, WidgetStyle};
use crate::model::ModuleId;
use crate::ui::status_bar::is_dark_appearance;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly, Message};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSApplication, NSBackingStoreType,
    NSBezierPath, NSBezelStyle, NSButton, NSButtonType, NSColor, NSControlSize,
    NSControlStateValueOff, NSControlStateValueOn, NSFont, NSFontWeightMedium, NSFontWeightRegular,
    NSFontWeightSemibold, NSImage, NSLineBreakMode, NSPopUpButton, NSSegmentDistribution,
    NSSegmentStyle, NSSegmentSwitchTracking, NSSegmentedControl, NSStepper, NSSwitch, NSTabView,
    NSTabViewItem, NSTabViewType, NSTextAlignment, NSTextField, NSView,
    NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
    NSWindow, NSWindowDelegate, NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{
    NSArray, NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString,
};
use std::cell::RefCell;
use std::rc::{Rc, Weak};

const WIN_WIDTH: f64 = 480.0;
const WIN_HEIGHT: f64 = 438.0;
const BANNER_EXTRA_H: f64 = 34.0;
const OUTER_PAD: f64 = 20.0;
const INNER_W: f64 = WIN_WIDTH - OUTER_PAD * 2.0;
const HEADER_H: f64 = 46.0;
const BANNER_H: f64 = 28.0;
const CARD_PAD_X: f64 = 14.0;
const CARD_RADIUS: f64 = 10.0;
const MODULE_ROW_H: f64 = 29.0;

const WIDGET_STYLES: [(WidgetStyle, &str); 4] = [
    (WidgetStyle::Label, "Label"),
    (WidgetStyle::MiniBar, "Mini Bar"),
    (WidgetStyle::Sparkline, "Sparkline"),
    (WidgetStyle::Combined, "Combined"),
];

const RAM_FORMATS: [(RamMenuFormat, &str); 2] = [
    (RamMenuFormat::Percent, "Percent"),
    (RamMenuFormat::Gigabytes, "Gigabytes"),
];

const DISK_FORMATS: [(DiskMenuFormat, &str); 3] = [
    (DiskMenuFormat::PercentUsed, "Percent Used"),
    (DiskMenuFormat::FreeGb, "Free GB"),
    (DiskMenuFormat::ReadWrite, "Read / Write"),
];

/// Callbacks invoked by `SettingsWindowController` when the user edits preferences.
#[derive(Clone)]
pub struct SettingsCallbacks {
    pub on_change: Rc<dyn Fn(Config)>,
    pub on_open_config: Rc<dyn Fn()>,
    pub on_reset_default: Rc<dyn Fn() -> Config>,
}

/// Manages the optional retained window handle so closing drops the reference cleanly.
#[derive(Debug)]
struct WindowSlot<T> {
    window: Option<T>,
}

impl<T> Default for WindowSlot<T> {
    fn default() -> Self {
        Self { window: None }
    }
}

impl<T> WindowSlot<T> {
    fn is_open(&self) -> bool {
        self.window.is_some()
    }

    fn set(&mut self, window: T) {
        self.window = Some(window);
    }

    fn as_ref(&self) -> Option<&T> {
        self.window.as_ref()
    }

    fn clear(&mut self) -> Option<T> {
        self.window.take()
    }
}

#[derive(Clone, Copy)]
enum BannerKind {
    Card,
    Hairline,
    SelectionPill,
    Warning,
    Error,
}

struct SettingsCardViewIvars {
    kind: BannerKind,
    radius: f64,
}

define_class!(
    // SAFETY: NSView subclass is main-thread only and does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SettingsCardViewIvars]
    struct SettingsCardView;

    impl SettingsCardView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty_rect: NSRect) {
            let dark = is_dark_appearance(self);
            let bounds = self.bounds();
            let kind = self.ivars().kind;
            match kind {
                BannerKind::Hairline => {
                    let color = if dark {
                        srgb(1.0, 1.0, 1.0, 0.10)
                    } else {
                        srgb(0.0, 0.0, 0.0, 0.08)
                    };
                    color.setFill();
                    NSBezierPath::fillRect(bounds);
                }
                BannerKind::SelectionPill => {
                    let fill = if dark {
                        srgb(0.28, 0.62, 1.0, 0.20)
                    } else {
                        srgb(0.04, 0.48, 0.96, 0.12)
                    };
                    fill.setFill();
                    let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                        bounds,
                        self.ivars().radius,
                        self.ivars().radius,
                    );
                    path.fill();
                }
                BannerKind::Card | BannerKind::Warning | BannerKind::Error => {
                    let rect = inset_rect(bounds, 0.5);
                    let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                        rect,
                        self.ivars().radius,
                        self.ivars().radius,
                    );
                    let (fill, border) = match (kind, dark) {
                        (BannerKind::Card, true) => {
                            (srgb(1.0, 1.0, 1.0, 0.055), srgb(1.0, 1.0, 1.0, 0.11))
                        }
                        (BannerKind::Card, false) => {
                            (srgb(1.0, 1.0, 1.0, 0.68), srgb(0.0, 0.0, 0.0, 0.09))
                        }
                        (BannerKind::Warning, true) => {
                            (srgb(1.0, 0.70, 0.25, 0.16), srgb(1.0, 0.70, 0.25, 0.38))
                        }
                        (BannerKind::Warning, false) => {
                            (srgb(0.86, 0.48, 0.04, 0.12), srgb(0.86, 0.48, 0.04, 0.34))
                        }
                        (BannerKind::Error, true) => {
                            (srgb(1.0, 0.36, 0.34, 0.16), srgb(1.0, 0.36, 0.34, 0.42))
                        }
                        (BannerKind::Error, false) => {
                            (srgb(0.85, 0.18, 0.18, 0.10), srgb(0.85, 0.18, 0.18, 0.32))
                        }
                        _ => unreachable!(),
                    };
                    fill.setFill();
                    path.fill();
                    border.setStroke();
                    path.setLineWidth(0.75);
                    path.stroke();
                }
            }
        }
    }
);

impl SettingsCardView {
    fn new(mtm: MainThreadMarker, frame: NSRect, kind: BannerKind, radius: f64) -> Retained<Self> {
        let this = mtm
            .alloc::<Self>()
            .set_ivars(SettingsCardViewIvars { kind, radius });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

define_class!(
    // SAFETY: NSView subclass is main-thread only and does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    struct SettingsFlippedView;

    impl SettingsFlippedView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

impl SettingsFlippedView {
    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        unsafe { msg_send![mtm.alloc::<Self>(), initWithFrame: frame] }
    }
}

struct ModuleRowControls {
    highlight: Retained<SettingsCardView>,
    select_btn: Retained<NSButton>,
    up_btn: Retained<NSButton>,
    down_btn: Retained<NSButton>,
    toggle: Retained<NSSwitch>,
}

struct SettingsControls {
    root_view: Retained<SettingsFlippedView>,
    tab_segment: Retained<NSSegmentedControl>,
    tab_view: Retained<NSTabView>,
    banner_warn: Retained<SettingsCardView>,
    banner_err: Retained<SettingsCardView>,
    banner_warn_label: Retained<NSTextField>,
    banner_err_label: Retained<NSTextField>,

    // General tab
    refresh_field: Retained<NSTextField>,
    refresh_stepper: Retained<NSStepper>,
    popover_refresh_field: Retained<NSTextField>,
    popover_refresh_stepper: Retained<NSStepper>,
    color_mode_segment: Retained<NSSegmentedControl>,
    launch_at_login_switch: Retained<NSSwitch>,

    // Modules tab
    module_rows: Vec<ModuleRowControls>,
    detail_title: Retained<NSTextField>,
    detail_hint: Retained<NSTextField>,
    style_popup: Retained<NSPopUpButton>,
    format_label: Retained<NSTextField>,
    format_popup: Retained<NSPopUpButton>,
    format_empty_label: Retained<NSTextField>,
    ram_pressure_label: Retained<NSTextField>,
    ram_pressure_switch: Retained<NSSwitch>,
    module_refresh_field: Retained<NSTextField>,
    warn_field: Retained<NSTextField>,
    crit_field: Retained<NSTextField>,
    show_temp_switch: Retained<NSSwitch>,
    show_power_switch: Retained<NSSwitch>,
    show_extra_switch: Retained<NSSwitch>,
}

struct WindowBundle {
    window: Retained<NSWindow>,
    controls: SettingsControls,
    _delegate: Retained<SettingsWindowDelegate>,
    _target: Retained<SettingsActionTarget>,
}

struct SettingsState {
    config: Config,
    config_error: Option<String>,
    validation_error: Option<String>,
    selected_module: ModuleId,
    active_tab: usize,
    callbacks: SettingsCallbacks,
    window_slot: WindowSlot<WindowBundle>,
}

struct DelegateIvars {
    state: Weak<RefCell<SettingsState>>,
}

define_class!(
    // SAFETY: NSObject subclass is main-thread only and does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DelegateIvars]
    struct SettingsWindowDelegate;

    unsafe impl NSObjectProtocol for SettingsWindowDelegate {}

    unsafe impl NSWindowDelegate for SettingsWindowDelegate {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notification: &NSNotification) {
            let _self_pin = self.retain();
            let Some(state_rc) = self.ivars().state.upgrade() else {
                return;
            };
            let Ok(mut state) = state_rc.try_borrow_mut() else {
                return;
            };
            // Keep the bundle alive until this delegate method finishes returning to AppKit.
            let _dropped = handle_window_closed_state(&mut state);
        }
    }
);

impl SettingsWindowDelegate {
    fn new(mtm: MainThreadMarker, state: Weak<RefCell<SettingsState>>) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(DelegateIvars { state });
        unsafe { msg_send![super(this), init] }
    }
}

struct TargetIvars {
    mtm: MainThreadMarker,
    state: Weak<RefCell<SettingsState>>,
}

define_class!(
    // SAFETY: NSObject subclass is main-thread only and does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = TargetIvars]
    struct SettingsActionTarget;

    impl SettingsActionTarget {
        #[unsafe(method(switchTab:))]
        fn switch_tab(&self, sender: Option<&AnyObject>) {
            let Some(seg) = sender.and_then(|s| s.downcast_ref::<NSSegmentedControl>()) else {
                return;
            };
            let idx = seg.selectedSegment().clamp(0, 1) as usize;
            self.with_state(|state| {
                state.active_tab = idx;
                if let Some(bundle) = state.window_slot.as_ref() {
                    bundle.controls.tab_view.selectTabViewItemAtIndex(idx as isize);
                }
            });
        }

        #[unsafe(method(generalRefreshFieldChanged:))]
        fn general_refresh_field_changed(&self, sender: Option<&AnyObject>) {
            let Some(field) = sender.and_then(|s| s.downcast_ref::<NSTextField>()) else {
                return;
            };
            let text = field.stringValue().to_string();
            self.apply_parsed_change(|cfg| {
                let secs = parse_positive_u64(&text, "Menu Bar Refresh")?;
                cfg.general.refresh_interval_secs = secs;
                Ok(())
            });
        }

        #[unsafe(method(generalRefreshStepperChanged:))]
        fn general_refresh_stepper_changed(&self, sender: Option<&AnyObject>) {
            let Some(stepper) = sender.and_then(|s| s.downcast_ref::<NSStepper>()) else {
                return;
            };
            let secs = stepper.integerValue().max(1) as u64;
            self.apply_parsed_change(|cfg| {
                cfg.general.refresh_interval_secs = secs;
                Ok(())
            });
        }

        #[unsafe(method(popoverRefreshFieldChanged:))]
        fn popover_refresh_field_changed(&self, sender: Option<&AnyObject>) {
            let Some(field) = sender.and_then(|s| s.downcast_ref::<NSTextField>()) else {
                return;
            };
            let text = field.stringValue().to_string();
            self.apply_parsed_change(|cfg| {
                let secs = parse_positive_u64(&text, "Popover Refresh")?;
                cfg.general.popover_refresh_secs = secs;
                Ok(())
            });
        }

        #[unsafe(method(popoverRefreshStepperChanged:))]
        fn popover_refresh_stepper_changed(&self, sender: Option<&AnyObject>) {
            let Some(stepper) = sender.and_then(|s| s.downcast_ref::<NSStepper>()) else {
                return;
            };
            let secs = stepper.integerValue().max(1) as u64;
            self.apply_parsed_change(|cfg| {
                cfg.general.popover_refresh_secs = secs;
                Ok(())
            });
        }

        #[unsafe(method(colorModeChanged:))]
        fn color_mode_changed(&self, sender: Option<&AnyObject>) {
            let Some(seg) = sender.and_then(|s| s.downcast_ref::<NSSegmentedControl>()) else {
                return;
            };
            let mode = if seg.selectedSegment() == 1 {
                ColorMode::Threshold
            } else {
                ColorMode::Monochrome
            };
            self.apply_parsed_change(|cfg| {
                cfg.general.color_mode = mode;
                Ok(())
            });
        }

        #[unsafe(method(launchAtLoginChanged:))]
        fn launch_at_login_changed(&self, sender: Option<&AnyObject>) {
            let Some(sw) = sender.and_then(|s| s.downcast_ref::<NSSwitch>()) else {
                return;
            };
            let enabled = sw.state() == NSControlStateValueOn;
            self.apply_parsed_change(|cfg| {
                cfg.general.launch_at_login = enabled;
                Ok(())
            });
        }

        #[unsafe(method(openConfigFile:))]
        fn open_config_file(&self, _sender: Option<&AnyObject>) {
            let cb = self.with_state(|state| Rc::clone(&state.callbacks.on_open_config));
            if let Some(cb) = cb {
                cb();
            }
        }

        #[unsafe(method(resetDefaults:))]
        fn reset_defaults(&self, _sender: Option<&AnyObject>) {
            let alert = NSAlert::new(self.ivars().mtm);
            alert.setAlertStyle(NSAlertStyle::Warning);
            alert.setMessageText(&NSString::from_str("Reset Default Settings?"));
            alert.setInformativeText(&NSString::from_str(
                "All Macstats preferences will revert to their defaults and overwrite config.toml.",
            ));
            alert.addButtonWithTitle(&NSString::from_str("Reset"));
            alert.addButtonWithTitle(&NSString::from_str("Cancel"));
            if alert.runModal() != NSAlertFirstButtonReturn {
                return;
            }
            let cb = self.with_state(|state| Rc::clone(&state.callbacks.on_reset_default));
            let Some(cb) = cb else { return };
            let next_cfg = cb();
            self.with_state(|state| {
                state.config = next_cfg;
                state.validation_error = None;
                sync_ui_from_state(state);
            });
        }

        #[unsafe(method(selectModuleRow:))]
        fn select_module_row(&self, sender: Option<&AnyObject>) {
            let Some(btn) = sender.and_then(|s| s.downcast_ref::<NSButton>()) else {
                return;
            };
            let idx = btn.tag();
            if idx < 0 {
                return;
            }
            self.with_state(|state| {
                if let Some(&id) = state.config.module_order.get(idx as usize) {
                    state.selected_module = id;
                    state.validation_error = None;
                    sync_ui_from_state(state);
                }
            });
        }

        #[unsafe(method(moveModuleUp:))]
        fn move_module_up(&self, sender: Option<&AnyObject>) {
            let Some(btn) = sender.and_then(|s| s.downcast_ref::<NSButton>()) else {
                return;
            };
            let idx = btn.tag() as usize;
            if idx == 0 {
                return;
            }
            self.apply_parsed_change(|cfg| {
                if idx < cfg.module_order.len() {
                    cfg.module_order.swap(idx, idx - 1);
                }
                Ok(())
            });
        }

        #[unsafe(method(moveModuleDown:))]
        fn move_module_down(&self, sender: Option<&AnyObject>) {
            let Some(btn) = sender.and_then(|s| s.downcast_ref::<NSButton>()) else {
                return;
            };
            let idx = btn.tag() as usize;
            self.apply_parsed_change(|cfg| {
                if idx + 1 < cfg.module_order.len() {
                    cfg.module_order.swap(idx, idx + 1);
                }
                Ok(())
            });
        }

        #[unsafe(method(toggleModuleEnabled:))]
        fn toggle_module_enabled(&self, sender: Option<&AnyObject>) {
            let Some(sw) = sender.and_then(|s| s.downcast_ref::<NSSwitch>()) else {
                return;
            };
            let idx = sw.tag() as usize;
            let enabled = sw.state() == NSControlStateValueOn;
            self.apply_parsed_change(|cfg| {
                if let Some(&id) = cfg.module_order.get(idx) {
                    module_mut(cfg, id).enabled = enabled;
                }
                Ok(())
            });
        }

        #[unsafe(method(widgetStyleChanged:))]
        fn widget_style_changed(&self, sender: Option<&AnyObject>) {
            let Some(popup) = sender.and_then(|s| s.downcast_ref::<NSPopUpButton>()) else {
                return;
            };
            let idx = popup.indexOfSelectedItem();
            let Some((style, _)) = WIDGET_STYLES.get(idx.max(0) as usize).copied() else {
                return;
            };
            self.apply_selected_module_change(|m, _| {
                m.widget_style = style;
                Ok(())
            });
        }

        #[unsafe(method(formatChanged:))]
        fn format_changed(&self, sender: Option<&AnyObject>) {
            let Some(popup) = sender.and_then(|s| s.downcast_ref::<NSPopUpButton>()) else {
                return;
            };
            let idx = popup.indexOfSelectedItem().max(0) as usize;
            self.apply_selected_module_change(|m, id| {
                match id {
                    ModuleId::Ram => {
                        if let Some((fmt, _)) = RAM_FORMATS.get(idx).copied() {
                            m.ram_format = fmt;
                        }
                    }
                    ModuleId::Disk => {
                        if let Some((fmt, _)) = DISK_FORMATS.get(idx).copied() {
                            m.disk_format = fmt;
                        }
                    }
                    _ => {}
                }
                Ok(())
            });
        }

        #[unsafe(method(ramPressureChanged:))]
        fn ram_pressure_changed(&self, sender: Option<&AnyObject>) {
            let Some(sw) = sender.and_then(|s| s.downcast_ref::<NSSwitch>()) else {
                return;
            };
            let enabled = sw.state() == NSControlStateValueOn;
            self.apply_selected_module_change(|m, _| {
                m.ram_use_memory_pressure = enabled;
                Ok(())
            });
        }

        #[unsafe(method(moduleRefreshChanged:))]
        fn module_refresh_changed(&self, sender: Option<&AnyObject>) {
            let Some(field) = sender.and_then(|s| s.downcast_ref::<NSTextField>()) else {
                return;
            };
            let text = field.stringValue().to_string();
            self.apply_selected_module_change(|m, _| {
                let trimmed = text.trim();
                m.refresh_interval_secs = if trimmed.is_empty() {
                    None
                } else {
                    Some(parse_positive_u64(trimmed, "Refresh Override")?)
                };
                Ok(())
            });
        }

        #[unsafe(method(warningThresholdChanged:))]
        fn warning_threshold_changed(&self, sender: Option<&AnyObject>) {
            let Some(field) = sender.and_then(|s| s.downcast_ref::<NSTextField>()) else {
                return;
            };
            let text = field.stringValue().to_string();
            self.apply_selected_module_change(|m, _| {
                m.warning_threshold = parse_percent(&text, "Warning threshold")?;
                Ok(())
            });
        }

        #[unsafe(method(criticalThresholdChanged:))]
        fn critical_threshold_changed(&self, sender: Option<&AnyObject>) {
            let Some(field) = sender.and_then(|s| s.downcast_ref::<NSTextField>()) else {
                return;
            };
            let text = field.stringValue().to_string();
            self.apply_selected_module_change(|m, _| {
                m.critical_threshold = parse_percent(&text, "Critical threshold")?;
                Ok(())
            });
        }

        #[unsafe(method(showTempChanged:))]
        fn show_temp_changed(&self, sender: Option<&AnyObject>) {
            let Some(sw) = sender.and_then(|s| s.downcast_ref::<NSSwitch>()) else {
                return;
            };
            let enabled = sw.state() == NSControlStateValueOn;
            self.apply_selected_module_change(|m, _| {
                m.show_temp_in_popover = enabled;
                Ok(())
            });
        }

        #[unsafe(method(showPowerChanged:))]
        fn show_power_changed(&self, sender: Option<&AnyObject>) {
            let Some(sw) = sender.and_then(|s| s.downcast_ref::<NSSwitch>()) else {
                return;
            };
            let enabled = sw.state() == NSControlStateValueOn;
            self.apply_selected_module_change(|m, _| {
                m.show_power_in_popover = enabled;
                Ok(())
            });
        }

        #[unsafe(method(showExtraChanged:))]
        fn show_extra_changed(&self, sender: Option<&AnyObject>) {
            let Some(sw) = sender.and_then(|s| s.downcast_ref::<NSSwitch>()) else {
                return;
            };
            let enabled = sw.state() == NSControlStateValueOn;
            self.apply_selected_module_change(|m, _| {
                m.show_extra_in_menu_bar = enabled;
                Ok(())
            });
        }
    }
);

impl SettingsActionTarget {
    fn new(mtm: MainThreadMarker, state: Weak<RefCell<SettingsState>>) -> Retained<Self> {
        let this = mtm
            .alloc::<Self>()
            .set_ivars(TargetIvars { mtm, state });
        unsafe { msg_send![super(this), init] }
    }

    fn with_state<R>(&self, f: impl FnOnce(&mut SettingsState) -> R) -> Option<R> {
        let rc = self.ivars().state.upgrade()?;
        let mut guard = rc.try_borrow_mut().ok()?;
        Some(f(&mut guard))
    }

    fn apply_selected_module_change(
        &self,
        mutate: impl FnOnce(&mut ModuleConfig, ModuleId) -> Result<(), String>,
    ) {
        let pending = self.with_state(|state| {
            let mut candidate = state.config.clone();
            let id = state.selected_module;
            match mutate(module_mut(&mut candidate, id), id)
                .and_then(|()| candidate.validate().map_err(|e| e.to_string()))
            {
                Ok(()) => {
                    state.config = candidate.clone();
                    state.validation_error = None;
                    sync_ui_from_state(state);
                    Some((Rc::clone(&state.callbacks.on_change), candidate))
                }
                Err(msg) => {
                    state.validation_error = Some(msg);
                    sync_ui_from_state(state);
                    None
                }
            }
        });
        if let Some(Some((cb, cfg))) = pending {
            cb(cfg);
        }
    }

    fn apply_parsed_change(&self, mutate: impl FnOnce(&mut Config) -> Result<(), String>) {
        let pending = self.with_state(|state| {
            let mut candidate = state.config.clone();
            match mutate(&mut candidate)
                .and_then(|()| candidate.validate().map_err(|e| e.to_string()))
            {
                Ok(()) => {
                    state.config = candidate.clone();
                    state.validation_error = None;
                    sync_ui_from_state(state);
                    Some((Rc::clone(&state.callbacks.on_change), candidate))
                }
                Err(msg) => {
                    state.validation_error = Some(msg);
                    sync_ui_from_state(state);
                    None
                }
            }
        });
        if let Some(Some((cb, cfg))) = pending {
            cb(cfg);
        }
    }
}

/// Lazily constructed native macOS Settings window controller.
pub struct SettingsWindowController {
    mtm: MainThreadMarker,
    state: Rc<RefCell<SettingsState>>,
}

impl SettingsWindowController {
    /// Creates a controller without allocating any `NSWindow` until `show()` is called.
    pub fn new(mtm: MainThreadMarker, callbacks: SettingsCallbacks) -> Self {
        let config = Config::default();
        let selected_module = config.module_order.first().copied().unwrap_or(ModuleId::Cpu);
        let state = Rc::new(RefCell::new(SettingsState {
            config,
            config_error: None,
            validation_error: None,
            selected_module,
            active_tab: 0,
            callbacks,
            window_slot: WindowSlot::default(),
        }));
        Self { mtm, state }
    }

    /// Lazily creates the Settings window (if closed), syncs state, and brings it to front.
    pub fn show(&mut self, config: &Config, config_error: Option<&str>) {
        {
            let mut st = self.state.borrow_mut();
            st.config = config.clone();
            st.config_error = config_error.map(str::to_owned);
            st.validation_error = None;
            if !st.config.module_order.contains(&st.selected_module) {
                st.selected_module = st
                    .config
                    .module_order
                    .first()
                    .copied()
                    .unwrap_or(ModuleId::Cpu);
            }
            if !st.window_slot.is_open() {
                let bundle = build_window_bundle(self.mtm, Rc::downgrade(&self.state));
                st.window_slot.set(bundle);
            }
            sync_ui_from_state(&st);
        }

        let app = NSApplication::sharedApplication(self.mtm);
        app.activate();
        if let Some(bundle) = self.state.borrow().window_slot.as_ref() {
            bundle.window.makeKeyAndOrderFront(None);
        }
    }

    /// Updates displayed values and error banner if the Settings window is currently open.
    pub fn sync_config(&self, config: &Config, config_error: Option<&str>) {
        let mut st = self.state.borrow_mut();
        st.config = config.clone();
        st.config_error = config_error.map(str::to_owned);
        if config_error.is_none() {
            st.validation_error = None;
        }
        if !st.config.module_order.contains(&st.selected_module) {
            st.selected_module = st
                .config
                .module_order
                .first()
                .copied()
                .unwrap_or(ModuleId::Cpu);
        }
        if st.window_slot.is_open() {
            sync_ui_from_state(&st);
        }
    }

    /// Returns `true` when the Settings `NSWindow` is currently retained and open.
    pub fn is_open(&self) -> bool {
        self.state.borrow().window_slot.is_open()
    }

    /// Releases the retained `NSWindow` reference when the window closes.
    pub fn handle_window_closed(&mut self) {
        let _dropped = handle_window_closed_state(&mut self.state.borrow_mut());
    }
}

fn handle_window_closed_state(state: &mut SettingsState) -> Option<WindowBundle> {
    let dropped = state.window_slot.clear();
    if let Some(bundle) = dropped.as_ref() {
        bundle.window.setDelegate(None);
    }
    state.validation_error = None;
    dropped
}

fn build_window_bundle(
    mtm: MainThreadMarker,
    weak_state: Weak<RefCell<SettingsState>>,
) -> WindowBundle {
    let content_rect = NSRect::new(NSPoint::ZERO, NSSize::new(WIN_WIDTH, WIN_HEIGHT));
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::FullSizeContentView;
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            mtm.alloc(),
            content_rect,
            style,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    window.setTitle(&NSString::from_str("Macstats Settings"));
    window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    window.setTitlebarAppearsTransparent(true);
    window.setMovableByWindowBackground(true);
    // Keep release ownership strictly in WindowSlot so closing never over-releases.
    unsafe { window.setReleasedWhenClosed(false) };

    let delegate = SettingsWindowDelegate::new(mtm, Weak::clone(&weak_state));
    window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));

    let target = SettingsActionTarget::new(mtm, weak_state);
    let effect_view = NSVisualEffectView::initWithFrame(mtm.alloc(), content_rect);
    effect_view.setMaterial(NSVisualEffectMaterial::WindowBackground);
    effect_view.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    effect_view.setState(NSVisualEffectState::Active);

    let root_view = SettingsFlippedView::new(mtm, content_rect);
    effect_view.addSubview(&root_view);
    window.setContentView(Some(&effect_view));

    let controls = build_controls(mtm, &root_view, &target);
    window.center();

    WindowBundle {
        window,
        controls,
        _delegate: delegate,
        _target: target,
    }
}

fn build_controls(
    mtm: MainThreadMarker,
    root: &SettingsFlippedView,
    target: &SettingsActionTarget,
) -> SettingsControls {
    // Unified clean header with centered segmented tab switcher.
    let seg_labels = NSArray::from_slice(&[
        &*NSString::from_str("General"),
        &*NSString::from_str("Modules"),
    ]);
    let tab_segment = unsafe {
        NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &seg_labels,
            NSSegmentSwitchTracking::SelectOne,
            Some(target),
            Some(sel!(switchTab:)),
            mtm,
        )
    };
    tab_segment.setSegmentStyle(NSSegmentStyle::Rounded);
    tab_segment.setSegmentDistribution(NSSegmentDistribution::FillEqually);
    tab_segment.setFrame(NSRect::new(
        NSPoint::new((WIN_WIDTH - 196.0) * 0.5, 11.0),
        NSSize::new(196.0, 24.0),
    ));
    root.addSubview(&tab_segment);

    let header_sep = SettingsCardView::new(
        mtm,
        NSRect::new(NSPoint::new(0.0, HEADER_H), NSSize::new(WIN_WIDTH, 1.0)),
        BannerKind::Hairline,
        0.0,
    );
    root.addSubview(&header_sep);

    // Inline warning / validation banners (shown when needed).
    let banner_rect = NSRect::new(
        NSPoint::new(OUTER_PAD, HEADER_H + 8.0),
        NSSize::new(INNER_W, BANNER_H),
    );
    let banner_warn = SettingsCardView::new(mtm, banner_rect, BannerKind::Warning, 8.0);
    let banner_warn_label = make_banner_label(mtm, true);
    banner_warn.addSubview(&banner_warn_label);
    banner_warn.setHidden(true);
    root.addSubview(&banner_warn);

    let banner_err = SettingsCardView::new(mtm, banner_rect, BannerKind::Error, 8.0);
    let banner_err_label = make_banner_label(mtm, false);
    banner_err.addSubview(&banner_err_label);
    banner_err.setHidden(true);
    root.addSubview(&banner_err);

    // Tabless NSTabView.
    let tab_h = WIN_HEIGHT - HEADER_H - 26.0;
    let tab_view = NSTabView::initWithFrame(
        mtm.alloc(),
        NSRect::new(
            NSPoint::new(OUTER_PAD, HEADER_H + 12.0),
            NSSize::new(INNER_W, tab_h),
        ),
    );
    tab_view.setTabViewType(NSTabViewType::NoTabsNoBorder);
    tab_view.setDrawsBackground(false);

    // General tab.
    let general_view = SettingsFlippedView::new(
        mtm,
        NSRect::new(NSPoint::ZERO, NSSize::new(INNER_W, tab_h)),
    );
    let (
        refresh_field,
        refresh_stepper,
        popover_refresh_field,
        popover_refresh_stepper,
        color_mode_segment,
        launch_at_login_switch,
    ) = build_general_tab(mtm, &general_view, target);
    let general_item = unsafe {
        NSTabViewItem::initWithIdentifier(mtm.alloc(), Some(&NSString::from_str("general")))
    };
    general_item.setView(Some(&general_view));
    tab_view.addTabViewItem(&general_item);

    // Modules tab.
    let modules_view = SettingsFlippedView::new(
        mtm,
        NSRect::new(NSPoint::ZERO, NSSize::new(INNER_W, tab_h)),
    );
    let (
        module_rows,
        detail_title,
        detail_hint,
        style_popup,
        format_label,
        format_popup,
        format_empty_label,
        ram_pressure_label,
        ram_pressure_switch,
        module_refresh_field,
        warn_field,
        crit_field,
        show_temp_switch,
        show_power_switch,
        show_extra_switch,
    ) = build_modules_tab(mtm, &modules_view, target);
    let modules_item = unsafe {
        NSTabViewItem::initWithIdentifier(mtm.alloc(), Some(&NSString::from_str("modules")))
    };
    modules_item.setView(Some(&modules_view));
    tab_view.addTabViewItem(&modules_item);

    root.addSubview(&tab_view);

    SettingsControls {
        root_view: root.retain(),
        tab_segment,
        tab_view,
        banner_warn,
        banner_err,
        banner_warn_label,
        banner_err_label,
        refresh_field,
        refresh_stepper,
        popover_refresh_field,
        popover_refresh_stepper,
        color_mode_segment,
        launch_at_login_switch,
        module_rows,
        detail_title,
        detail_hint,
        style_popup,
        format_label,
        format_popup,
        format_empty_label,
        ram_pressure_label,
        ram_pressure_switch,
        module_refresh_field,
        warn_field,
        crit_field,
        show_temp_switch,
        show_power_switch,
        show_extra_switch,
    }
}

fn build_general_tab(
    mtm: MainThreadMarker,
    container: &SettingsFlippedView,
    target: &SettingsActionTarget,
) -> (
    Retained<NSTextField>,
    Retained<NSStepper>,
    Retained<NSTextField>,
    Retained<NSStepper>,
    Retained<NSSegmentedControl>,
    Retained<NSSwitch>,
) {
    let section_lbl = make_label(
        mtm,
        "POLLING & APPEARANCE",
        system_font(10.5, unsafe { NSFontWeightSemibold }),
        &NSColor::secondaryLabelColor(),
        NSTextAlignment::Left,
    );
    section_lbl.setFrame(NSRect::new(
        NSPoint::new(4.0, 2.0),
        NSSize::new(220.0, 14.0),
    ));
    container.addSubview(&section_lbl);

    let row_h = 40.0;
    let card_h = row_h * 4.0;
    let card = SettingsCardView::new(
        mtm,
        NSRect::new(NSPoint::new(0.0, 22.0), NSSize::new(INNER_W, card_h)),
        BannerKind::Card,
        CARD_RADIUS,
    );

    // Row 1: refresh_interval_secs.
    add_row_label(mtm, &card, "Menu Bar Refresh", 0.0, row_h);
    let (refresh_field, refresh_stepper) = add_interval_control(
        mtm,
        &card,
        0.0,
        row_h,
        target,
        sel!(generalRefreshFieldChanged:),
        sel!(generalRefreshStepperChanged:),
    );
    add_divider(mtm, &card, row_h);

    // Row 2: popover_refresh_secs.
    add_row_label(mtm, &card, "Popover Refresh", row_h, row_h);
    let (popover_refresh_field, popover_refresh_stepper) = add_interval_control(
        mtm,
        &card,
        row_h,
        row_h,
        target,
        sel!(popoverRefreshFieldChanged:),
        sel!(popoverRefreshStepperChanged:),
    );
    add_divider(mtm, &card, row_h * 2.0);

    // Row 3: color_mode.
    add_row_label(mtm, &card, "Color Mode", row_h * 2.0, row_h);
    let mode_labels = NSArray::from_slice(&[
        &*NSString::from_str("Monochrome"),
        &*NSString::from_str("Threshold"),
    ]);
    let color_mode_segment = unsafe {
        NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &mode_labels,
            NSSegmentSwitchTracking::SelectOne,
            Some(target),
            Some(sel!(colorModeChanged:)),
            mtm,
        )
    };
    color_mode_segment.setSegmentStyle(NSSegmentStyle::Rounded);
    color_mode_segment.setSegmentDistribution(NSSegmentDistribution::FillEqually);
    color_mode_segment.setControlSize(NSControlSize::Small);
    color_mode_segment.setFrame(NSRect::new(
        NSPoint::new(INNER_W - CARD_PAD_X - 180.0, row_h * 2.0 + 9.0),
        NSSize::new(180.0, 22.0),
    ));
    card.addSubview(&color_mode_segment);
    add_divider(mtm, &card, row_h * 3.0);

    // Row 4: launch_at_login (modern NSSwitch).
    add_row_label(mtm, &card, "Launch at Login", row_h * 3.0, row_h);
    let launch_at_login_switch = make_switch(
        mtm,
        NSControlSize::Small,
        target,
        sel!(launchAtLoginChanged:),
    );
    launch_at_login_switch.setFrame(NSRect::new(
        NSPoint::new(INNER_W - CARD_PAD_X - 34.0, row_h * 3.0 + 11.0),
        NSSize::new(34.0, 18.0),
    ));
    card.addSubview(&launch_at_login_switch);
    container.addSubview(&card);

    // Configuration card.
    let cfg_header_y = 22.0 + card_h + 18.0;
    let cfg_header = make_label(
        mtm,
        "CONFIGURATION",
        system_font(10.5, unsafe { NSFontWeightSemibold }),
        &NSColor::secondaryLabelColor(),
        NSTextAlignment::Left,
    );
    cfg_header.setFrame(NSRect::new(
        NSPoint::new(4.0, cfg_header_y),
        NSSize::new(220.0, 14.0),
    ));
    container.addSubview(&cfg_header);

    let cfg_card = SettingsCardView::new(
        mtm,
        NSRect::new(
            NSPoint::new(0.0, cfg_header_y + 20.0),
            NSSize::new(INNER_W, 56.0),
        ),
        BannerKind::Card,
        CARD_RADIUS,
    );
    let file_title = make_label(
        mtm,
        "config.toml",
        system_font(13.0, unsafe { NSFontWeightMedium }),
        &NSColor::labelColor(),
        NSTextAlignment::Left,
    );
    file_title.setFrame(NSRect::new(
        NSPoint::new(CARD_PAD_X, 11.0),
        NSSize::new(150.0, 17.0),
    ));
    cfg_card.addSubview(&file_title);

    let full_path = Config::default_path().display().to_string();
    let path_sub = make_label(
        mtm,
        "~/.config/macstats",
        system_font(11.0, unsafe { NSFontWeightRegular }),
        &NSColor::secondaryLabelColor(),
        NSTextAlignment::Left,
    );
    path_sub.setToolTip(Some(&NSString::from_str(&full_path)));
    path_sub.setFrame(NSRect::new(
        NSPoint::new(CARD_PAD_X, 29.0),
        NSSize::new(150.0, 14.0),
    ));
    cfg_card.addSubview(&path_sub);

    let reset_btn = make_push_button(mtm, "Reset Default", target, sel!(resetDefaults:));
    reset_btn.setFrame(NSRect::new(
        NSPoint::new(INNER_W - CARD_PAD_X - 108.0, 15.0),
        NSSize::new(108.0, 26.0),
    ));
    cfg_card.addSubview(&reset_btn);

    let open_btn = make_push_button(mtm, "Buka config.toml", target, sel!(openConfigFile:));
    open_btn.setFrame(NSRect::new(
        NSPoint::new(INNER_W - CARD_PAD_X - 108.0 - 8.0 - 128.0, 15.0),
        NSSize::new(128.0, 26.0),
    ));
    cfg_card.addSubview(&open_btn);

    container.addSubview(&cfg_card);

    (
        refresh_field,
        refresh_stepper,
        popover_refresh_field,
        popover_refresh_stepper,
        color_mode_segment,
        launch_at_login_switch,
    )
}

#[allow(clippy::type_complexity)]
fn build_modules_tab(
    mtm: MainThreadMarker,
    container: &SettingsFlippedView,
    target: &SettingsActionTarget,
) -> (
    Vec<ModuleRowControls>,
    Retained<NSTextField>,
    Retained<NSTextField>,
    Retained<NSPopUpButton>,
    Retained<NSTextField>,
    Retained<NSPopUpButton>,
    Retained<NSTextField>,
    Retained<NSTextField>,
    Retained<NSSwitch>,
    Retained<NSTextField>,
    Retained<NSTextField>,
    Retained<NSTextField>,
    Retained<NSSwitch>,
    Retained<NSSwitch>,
    Retained<NSSwitch>,
) {
    // Top card: 5 module rows in module_order with select, up/down, NSSwitch.
    let list_h = MODULE_ROW_H * 5.0 + 6.0;
    let list_card = SettingsCardView::new(
        mtm,
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(INNER_W, list_h)),
        BannerKind::Card,
        CARD_RADIUS,
    );

    let mut module_rows = Vec::with_capacity(5);
    for idx in 0..5 {
        let y = 3.0 + idx as f64 * MODULE_ROW_H;
        let highlight = SettingsCardView::new(
            mtm,
            NSRect::new(
                NSPoint::new(6.0, y + 1.0),
                NSSize::new(INNER_W - 12.0, MODULE_ROW_H - 2.0),
            ),
            BannerKind::SelectionPill,
            6.0,
        );
        highlight.setHidden(true);
        list_card.addSubview(&highlight);

        let select_btn = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::from_str(""),
                Some(target),
                Some(sel!(selectModuleRow:)),
                mtm,
            )
        };
        select_btn.setBordered(false);
        select_btn.setButtonType(NSButtonType::MomentaryChange);
        select_btn.setAlignment(NSTextAlignment::Left);
        select_btn.setTag(idx as isize);
        select_btn.setFrame(NSRect::new(
            NSPoint::new(CARD_PAD_X, y + 2.0),
            NSSize::new(INNER_W - CARD_PAD_X * 2.0 - 102.0, MODULE_ROW_H - 4.0),
        ));
        list_card.addSubview(&select_btn);

        let toggle = make_switch(
            mtm,
            NSControlSize::Small,
            target,
            sel!(toggleModuleEnabled:),
        );
        toggle.setTag(idx as isize);
        toggle.setFrame(NSRect::new(
            NSPoint::new(INNER_W - CARD_PAD_X - 34.0, y + 5.5),
            NSSize::new(34.0, 18.0),
        ));
        list_card.addSubview(&toggle);

        let down_btn = make_order_button(
            mtm,
            "chevron.down",
            "↓",
            "Move Down",
            idx as isize,
            target,
            sel!(moveModuleDown:),
        );
        down_btn.setFrame(NSRect::new(
            NSPoint::new(INNER_W - CARD_PAD_X - 34.0 - 10.0 - 22.0, y + 3.5),
            NSSize::new(22.0, 22.0),
        ));
        list_card.addSubview(&down_btn);

        let up_btn = make_order_button(
            mtm,
            "chevron.up",
            "↑",
            "Move Up",
            idx as isize,
            target,
            sel!(moveModuleUp:),
        );
        up_btn.setFrame(NSRect::new(
            NSPoint::new(INNER_W - CARD_PAD_X - 34.0 - 10.0 - 22.0 - 2.0 - 22.0, y + 3.5),
            NSSize::new(22.0, 22.0),
        ));
        list_card.addSubview(&up_btn);

        if idx < 4 {
            add_divider(mtm, &list_card, y + MODULE_ROW_H);
        }

        module_rows.push(ModuleRowControls {
            highlight,
            select_btn,
            up_btn,
            down_btn,
            toggle,
        });
    }
    container.addSubview(&list_card);

    // Bottom card: Selected module detail controls.
    let detail_y = list_h + 10.0;
    let detail_h = 204.0;
    let detail_card = SettingsCardView::new(
        mtm,
        NSRect::new(NSPoint::new(0.0, detail_y), NSSize::new(INNER_W, detail_h)),
        BannerKind::Card,
        CARD_RADIUS,
    );

    let detail_title = make_label(
        mtm,
        "CPU Settings",
        system_font(12.5, unsafe { NSFontWeightSemibold }),
        &NSColor::labelColor(),
        NSTextAlignment::Left,
    );
    detail_title.setFrame(NSRect::new(
        NSPoint::new(CARD_PAD_X, 9.0),
        NSSize::new(160.0, 16.0),
    ));
    detail_card.addSubview(&detail_title);

    let detail_hint = make_label(
        mtm,
        "",
        system_font(10.5, unsafe { NSFontWeightRegular }),
        &NSColor::secondaryLabelColor(),
        NSTextAlignment::Right,
    );
    detail_hint.setFrame(NSRect::new(
        NSPoint::new(INNER_W - CARD_PAD_X - 210.0, 10.0),
        NSSize::new(210.0, 14.0),
    ));
    detail_card.addSubview(&detail_hint);

    // Row 1: widget_style.
    let r1 = 30.0;
    add_compact_label(mtm, &detail_card, "Menu Bar Style", r1);
    let style_popup = NSPopUpButton::initWithFrame_pullsDown(
        mtm.alloc(),
        NSRect::new(NSPoint::new(136.0, r1 - 2.0), NSSize::new(150.0, 24.0)),
        false,
    );
    style_popup.setControlSize(NSControlSize::Small);
    for (_, title) in WIDGET_STYLES {
        style_popup.addItemWithTitle(&NSString::from_str(title));
    }
    unsafe {
        style_popup.setTarget(Some(target));
        style_popup.setAction(Some(sel!(widgetStyleChanged:)));
    }
    detail_card.addSubview(&style_popup);

    // Row 2: ram_format / disk_format + ram_use_memory_pressure.
    let r2 = 59.0;
    let format_label = make_label(
        mtm,
        "Format",
        system_font(12.0, unsafe { NSFontWeightRegular }),
        &NSColor::labelColor(),
        NSTextAlignment::Left,
    );
    format_label.setFrame(NSRect::new(
        NSPoint::new(CARD_PAD_X, r2 + 2.0),
        NSSize::new(112.0, 17.0),
    ));
    detail_card.addSubview(&format_label);

    let format_popup = NSPopUpButton::initWithFrame_pullsDown(
        mtm.alloc(),
        NSRect::new(NSPoint::new(136.0, r2 - 2.0), NSSize::new(124.0, 24.0)),
        false,
    );
    format_popup.setControlSize(NSControlSize::Small);
    unsafe {
        format_popup.setTarget(Some(target));
        format_popup.setAction(Some(sel!(formatChanged:)));
    }
    detail_card.addSubview(&format_popup);

    let format_empty_label = make_label(
        mtm,
        "Default format for this module",
        system_font(11.5, unsafe { NSFontWeightRegular }),
        &NSColor::secondaryLabelColor(),
        NSTextAlignment::Left,
    );
    format_empty_label.setFrame(NSRect::new(
        NSPoint::new(136.0, r2 + 2.0),
        NSSize::new(240.0, 16.0),
    ));
    detail_card.addSubview(&format_empty_label);

    let ram_pressure_label = make_label(
        mtm,
        "Memory Pressure",
        system_font(11.5, unsafe { NSFontWeightRegular }),
        &NSColor::secondaryLabelColor(),
        NSTextAlignment::Right,
    );
    ram_pressure_label.setFrame(NSRect::new(
        NSPoint::new(268.0, r2 + 2.0),
        NSSize::new(110.0, 16.0),
    ));
    detail_card.addSubview(&ram_pressure_label);

    let ram_pressure_switch = make_switch(
        mtm,
        NSControlSize::Small,
        target,
        sel!(ramPressureChanged:),
    );
    ram_pressure_switch.setFrame(NSRect::new(
        NSPoint::new(INNER_W - CARD_PAD_X - 34.0, r2 + 1.0),
        NSSize::new(34.0, 18.0),
    ));
    detail_card.addSubview(&ram_pressure_switch);

    // Row 3: refresh_interval_secs override.
    let r3 = 88.0;
    add_compact_label(mtm, &detail_card, "Refresh Override", r3);
    let module_refresh_field = make_numeric_field(
        mtm,
        "",
        Some("Auto"),
        NSRect::new(NSPoint::new(136.0, r3 - 1.0), NSSize::new(62.0, 22.0)),
        target,
        sel!(moduleRefreshChanged:),
    );
    detail_card.addSubview(&module_refresh_field);
    let unit_note = make_label(
        mtm,
        "sec  (blank = global default)",
        system_font(11.0, unsafe { NSFontWeightRegular }),
        &NSColor::secondaryLabelColor(),
        NSTextAlignment::Left,
    );
    unit_note.setFrame(NSRect::new(
        NSPoint::new(206.0, r3 + 2.0),
        NSSize::new(190.0, 16.0),
    ));
    detail_card.addSubview(&unit_note);

    // Row 4: warning / critical thresholds.
    let r4 = 117.0;
    add_compact_label(mtm, &detail_card, "Thresholds (%)", r4);
    let warn_lbl = make_label(
        mtm,
        "Warn",
        system_font(11.5, unsafe { NSFontWeightRegular }),
        &NSColor::secondaryLabelColor(),
        NSTextAlignment::Left,
    );
    warn_lbl.setFrame(NSRect::new(
        NSPoint::new(136.0, r4 + 2.0),
        NSSize::new(34.0, 16.0),
    ));
    detail_card.addSubview(&warn_lbl);

    let warn_field = make_numeric_field(
        mtm,
        "70",
        None,
        NSRect::new(NSPoint::new(172.0, r4 - 1.0), NSSize::new(56.0, 22.0)),
        target,
        sel!(warningThresholdChanged:),
    );
    detail_card.addSubview(&warn_field);

    let crit_lbl = make_label(
        mtm,
        "Crit",
        system_font(11.5, unsafe { NSFontWeightRegular }),
        &NSColor::secondaryLabelColor(),
        NSTextAlignment::Left,
    );
    crit_lbl.setFrame(NSRect::new(
        NSPoint::new(244.0, r4 + 2.0),
        NSSize::new(28.0, 16.0),
    ));
    detail_card.addSubview(&crit_lbl);

    let crit_field = make_numeric_field(
        mtm,
        "90",
        None,
        NSRect::new(NSPoint::new(274.0, r4 - 1.0), NSSize::new(56.0, 22.0)),
        target,
        sel!(criticalThresholdChanged:),
    );
    detail_card.addSubview(&crit_field);

    // Row 5: popover extras (temp & power NSSwitches).
    let r5 = 147.0;
    add_compact_label(mtm, &detail_card, "Popover Extras", r5);
    let temp_lbl = make_label(
        mtm,
        "Temp",
        system_font(11.5, unsafe { NSFontWeightRegular }),
        &NSColor::secondaryLabelColor(),
        NSTextAlignment::Left,
    );
    temp_lbl.setFrame(NSRect::new(
        NSPoint::new(136.0, r5 + 2.0),
        NSSize::new(38.0, 16.0),
    ));
    detail_card.addSubview(&temp_lbl);

    let show_temp_switch = make_switch(mtm, NSControlSize::Small, target, sel!(showTempChanged:));
    show_temp_switch.setFrame(NSRect::new(
        NSPoint::new(176.0, r5 + 1.0),
        NSSize::new(34.0, 18.0),
    ));
    detail_card.addSubview(&show_temp_switch);

    let power_lbl = make_label(
        mtm,
        "Power",
        system_font(11.5, unsafe { NSFontWeightRegular }),
        &NSColor::secondaryLabelColor(),
        NSTextAlignment::Left,
    );
    power_lbl.setFrame(NSRect::new(
        NSPoint::new(236.0, r5 + 2.0),
        NSSize::new(42.0, 16.0),
    ));
    detail_card.addSubview(&power_lbl);

    let show_power_switch = make_switch(mtm, NSControlSize::Small, target, sel!(showPowerChanged:));
    show_power_switch.setFrame(NSRect::new(
        NSPoint::new(280.0, r5 + 1.0),
        NSSize::new(34.0, 18.0),
    ));
    detail_card.addSubview(&show_power_switch);

    // Row 6: show_extra_in_menu_bar.
    let r6 = 175.0;
    add_compact_label(mtm, &detail_card, "Extra in Menu Bar", r6);
    let show_extra_switch = make_switch(mtm, NSControlSize::Small, target, sel!(showExtraChanged:));
    show_extra_switch.setFrame(NSRect::new(
        NSPoint::new(INNER_W - CARD_PAD_X - 34.0, r6 + 1.0),
        NSSize::new(34.0, 18.0),
    ));
    detail_card.addSubview(&show_extra_switch);

    container.addSubview(&detail_card);

    (
        module_rows,
        detail_title,
        detail_hint,
        style_popup,
        format_label,
        format_popup,
        format_empty_label,
        ram_pressure_label,
        ram_pressure_switch,
        module_refresh_field,
        warn_field,
        crit_field,
        show_temp_switch,
        show_power_switch,
        show_extra_switch,
    )
}

fn sync_ui_from_state(state: &SettingsState) {
    let Some(bundle) = state.window_slot.as_ref() else {
        return;
    };
    let c = &bundle.controls;
    let tab_idx = state.active_tab.min(1);
    c.tab_segment.setSelectedSegment(tab_idx as isize);
    c.tab_view.selectTabViewItemAtIndex(tab_idx as isize);

    // Banner: validation errors take priority (red), else config_error (amber).
    let (top_y, target_h) = if let Some(err) = state.validation_error.as_deref() {
        let collapsed = collapse_single_line(err);
        c.banner_err_label
            .setStringValue(&NSString::from_str(&format!("Invalid value: {collapsed}")));
        c.banner_err_label.setToolTip(Some(&NSString::from_str(err)));
        c.banner_warn.setHidden(true);
        c.banner_err.setHidden(false);
        (HEADER_H + 8.0 + BANNER_H + 10.0, WIN_HEIGHT + BANNER_EXTRA_H)
    } else if let Some(err) = state.config_error.as_deref() {
        let collapsed = collapse_single_line(err);
        c.banner_warn_label
            .setStringValue(&NSString::from_str(&format!("Config: {collapsed}")));
        c.banner_warn_label.setToolTip(Some(&NSString::from_str(err)));
        c.banner_err.setHidden(true);
        c.banner_warn.setHidden(false);
        (HEADER_H + 8.0 + BANNER_H + 10.0, WIN_HEIGHT + BANNER_EXTRA_H)
    } else {
        c.banner_warn.setHidden(true);
        c.banner_err.setHidden(true);
        (HEADER_H + 12.0, WIN_HEIGHT)
    };

    let tab_h = WIN_HEIGHT - HEADER_H - 26.0;
    let cur_frame = bundle.window.frame();
    if (cur_frame.size.height - target_h).abs() > 0.5 {
        let delta = target_h - cur_frame.size.height;
        let next_frame = NSRect::new(
            NSPoint::new(cur_frame.origin.x, cur_frame.origin.y - delta),
            NSSize::new(WIN_WIDTH, target_h),
        );
        bundle.window.setFrame_display_animate(next_frame, true, false);
        c.root_view
            .setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(WIN_WIDTH, target_h)));
    }
    c.tab_view.setFrame(NSRect::new(
        NSPoint::new(OUTER_PAD, top_y),
        NSSize::new(INNER_W, tab_h),
    ));

    // General tab.
    let g = &state.config.general;
    c.refresh_field
        .setStringValue(&NSString::from_str(&g.refresh_interval_secs.to_string()));
    c.refresh_stepper
        .setIntegerValue(g.refresh_interval_secs as isize);
    c.popover_refresh_field
        .setStringValue(&NSString::from_str(&g.popover_refresh_secs.to_string()));
    c.popover_refresh_stepper
        .setIntegerValue(g.popover_refresh_secs as isize);
    c.color_mode_segment.setSelectedSegment(match g.color_mode {
        ColorMode::Monochrome => 0,
        ColorMode::Threshold => 1,
    });
    set_switch(&c.launch_at_login_switch, g.launch_at_login);

    // Modules list.
    for (idx, row) in c.module_rows.iter().enumerate() {
        let Some(&id) = state.config.module_order.get(idx) else {
            continue;
        };
        let default_cfg = ModuleConfig::default_for(id);
        let mcfg = state.config.modules.get(&id).unwrap_or(&default_cfg);
        let selected = id == state.selected_module;
        row.highlight.setHidden(!selected);
        row.select_btn
            .setTitle(&NSString::from_str(id.display_name()));
        let weight = if selected {
            unsafe { NSFontWeightSemibold }
        } else {
            unsafe { NSFontWeightRegular }
        };
        row.select_btn.setFont(Some(&system_font(12.5, weight)));
        row.up_btn.setEnabled(idx > 0);
        row.down_btn
            .setEnabled(idx + 1 < state.config.module_order.len());
        set_switch(&row.toggle, mcfg.enabled);
    }

    // Selected module detail card.
    let sel_id = state.selected_module;
    let default_cfg = ModuleConfig::default_for(sel_id);
    let mcfg = state.config.modules.get(&sel_id).unwrap_or(&default_cfg);
    c.detail_title
        .setStringValue(&NSString::from_str(&format!("{} Settings", sel_id.display_name())));
    let hint = if sel_id == ModuleId::Battery {
        "Battery: warn ≥ critical (low charge)"
    } else {
        "Threshold: warn ≤ critical"
    };
    c.detail_hint.setStringValue(&NSString::from_str(hint));

    let style_idx = WIDGET_STYLES
        .iter()
        .position(|(s, _)| *s == mcfg.widget_style)
        .unwrap_or(0);
    c.style_popup.selectItemAtIndex(style_idx as isize);

    c.format_popup.removeAllItems();
    match sel_id {
        ModuleId::Ram => {
            c.format_label
                .setStringValue(&NSString::from_str("RAM Format"));
            for (_, title) in RAM_FORMATS {
                c.format_popup.addItemWithTitle(&NSString::from_str(title));
            }
            let fmt_idx = RAM_FORMATS
                .iter()
                .position(|(f, _)| *f == mcfg.ram_format)
                .unwrap_or(0);
            c.format_popup.selectItemAtIndex(fmt_idx as isize);
            c.format_popup.setHidden(false);
            c.format_empty_label.setHidden(true);
            c.ram_pressure_label.setHidden(false);
            c.ram_pressure_switch.setHidden(false);
            set_switch(&c.ram_pressure_switch, mcfg.ram_use_memory_pressure);
        }
        ModuleId::Disk => {
            c.format_label
                .setStringValue(&NSString::from_str("Disk Format"));
            for (_, title) in DISK_FORMATS {
                c.format_popup.addItemWithTitle(&NSString::from_str(title));
            }
            let fmt_idx = DISK_FORMATS
                .iter()
                .position(|(f, _)| *f == mcfg.disk_format)
                .unwrap_or(0);
            c.format_popup.selectItemAtIndex(fmt_idx as isize);
            c.format_popup.setHidden(false);
            c.format_empty_label.setHidden(true);
            c.ram_pressure_label.setHidden(true);
            c.ram_pressure_switch.setHidden(true);
        }
        ModuleId::Cpu | ModuleId::Gpu | ModuleId::Battery => {
            c.format_label.setStringValue(&NSString::from_str("Format"));
            c.format_popup.setHidden(true);
            c.format_empty_label.setHidden(false);
            c.ram_pressure_label.setHidden(true);
            c.ram_pressure_switch.setHidden(true);
        }
    }

    let override_str = mcfg
        .refresh_interval_secs
        .map_or_else(String::new, |v| v.to_string());
    c.module_refresh_field
        .setStringValue(&NSString::from_str(&override_str));
    c.warn_field
        .setStringValue(&NSString::from_str(&format_threshold(mcfg.warning_threshold)));
    c.crit_field
        .setStringValue(&NSString::from_str(&format_threshold(mcfg.critical_threshold)));
    set_switch(&c.show_temp_switch, mcfg.show_temp_in_popover);
    set_switch(&c.show_power_switch, mcfg.show_power_in_popover);
    set_switch(&c.show_extra_switch, mcfg.show_extra_in_menu_bar);
}

fn add_interval_control(
    mtm: MainThreadMarker,
    card: &SettingsCardView,
    row_y: f64,
    row_h: f64,
    target: &SettingsActionTarget,
    field_action: objc2::runtime::Sel,
    stepper_action: objc2::runtime::Sel,
) -> (Retained<NSTextField>, Retained<NSStepper>) {
    let sec_lbl = make_label(
        mtm,
        "sec",
        system_font(11.5, unsafe { NSFontWeightRegular }),
        &NSColor::secondaryLabelColor(),
        NSTextAlignment::Left,
    );
    sec_lbl.setFrame(NSRect::new(
        NSPoint::new(INNER_W - CARD_PAD_X - 24.0, row_y + (row_h - 16.0) * 0.5),
        NSSize::new(24.0, 16.0),
    ));
    card.addSubview(&sec_lbl);

    let stepper = NSStepper::initWithFrame(
        mtm.alloc(),
        NSRect::new(
            NSPoint::new(INNER_W - CARD_PAD_X - 24.0 - 4.0 - 18.0, row_y + (row_h - 22.0) * 0.5),
            NSSize::new(18.0, 22.0),
        ),
    );
    stepper.setControlSize(NSControlSize::Small);
    stepper.setMinValue(1.0);
    stepper.setMaxValue(3600.0);
    stepper.setIncrement(1.0);
    stepper.setValueWraps(false);
    unsafe {
        stepper.setTarget(Some(target));
        stepper.setAction(Some(stepper_action));
    }
    card.addSubview(&stepper);

    let field = make_numeric_field(
        mtm,
        "2",
        None,
        NSRect::new(
            NSPoint::new(
                INNER_W - CARD_PAD_X - 24.0 - 4.0 - 18.0 - 4.0 - 52.0,
                row_y + (row_h - 22.0) * 0.5,
            ),
            NSSize::new(52.0, 22.0),
        ),
        target,
        field_action,
    );
    card.addSubview(&field);

    (field, stepper)
}

fn add_row_label(mtm: MainThreadMarker, card: &SettingsCardView, text: &str, row_y: f64, row_h: f64) {
    let lbl = make_label(
        mtm,
        text,
        system_font(12.5, unsafe { NSFontWeightRegular }),
        &NSColor::labelColor(),
        NSTextAlignment::Left,
    );
    lbl.setFrame(NSRect::new(
        NSPoint::new(CARD_PAD_X, row_y + (row_h - 17.0) * 0.5),
        NSSize::new(200.0, 17.0),
    ));
    card.addSubview(&lbl);
}

fn add_compact_label(mtm: MainThreadMarker, card: &SettingsCardView, text: &str, y: f64) {
    let lbl = make_label(
        mtm,
        text,
        system_font(12.0, unsafe { NSFontWeightRegular }),
        &NSColor::labelColor(),
        NSTextAlignment::Left,
    );
    lbl.setFrame(NSRect::new(
        NSPoint::new(CARD_PAD_X, y + 2.0),
        NSSize::new(116.0, 17.0),
    ));
    card.addSubview(&lbl);
}

fn add_divider(mtm: MainThreadMarker, card: &SettingsCardView, y: f64) {
    let line = SettingsCardView::new(
        mtm,
        NSRect::new(
            NSPoint::new(CARD_PAD_X, y),
            NSSize::new(INNER_W - CARD_PAD_X * 2.0, 1.0),
        ),
        BannerKind::Hairline,
        0.0,
    );
    card.addSubview(&line);
}

fn make_banner_label(mtm: MainThreadMarker, is_warning: bool) -> Retained<NSTextField> {
    let color = if is_warning {
        NSColor::systemOrangeColor()
    } else {
        NSColor::systemRedColor()
    };
    let lbl = make_label(
        mtm,
        "",
        system_font(11.0, unsafe { NSFontWeightMedium }),
        &color,
        NSTextAlignment::Left,
    );
    lbl.setUsesSingleLineMode(true);
    lbl.setMaximumNumberOfLines(1);
    lbl.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    lbl.setFrame(NSRect::new(
        NSPoint::new(10.0, 6.0),
        NSSize::new(INNER_W - 20.0, 16.0),
    ));
    lbl
}

fn make_switch(
    mtm: MainThreadMarker,
    size: NSControlSize,
    target: &SettingsActionTarget,
    action: objc2::runtime::Sel,
) -> Retained<NSSwitch> {
    let sw = NSSwitch::initWithFrame(
        mtm.alloc(),
        NSRect::new(NSPoint::ZERO, NSSize::new(34.0, 18.0)),
    );
    sw.setControlSize(size);
    unsafe {
        sw.setTarget(Some(target));
        sw.setAction(Some(action));
    }
    sw
}

fn set_switch(sw: &NSSwitch, on: bool) {
    sw.setState(if on {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });
}

fn make_push_button(
    mtm: MainThreadMarker,
    title: &str,
    target: &SettingsActionTarget,
    action: objc2::runtime::Sel,
) -> Retained<NSButton> {
    let btn = unsafe {
        NSButton::buttonWithTitle_target_action(
            &NSString::from_str(title),
            Some(target),
            Some(action),
            mtm,
        )
    };
    btn.setBezelStyle(NSBezelStyle::Push);
    btn.setControlSize(NSControlSize::Regular);
    btn
}

fn make_order_button(
    mtm: MainThreadMarker,
    symbol: &str,
    fallback: &str,
    tooltip: &str,
    tag: isize,
    target: &SettingsActionTarget,
    action: objc2::runtime::Sel,
) -> Retained<NSButton> {
    let desc = NSString::from_str(tooltip);
    let btn = if let Some(img) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(symbol),
        Some(&desc),
    ) {
        let b = unsafe {
            NSButton::buttonWithImage_target_action(&img, Some(target), Some(action), mtm)
        };
        b.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        b
    } else {
        unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::from_str(fallback),
                Some(target),
                Some(action),
                mtm,
            )
        }
    };
    btn.setBordered(false);
    btn.setButtonType(NSButtonType::MomentaryChange);
    btn.setToolTip(Some(&desc));
    btn.setTag(tag);
    btn
}

fn make_numeric_field(
    mtm: MainThreadMarker,
    value: &str,
    placeholder: Option<&str>,
    frame: NSRect,
    target: &SettingsActionTarget,
    action: objc2::runtime::Sel,
) -> Retained<NSTextField> {
    let field = NSTextField::textFieldWithString(&NSString::from_str(value), mtm);
    field.setFrame(frame);
    field.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(
        11.5,
        unsafe { NSFontWeightRegular },
    )));
    field.setAlignment(NSTextAlignment::Right);
    field.setControlSize(NSControlSize::Small);
    field.setBezeled(true);
    field.setEditable(true);
    field.setDrawsBackground(true);
    if let Some(cell) = field.cell() {
        cell.setSendsActionOnEndEditing(true);
    }
    if let Some(ph) = placeholder {
        field.setPlaceholderString(Some(&NSString::from_str(ph)));
    }
    unsafe {
        field.setTarget(Some(target));
        field.setAction(Some(action));
    }
    field
}

fn make_label(
    mtm: MainThreadMarker,
    text: &str,
    font: Retained<NSFont>,
    color: &NSColor,
    alignment: NSTextAlignment,
) -> Retained<NSTextField> {
    let lbl = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    lbl.setFont(Some(&font));
    lbl.setTextColor(Some(color));
    lbl.setAlignment(alignment);
    lbl
}

fn module_mut(config: &mut Config, id: ModuleId) -> &mut ModuleConfig {
    config
        .modules
        .entry(id)
        .or_insert_with(|| ModuleConfig::default_for(id))
}

fn parse_positive_u64(raw: &str, label: &str) -> Result<u64, String> {
    let value = raw
        .trim()
        .parse::<u64>()
        .map_err(|_| format!("{label} must be a whole number >= 1"))?;
    if value < 1 {
        return Err(format!("{label} must be >= 1"));
    }
    Ok(value)
}

fn parse_percent(raw: &str, label: &str) -> Result<f32, String> {
    let value = raw
        .trim()
        .parse::<f32>()
        .map_err(|_| format!("{label} must be a number between 0 and 100"))?;
    if !value.is_finite() || !(0.0..=100.0).contains(&value) {
        return Err(format!("{label} must be between 0 and 100"));
    }
    Ok(value)
}

fn format_threshold(value: f32) -> String {
    if (value - value.round()).abs() < 0.05 {
        format!("{:.0}", value.round())
    } else {
        format!("{value:.1}")
    }
}

fn collapse_single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn system_font(size: f64, weight: f64) -> Retained<NSFont> {
    NSFont::systemFontOfSize_weight(size, weight)
}

fn inset_rect(rect: NSRect, inset: f64) -> NSRect {
    NSRect::new(
        NSPoint::new(rect.origin.x + inset, rect.origin.y + inset),
        NSSize::new(
            (rect.size.width - inset * 2.0).max(0.0),
            (rect.size.height - inset * 2.0).max(0.0),
        ),
    )
}

fn srgb(r: f64, g: f64, b: f64, a: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(
        r.clamp(0.0, 1.0),
        g.clamp(0.0, 1.0),
        b.clamp(0.0, 1.0),
        a.clamp(0.0, 1.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_controller_drops_window_reference_on_close_state() {
        let mut slot: WindowSlot<String> = WindowSlot::default();
        assert!(!slot.is_open());

        slot.set("settings-window".to_string());
        assert!(slot.is_open());

        let dropped = slot.clear();
        assert_eq!(dropped.as_deref(), Some("settings-window"));
        assert!(!slot.is_open());

        // Closing again when already empty must be a harmless no-op.
        assert_eq!(slot.clear(), None);
        assert!(!slot.is_open());
    }
}
