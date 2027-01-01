use crate::config::{Config, ModuleConfig};
use crate::model::{
    evaluate_ram_threshold, AlertLevel, BatteryState, MemoryPressure, ModuleId, ProcessEntry,
    SystemSnapshot,
};
use crate::ui::render::{format_time_span_label, render_chart_image, ChartColor};
use crate::ui::status_bar::{backing_scale_factor, is_dark_appearance};
use objc2::rc::{Retained, Weak};
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBezierPath, NSButton, NSButtonType, NSCellImagePosition, NSColor,
    NSControlSize, NSFont, NSFontWeightBold, NSFontWeightMedium, NSFontWeightRegular,
    NSFontWeightSemibold, NSImage, NSImageScaling, NSImageView, NSLineBreakMode, NSPopover,
    NSPopoverBehavior, NSPopoverDelegate, NSSegmentDistribution, NSSegmentStyle,
    NSSegmentSwitchTracking, NSSegmentedControl, NSTextAlignment, NSTextField, NSView,
    NSViewController, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
    NSVisualEffectView,
};
use objc2_foundation::{
    NSArray, NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSRectEdge, NSSize,
    NSString,
};
use std::cell::{Cell, RefCell};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::time::Duration;

const POPOVER_WIDTH: f64 = 368.0;
const OUTER_PAD: f64 = 15.0;
const INNER_WIDTH: f64 = POPOVER_WIDTH - OUTER_PAD * 2.0;
const SECTION_GAP: f64 = 10.0;
const CARD_PAD_X: f64 = 12.0;
const CARD_PAD_Y: f64 = 10.0;
const CARD_INNER_WIDTH: f64 = INNER_WIDTH - CARD_PAD_X * 2.0;
const CARD_RADIUS: f64 = 10.0;
const HEADER_HEIGHT: f64 = 26.0;
const ICON_BTN_SIZE: f64 = 24.0;
const ICON_BTN_GAP: f64 = 4.0;
const CHART_HEIGHT: f64 = 80.0;
const DETAIL_ROW_HEIGHT: f64 = 19.0;
const DETAIL_COL_GAP: f64 = 14.0;
const PROC_ROW_HEIGHT: f64 = 20.0;
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
const MIB: f64 = 1024.0 * 1024.0;

/// Callbacks invoked by `PopoverController` for lifecycle and button events.
#[derive(Clone)]
pub struct PopoverCallbacks {
    pub on_tab_change: Rc<dyn Fn(Option<ModuleId>)>,
    pub on_open_settings: Rc<dyn Fn()>,
    pub on_quit: Rc<dyn Fn()>,
    pub on_kill_process: Rc<dyn Fn(ProcessEntry)>,
}

/// Resolves the popover tab to display, falling back to the first enabled module in `module_order`.
pub fn resolve_popover_tab(requested: Option<ModuleId>, config: &Config) -> Option<ModuleId> {
    let enabled = enabled_modules(config);
    if let Some(req) = requested {
        if enabled.contains(&req) {
            return Some(req);
        }
    }
    enabled.first().copied()
}

fn enabled_modules(config: &Config) -> Vec<ModuleId> {
    let mut out = Vec::with_capacity(ModuleId::ALL.len());
    for &id in &config.module_order {
        if out.contains(&id) {
            continue;
        }
        let is_enabled = config
            .modules
            .get(&id)
            .map_or_else(|| ModuleConfig::default_for(id).enabled, |cfg| cfg.enabled);
        if is_enabled {
            out.push(id);
        }
    }
    out
}

struct PopoverState {
    active_tab: Cell<Option<ModuleId>>,
    tab_modules: RefCell<Vec<ModuleId>>,
    ram_procs: RefCell<Vec<ProcessEntry>>,
    header_built: Cell<bool>,
    segmented: RefCell<Option<Retained<NSSegmentedControl>>>,
    last_render_key: Cell<Option<u64>>,
    last_snapshot: RefCell<Option<SystemSnapshot>>,
    last_config: RefCell<Option<Config>>,
    callbacks: PopoverCallbacks,
}

#[derive(Clone, Copy)]
enum CardKind {
    Surface,
    WarningBanner,
}

struct CardViewIvars {
    kind: CardKind,
    radius: f64,
}

define_class!(
    // SAFETY: NSView subclass is main-thread only and does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = CardViewIvars]
    struct CardView;

    impl CardView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty_rect: NSRect) {
            let dark = is_dark_appearance(self);
            let rect = inset_rect(self.bounds(), 0.5);
            let path =
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, self.ivars().radius, self.ivars().radius);
            let (fill, border) = match (self.ivars().kind, dark) {
                (CardKind::Surface, true) => (srgb(1.0, 1.0, 1.0, 0.06), srgb(1.0, 1.0, 1.0, 0.11)),
                (CardKind::Surface, false) => (srgb(0.0, 0.0, 0.0, 0.035), srgb(0.0, 0.0, 0.0, 0.09)),
                (CardKind::WarningBanner, true) => (srgb(1.0, 0.70, 0.25, 0.14), srgb(1.0, 0.70, 0.25, 0.36)),
                (CardKind::WarningBanner, false) => (srgb(0.86, 0.48, 0.04, 0.12), srgb(0.86, 0.48, 0.04, 0.32)),
            };
            fill.setFill();
            path.fill();
            border.setStroke();
            path.setLineWidth(0.75);
            path.stroke();
        }
    }
);

impl CardView {
    fn new(mtm: MainThreadMarker, frame: NSRect, kind: CardKind, radius: f64) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(CardViewIvars { kind, radius });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

struct BarViewIvars {
    ratio: f64,
    accent: ChartColor,
}

define_class!(
    // SAFETY: NSView subclass is main-thread only and does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = BarViewIvars]
    struct BarView;

    impl BarView {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty_rect: NSRect) {
            let dark = is_dark_appearance(self);
            let bounds = self.bounds();
            let radius = bounds.size.height * 0.5;
            let track = if dark {
                srgb(1.0, 1.0, 1.0, 0.12)
            } else {
                srgb(0.0, 0.0, 0.0, 0.09)
            };
            track.setFill();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, radius, radius).fill();

            let ratio = self.ivars().ratio.clamp(0.0, 1.0);
            if ratio > 0.0 {
                let fill_w = (bounds.size.width * ratio).max(3.0).min(bounds.size.width);
                let fill_r = (fill_w * 0.5).min(radius);
                let fill_rect = NSRect::new(NSPoint::ZERO, NSSize::new(fill_w, bounds.size.height));
                let c = self.ivars().accent;
                srgb(c.r, c.g, c.b, 0.85).setFill();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(fill_rect, fill_r, fill_r)
                    .fill();
            }
        }
    }
);

impl BarView {
    fn new(mtm: MainThreadMarker, frame: NSRect, ratio: f64, accent: ChartColor) -> Retained<Self> {
        let this = mtm
            .alloc::<Self>()
            .set_ivars(BarViewIvars { ratio, accent });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

define_class!(
    // SAFETY: NSView subclass is main-thread only and does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    struct FlippedView;

    impl FlippedView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

impl FlippedView {
    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        unsafe { msg_send![mtm.alloc::<Self>(), initWithFrame: frame] }
    }
}

struct PopoverDelegateIvars {
    state: Rc<PopoverState>,
}

define_class!(
    // SAFETY: NSObject subclass is main-thread only and does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = PopoverDelegateIvars]
    struct PopoverDelegate;

    unsafe impl NSObjectProtocol for PopoverDelegate {}

    unsafe impl NSPopoverDelegate for PopoverDelegate {
        #[unsafe(method(popoverDidClose:))]
        fn popover_did_close(&self, _notification: &NSNotification) {
            self.ivars().state.last_render_key.set(None);
            if self.ivars().state.active_tab.take().is_some() {
                (self.ivars().state.callbacks.on_tab_change)(None);
            }
        }
    }
);

impl PopoverDelegate {
    fn new(mtm: MainThreadMarker, state: Rc<PopoverState>) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(PopoverDelegateIvars { state });
        unsafe { msg_send![super(this), init] }
    }
}

struct PopoverActionTargetIvars {
    mtm: MainThreadMarker,
    state: Rc<PopoverState>,
    popover: Weak<NSPopover>,
    effect_view: Retained<NSVisualEffectView>,
    content_view: Retained<FlippedView>,
    header_view: Retained<FlippedView>,
    body_view: Retained<FlippedView>,
}

define_class!(
    // SAFETY: NSObject subclass is main-thread only and does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = PopoverActionTargetIvars]
    struct PopoverActionTarget;

    impl PopoverActionTarget {
        #[unsafe(method(selectTab:))]
        fn select_tab(&self, sender: Option<&AnyObject>) {
            let Some(sender) = sender else { return };
            let Some(control) = sender.downcast_ref::<NSSegmentedControl>() else {
                return;
            };
            let idx = control.selectedSegment();
            if idx < 0 {
                return;
            }
            let next_tab = self
                .ivars()
                .state
                .tab_modules
                .borrow()
                .get(idx as usize)
                .copied();
            if let Some(tab) = next_tab {
                if self.ivars().state.active_tab.get() == Some(tab) {
                    return;
                }
                self.ivars().state.active_tab.set(Some(tab));
                (self.ivars().state.callbacks.on_tab_change)(Some(tab));
                if let (Some(snapshot), Some(config)) = (
                    self.ivars().state.last_snapshot.borrow().clone(),
                    self.ivars().state.last_config.borrow().clone(),
                ) {
                    if let Some(popover) = self.ivars().popover.load() {
                        let tabs = enabled_modules(&config);
                        let dark_mode = is_dark_appearance(&self.ivars().effect_view);
                        let scale = backing_scale_factor(&self.ivars().effect_view);
                        let key = compute_popover_render_key(
                            Some(tab),
                            &tabs,
                            &snapshot,
                            &config,
                            dark_mode,
                            scale,
                        );
                        self.ivars().state.last_render_key.set(Some(key));
                        rebuild_popover_ui(
                            self.ivars().mtm,
                            &popover,
                            &self.ivars().effect_view,
                            &self.ivars().content_view,
                            &self.ivars().header_view,
                            &self.ivars().body_view,
                            self,
                            &self.ivars().state,
                            &snapshot,
                            &config,
                            &tabs,
                            dark_mode,
                            scale,
                        );
                    }
                }
            }
        }

        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _sender: Option<&AnyObject>) {
            if let Some(popover) = self.ivars().popover.load() {
                self.ivars().state.last_render_key.set(None);
                if self.ivars().state.active_tab.take().is_some() {
                    (self.ivars().state.callbacks.on_tab_change)(None);
                }
                popover.close();
            }
            (self.ivars().state.callbacks.on_open_settings)();
        }

        #[unsafe(method(quitApp:))]
        fn quit_app(&self, _sender: Option<&AnyObject>) {
            (self.ivars().state.callbacks.on_quit)();
        }

        #[unsafe(method(killRamProcess:))]
        fn kill_ram_process(&self, sender: Option<&AnyObject>) {
            let Some(sender) = sender else { return };
            let Some(btn) = sender.downcast_ref::<NSButton>() else {
                return;
            };
            let tag = btn.tag();
            if tag < 0 {
                return;
            }
            let entry = self
                .ivars()
                .state
                .ram_procs
                .borrow()
                .get(tag as usize)
                .cloned();
            if let Some(entry) = entry {
                (self.ivars().state.callbacks.on_kill_process)(entry);
            }
        }
    }
);

impl PopoverActionTarget {
    fn new(
        mtm: MainThreadMarker,
        state: Rc<PopoverState>,
        popover: Weak<NSPopover>,
        effect_view: Retained<NSVisualEffectView>,
        content_view: Retained<FlippedView>,
        header_view: Retained<FlippedView>,
        body_view: Retained<FlippedView>,
    ) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(PopoverActionTargetIvars {
            mtm,
            state,
            popover,
            effect_view,
            content_view,
            header_view,
            body_view,
        });
        unsafe { msg_send![super(this), init] }
    }
}

/// Manages the single transient `NSPopover` shared by all menu bar modules.
pub struct PopoverController {
    mtm: MainThreadMarker,
    popover: Retained<NSPopover>,
    _delegate: Retained<PopoverDelegate>,
    _view_controller: Retained<NSViewController>,
    effect_view: Retained<NSVisualEffectView>,
    content_view: Retained<FlippedView>,
    header_view: Retained<FlippedView>,
    body_view: Retained<FlippedView>,
    action_target: Retained<PopoverActionTarget>,
    state: Rc<PopoverState>,
}

impl PopoverController {
    /// Creates a transient macOS popover with `NSVisualEffectMaterial::Popover` vibrancy.
    pub fn new(mtm: MainThreadMarker, callbacks: PopoverCallbacks) -> Self {
        let popover = NSPopover::new(mtm);
        popover.setBehavior(NSPopoverBehavior::Transient);
        popover.setAnimates(true);
        popover.setContentSize(NSSize::new(POPOVER_WIDTH, 260.0));

        let initial_frame = NSRect::new(NSPoint::ZERO, NSSize::new(POPOVER_WIDTH, 260.0));
        let effect_view = NSVisualEffectView::initWithFrame(mtm.alloc(), initial_frame);
        effect_view.setMaterial(NSVisualEffectMaterial::Popover);
        effect_view.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        effect_view.setState(NSVisualEffectState::Active);

        let content_view = FlippedView::new(mtm, initial_frame);
        content_view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewMinXMargin
                | NSAutoresizingMaskOptions::ViewMaxXMargin
                | NSAutoresizingMaskOptions::ViewMinYMargin
                | NSAutoresizingMaskOptions::ViewMaxYMargin,
        );
        let header_view = FlippedView::new(
            mtm,
            NSRect::new(NSPoint::new(0.0, OUTER_PAD), NSSize::new(POPOVER_WIDTH, HEADER_HEIGHT)),
        );
        let body_y = OUTER_PAD + HEADER_HEIGHT + SECTION_GAP;
        let body_view = FlippedView::new(
            mtm,
            NSRect::new(NSPoint::new(0.0, body_y), NSSize::new(POPOVER_WIDTH, 180.0)),
        );
        content_view.addSubview(&header_view);
        content_view.addSubview(&body_view);
        effect_view.addSubview(&content_view);

        let view_controller = NSViewController::new(mtm);
        view_controller.setView(&effect_view);
        popover.setContentViewController(Some(&view_controller));

        let state = Rc::new(PopoverState {
            active_tab: Cell::new(None),
            tab_modules: RefCell::new(Vec::new()),
            ram_procs: RefCell::new(Vec::new()),
            header_built: Cell::new(false),
            segmented: RefCell::new(None),
            last_render_key: Cell::new(None),
            last_snapshot: RefCell::new(None),
            last_config: RefCell::new(None),
            callbacks,
        });

        let delegate = PopoverDelegate::new(mtm, Rc::clone(&state));
        let delegate_proto = objc2::runtime::ProtocolObject::from_ref(&*delegate);
        popover.setDelegate(Some(delegate_proto));

        let action_target = PopoverActionTarget::new(
            mtm,
            Rc::clone(&state),
            Weak::from_retained(&popover),
            effect_view.clone(),
            content_view.clone(),
            header_view.clone(),
            body_view.clone(),
        );

        Self {
            mtm,
            popover,
            _delegate: delegate,
            _view_controller: view_controller,
            effect_view,
            content_view,
            header_view,
            body_view,
            action_target,
            state,
        }
    }

    /// Toggles the popover for `requested`, switching tabs or closing if already on that tab.
    pub fn toggle(
        &mut self,
        requested: Option<ModuleId>,
        view: &NSView,
        rect: NSRect,
        snapshot: &SystemSnapshot,
        config: &Config,
    ) {
        let resolved = resolve_popover_tab(requested, config);
        if self.is_shown() && resolved == self.state.active_tab.get() {
            self.state.last_render_key.set(None);
            if self.state.active_tab.take().is_some() {
                (self.state.callbacks.on_tab_change)(None);
            }
            self.popover.close();
            return;
        }

        let prev_tab = self.state.active_tab.get();
        let tabs = enabled_modules(config);
        self.state.active_tab.set(resolved);
        *self.state.last_snapshot.borrow_mut() = Some(snapshot.clone());
        *self.state.last_config.borrow_mut() = Some(config.clone());

        if prev_tab != resolved {
            (self.state.callbacks.on_tab_change)(resolved);
        }

        let dark_mode = is_dark_appearance(&self.effect_view);
        let scale = backing_scale_factor(&self.effect_view);
        let render_key =
            compute_popover_render_key(resolved, &tabs, snapshot, config, dark_mode, scale);
        self.state.last_render_key.set(Some(render_key));

        rebuild_popover_ui(
            self.mtm,
            &self.popover,
            &self.effect_view,
            &self.content_view,
            &self.header_view,
            &self.body_view,
            &self.action_target,
            &self.state,
            snapshot,
            config,
            &tabs,
            dark_mode,
            scale,
        );
        self.popover
            .showRelativeToRect_ofView_preferredEdge(rect, view, NSRectEdge::MinY);
    }

    /// Refreshes the visible popover contents only when the active tab's render key changes.
    pub fn update(&mut self, snapshot: &SystemSnapshot, config: &Config) {
        if !self.is_shown() {
            return;
        }

        let tabs = enabled_modules(config);
        let prev_tab = self.state.active_tab.get();
        let next_tab = resolve_popover_tab(prev_tab, config);
        self.state.active_tab.set(next_tab);

        if prev_tab != next_tab {
            (self.state.callbacks.on_tab_change)(next_tab);
        }

        let dark_mode = is_dark_appearance(&self.effect_view);
        let scale = backing_scale_factor(&self.effect_view);
        let render_key =
            compute_popover_render_key(next_tab, &tabs, snapshot, config, dark_mode, scale);
        if self.state.last_render_key.get() == Some(render_key) {
            return;
        }

        *self.state.last_snapshot.borrow_mut() = Some(snapshot.clone());
        *self.state.last_config.borrow_mut() = Some(config.clone());
        self.state.last_render_key.set(Some(render_key));

        rebuild_popover_ui(
            self.mtm,
            &self.popover,
            &self.effect_view,
            &self.content_view,
            &self.header_view,
            &self.body_view,
            &self.action_target,
            &self.state,
            snapshot,
            config,
            &tabs,
            dark_mode,
            scale,
        );
    }

    /// Returns `true` while the popover is currently visible.
    pub fn is_shown(&self) -> bool {
        self.popover.isShown()
    }

    /// Returns the currently active module tab, if any.
    pub fn active_tab(&self) -> Option<ModuleId> {
        self.state.active_tab.get()
    }
}

#[allow(clippy::too_many_arguments)]
fn rebuild_popover_ui(
    mtm: MainThreadMarker,
    popover: &NSPopover,
    effect_view: &NSVisualEffectView,
    content_view: &FlippedView,
    header_view: &FlippedView,
    body_view: &FlippedView,
    action_target: &PopoverActionTarget,
    state: &PopoverState,
    snapshot: &SystemSnapshot,
    config: &Config,
    tabs: &[ModuleId],
    dark_mode: bool,
    scale: f64,
) {
    let active_tab = resolve_popover_tab(state.active_tab.get(), config);
    state.active_tab.set(active_tab);

    let tabs_changed = !state.header_built.get() || state.tab_modules.borrow().as_slice() != tabs;
    if tabs_changed {
        clear_subviews(header_view);
        *state.tab_modules.borrow_mut() = tabs.to_vec();
        *state.segmented.borrow_mut() = None;
        state.header_built.set(true);

        // Header: segmented pill tab switcher + minimal Settings & Quit icons.
        let controls_right_w = ICON_BTN_SIZE * 2.0 + ICON_BTN_GAP;
        let max_tabs_w = INNER_WIDTH - controls_right_w - 8.0;
        if !tabs.is_empty() {
            let labels_owned: Vec<Retained<NSString>> = tabs
                .iter()
                .map(|id| NSString::from_str(id.short_label()))
                .collect();
            let label_refs: Vec<&NSString> = labels_owned.iter().map(|s| &**s).collect();
            let labels_array = NSArray::from_slice(&label_refs);
            let seg = unsafe {
                NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
                    &labels_array,
                    NSSegmentSwitchTracking::SelectOne,
                    Some(action_target),
                    Some(sel!(selectTab:)),
                    mtm,
                )
            };
            seg.setSegmentStyle(NSSegmentStyle::Rounded);
            seg.setSegmentDistribution(NSSegmentDistribution::FillEqually);
            seg.setControlSize(NSControlSize::Small);
            let seg_w = ((tabs.len() as f64) * 48.0).min(max_tabs_w);
            seg.setFrame(NSRect::new(
                NSPoint::new(OUTER_PAD, 2.0),
                NSSize::new(seg_w, HEADER_HEIGHT - 4.0),
            ));
            header_view.addSubview(&seg);
            *state.segmented.borrow_mut() = Some(seg);
        } else {
            let title = make_label(
                mtm,
                "Macstats",
                system_font(13.0, unsafe { NSFontWeightSemibold }),
                &NSColor::labelColor(),
                NSTextAlignment::Left,
            );
            title.setFrame(NSRect::new(
                NSPoint::new(OUTER_PAD, 4.0),
                NSSize::new(max_tabs_w, 18.0),
            ));
            header_view.addSubview(&title);
        }

        let quit_x = POPOVER_WIDTH - OUTER_PAD - ICON_BTN_SIZE;
        let settings_x = quit_x - ICON_BTN_GAP - ICON_BTN_SIZE;
        let settings_btn = make_icon_button(
            mtm,
            "gearshape",
            "⚙",
            "Settings",
            sel!(openSettings:),
            action_target,
        );
        settings_btn.setFrame(NSRect::new(
            NSPoint::new(settings_x, 1.0),
            NSSize::new(ICON_BTN_SIZE, ICON_BTN_SIZE),
        ));
        header_view.addSubview(&settings_btn);

        let quit_btn = make_icon_button(
            mtm,
            "power",
            "⏻",
            "Quit Macstats",
            sel!(quitApp:),
            action_target,
        );
        quit_btn.setFrame(NSRect::new(
            NSPoint::new(quit_x, 1.0),
            NSSize::new(ICON_BTN_SIZE, ICON_BTN_SIZE),
        ));
        header_view.addSubview(&quit_btn);
    }

    if let (Some(seg), Some(active)) = (state.segmented.borrow().as_ref(), active_tab) {
        if let Some(idx) = tabs.iter().position(|&id| id == active) {
            seg.setSelectedSegment(idx as isize);
        }
    }

    // Body: error banner + hero metric card + detail card + optional Top 5 processes card.
    clear_subviews(body_view);
    let mut y = 0.0;

    if let Some(err) = snapshot.config_error.as_deref() {
        let banner_h = 34.0;
        let banner = CardView::new(
            mtm,
            NSRect::new(NSPoint::new(OUTER_PAD, y), NSSize::new(INNER_WIDTH, banner_h)),
            CardKind::WarningBanner,
            8.0,
        );
        let msg_color = if dark_mode {
            srgb(1.0, 0.80, 0.45, 0.98)
        } else {
            srgb(0.65, 0.32, 0.02, 0.98)
        };
        let msg = make_label(
            mtm,
            &format_config_error_banner(err),
            system_font(11.0, unsafe { NSFontWeightMedium }),
            &msg_color,
            NSTextAlignment::Left,
        );
        msg.setUsesSingleLineMode(true);
        msg.setMaximumNumberOfLines(1);
        msg.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        msg.setToolTip(Some(&NSString::from_str(err)));
        msg.setFrame(NSRect::new(
            NSPoint::new(10.0, 9.0),
            NSSize::new(INNER_WIDTH - 20.0, 16.0),
        ));
        banner.addSubview(&msg);
        body_view.addSubview(&banner);
        y += banner_h + SECTION_GAP;
    }

    state.ram_procs.borrow_mut().clear();
    match active_tab {
        Some(module) => {
            let default_cfg = ModuleConfig::default_for(module);
            let module_cfg = config.modules.get(&module).unwrap_or(&default_cfg);
            y = add_module_cards(
                mtm,
                body_view,
                y,
                module,
                snapshot,
                module_cfg,
                action_target,
                state,
                dark_mode,
                scale,
            );
        }
        None => {
            let empty_h = 68.0;
            let card = CardView::new(
                mtm,
                NSRect::new(NSPoint::new(OUTER_PAD, y), NSSize::new(INNER_WIDTH, empty_h)),
                CardKind::Surface,
                CARD_RADIUS,
            );
            let msg = make_label(
                mtm,
                "No modules enabled.\nOpen Settings to enable hardware monitors.",
                system_font(12.0, unsafe { NSFontWeightRegular }),
                &NSColor::secondaryLabelColor(),
                NSTextAlignment::Center,
            );
            msg.setFrame(NSRect::new(
                NSPoint::new(CARD_PAD_X, 16.0),
                NSSize::new(CARD_INNER_WIDTH, 36.0),
            ));
            card.addSubview(&msg);
            body_view.addSubview(&card);
            y += empty_h;
        }
    }

    let body_y = OUTER_PAD + HEADER_HEIGHT + SECTION_GAP;
    body_view.setFrame(NSRect::new(
        NSPoint::new(0.0, body_y),
        NSSize::new(POPOVER_WIDTH, y),
    ));
    let total_height = body_y + y + OUTER_PAD;
    let content_size = NSSize::new(POPOVER_WIDTH, total_height);
    popover.setContentSize(content_size);
    // Center `content_view` inside `effect_view` so macOS Liquid Glass chrome stays symmetrical.
    let ev_bounds = effect_view.bounds();
    let ev_w = ev_bounds.size.width.max(POPOVER_WIDTH);
    let ev_h = ev_bounds.size.height.max(total_height);
    let cx = ((ev_w - POPOVER_WIDTH) * 0.5).max(0.0).floor();
    let cy = ((ev_h - total_height) * 0.5).max(0.0).floor();
    content_view.setFrame(NSRect::new(NSPoint::new(cx, cy), content_size));
}

#[allow(clippy::too_many_arguments)]
fn add_module_cards(
    mtm: MainThreadMarker,
    container: &FlippedView,
    mut y: f64,
    module: ModuleId,
    snapshot: &SystemSnapshot,
    cfg: &ModuleConfig,
    action_target: &PopoverActionTarget,
    state: &PopoverState,
    dark_mode: bool,
    scale: f64,
) -> f64 {
    let accent = module_accent(module, dark_mode);
    let hero = build_hero_data(module, snapshot, cfg);

    // Hero metric card.
    let hero_h = CARD_PAD_Y * 2.0 + 48.0 + 16.0 + CHART_HEIGHT;
    let hero_card = CardView::new(
        mtm,
        NSRect::new(NSPoint::new(OUTER_PAD, y), NSSize::new(INNER_WIDTH, hero_h)),
        CardKind::Surface,
        CARD_RADIUS,
    );

    let title_lbl = make_label(
        mtm,
        module.display_name(),
        system_font(11.5, unsafe { NSFontWeightSemibold }),
        &NSColor::secondaryLabelColor(),
        NSTextAlignment::Left,
    );
    title_lbl.setFrame(NSRect::new(
        NSPoint::new(CARD_PAD_X, CARD_PAD_Y),
        NSSize::new(130.0, 15.0),
    ));
    hero_card.addSubview(&title_lbl);

    let value_lbl = make_label(
        mtm,
        &hero.value,
        mono_digit_font(26.0, unsafe { NSFontWeightBold }),
        &NSColor::labelColor(),
        NSTextAlignment::Left,
    );
    value_lbl.setFrame(NSRect::new(
        NSPoint::new(CARD_PAD_X, CARD_PAD_Y + 14.0),
        NSSize::new(118.0, 32.0),
    ));
    hero_card.addSubview(&value_lbl);

    let right_x = CARD_PAD_X + 124.0;
    let right_w = CARD_INNER_WIDTH - 124.0;
    if let Some(top_meta) = hero.right_top {
        let lbl = make_label(
            mtm,
            &top_meta,
            mono_digit_font(11.5, unsafe { NSFontWeightMedium }),
            &NSColor::labelColor(),
            NSTextAlignment::Right,
        );
        lbl.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        lbl.setFrame(NSRect::new(
            NSPoint::new(right_x, CARD_PAD_Y + 10.0),
            NSSize::new(right_w, 15.0),
        ));
        hero_card.addSubview(&lbl);
    }
    if let Some(bot_meta) = hero.right_bottom {
        let lbl = make_label(
            mtm,
            &bot_meta,
            mono_digit_font(11.0, unsafe { NSFontWeightRegular }),
            &NSColor::secondaryLabelColor(),
            NSTextAlignment::Right,
        );
        lbl.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        lbl.setFrame(NSRect::new(
            NSPoint::new(right_x, CARD_PAD_Y + 26.0),
            NSSize::new(right_w, 15.0),
        ));
        hero_card.addSubview(&lbl);
    }

    let chart_header_y = CARD_PAD_Y + 48.0;
    let chart_caption = make_label(
        mtm,
        hero.chart_caption,
        system_font(10.0, unsafe { NSFontWeightMedium }),
        &NSColor::tertiaryLabelColor(),
        NSTextAlignment::Left,
    );
    chart_caption.setFrame(NSRect::new(
        NSPoint::new(CARD_PAD_X, chart_header_y),
        NSSize::new(140.0, 13.0),
    ));
    hero_card.addSubview(&chart_caption);

    let span_w = 54.0;
    let span_x = CARD_PAD_X + CARD_INNER_WIDTH - span_w;
    if let Some(write_color) = hero.secondary_color {
        let legend_font = system_font(9.5, unsafe { NSFontWeightMedium });
        let w_lbl_w = 30.0;
        let w_lbl_x = span_x - 8.0 - w_lbl_w;
        let w_dot_x = w_lbl_x - 8.0;
        let r_lbl_w = 27.0;
        let r_lbl_x = w_dot_x - 8.0 - r_lbl_w;
        let r_dot_x = r_lbl_x - 8.0;

        let r_dot = BarView::new(
            mtm,
            NSRect::new(
                NSPoint::new(r_dot_x, chart_header_y + 3.5),
                NSSize::new(6.0, 6.0),
            ),
            1.0,
            accent,
        );
        hero_card.addSubview(&r_dot);
        let r_lbl = make_label(
            mtm,
            "Read",
            legend_font.clone(),
            &NSColor::secondaryLabelColor(),
            NSTextAlignment::Left,
        );
        r_lbl.setFrame(NSRect::new(
            NSPoint::new(r_lbl_x, chart_header_y),
            NSSize::new(r_lbl_w, 13.0),
        ));
        hero_card.addSubview(&r_lbl);

        let w_dot = BarView::new(
            mtm,
            NSRect::new(
                NSPoint::new(w_dot_x, chart_header_y + 3.5),
                NSSize::new(6.0, 6.0),
            ),
            1.0,
            write_color,
        );
        hero_card.addSubview(&w_dot);
        let w_lbl = make_label(
            mtm,
            "Write",
            legend_font,
            &NSColor::secondaryLabelColor(),
            NSTextAlignment::Left,
        );
        w_lbl.setFrame(NSRect::new(
            NSPoint::new(w_lbl_x, chart_header_y),
            NSSize::new(w_lbl_w, 13.0),
        ));
        hero_card.addSubview(&w_lbl);
    }

    let span_text = format_time_span_label(hero.span);
    let span_lbl = make_label(
        mtm,
        &span_text,
        mono_digit_font(10.0, unsafe { NSFontWeightMedium }),
        &NSColor::secondaryLabelColor(),
        NSTextAlignment::Right,
    );
    span_lbl.setFrame(NSRect::new(
        NSPoint::new(span_x, chart_header_y),
        NSSize::new(span_w, 13.0),
    ));
    hero_card.addSubview(&span_lbl);

    let chart_size = NSSize::new(CARD_INNER_WIDTH, CHART_HEIGHT);
    let chart_image = render_chart_image(
        &hero.primary_series,
        hero.secondary_series.as_deref(),
        chart_size,
        scale,
        dark_mode,
        accent,
        hero.secondary_color,
    );
    let chart_view = NSImageView::imageViewWithImage(&chart_image, mtm);
    chart_view.setImageScaling(NSImageScaling::ScaleNone);
    chart_view.setFrame(NSRect::new(
        NSPoint::new(CARD_PAD_X, chart_header_y + 15.0),
        chart_size,
    ));
    hero_card.addSubview(&chart_view);

    container.addSubview(&hero_card);
    y += hero_h + SECTION_GAP;

    // 2-column detail breakdown card.
    let pairs = build_detail_pairs(module, snapshot, cfg);
    let rows = pairs.len().div_ceil(2);
    let detail_h = CARD_PAD_Y * 2.0 + (rows as f64) * DETAIL_ROW_HEIGHT;
    let detail_card = CardView::new(
        mtm,
        NSRect::new(NSPoint::new(OUTER_PAD, y), NSSize::new(INNER_WIDTH, detail_h)),
        CardKind::Surface,
        CARD_RADIUS,
    );
    let col_w = (CARD_INNER_WIDTH - DETAIL_COL_GAP) * 0.5;
    for (idx, (label, value)) in pairs.iter().enumerate() {
        let row = idx / 2;
        let col = idx % 2;
        let x = CARD_PAD_X + (col as f64) * (col_w + DETAIL_COL_GAP);
        let row_y = CARD_PAD_Y + (row as f64) * DETAIL_ROW_HEIGHT;

        let key_w = 70.0;
        let val_w = col_w - key_w;
        let key_lbl = make_label(
            mtm,
            label,
            system_font(10.5, unsafe { NSFontWeightRegular }),
            &NSColor::secondaryLabelColor(),
            NSTextAlignment::Left,
        );
        key_lbl.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        key_lbl.setFrame(NSRect::new(
            NSPoint::new(x, row_y + 1.5),
            NSSize::new(key_w, 15.0),
        ));
        detail_card.addSubview(&key_lbl);

        let val_lbl = make_label(
            mtm,
            value,
            mono_digit_font(11.0, unsafe { NSFontWeightSemibold }),
            &NSColor::labelColor(),
            NSTextAlignment::Right,
        );
        val_lbl.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        val_lbl.setFrame(NSRect::new(
            NSPoint::new(x + key_w, row_y + 1.0),
            NSSize::new(val_w, 15.0),
        ));
        detail_card.addSubview(&val_lbl);
    }
    container.addSubview(&detail_card);
    y += detail_h;

    // Top 5 user-owned processes card (CPU & RAM only).
    match module {
        ModuleId::Cpu => {
            y += SECTION_GAP;
            y = add_processes_card(
                mtm,
                container,
                y,
                &snapshot.top_cpu_procs,
                false,
                AlertLevel::Normal,
                dark_mode,
                accent,
                action_target,
                state,
            );
        }
        ModuleId::Ram => {
            let ram_alert = snapshot
                .ram
                .map(|r| {
                    evaluate_ram_threshold(
                        r.used_pct(),
                        r.pressure,
                        cfg.ram_use_memory_pressure,
                        cfg.warning_threshold,
                        cfg.critical_threshold,
                    )
                })
                .unwrap_or(AlertLevel::Normal);
            y += SECTION_GAP;
            y = add_processes_card(
                mtm,
                container,
                y,
                &snapshot.top_ram_procs,
                true,
                ram_alert,
                dark_mode,
                accent,
                action_target,
                state,
            );
        }
        ModuleId::Gpu | ModuleId::Disk | ModuleId::Battery => {}
    }

    y
}

#[allow(clippy::too_many_arguments)]
fn add_processes_card(
    mtm: MainThreadMarker,
    container: &FlippedView,
    y: f64,
    procs: &[ProcessEntry],
    is_ram: bool,
    ram_alert: AlertLevel,
    dark_mode: bool,
    accent: ChartColor,
    action_target: &PopoverActionTarget,
    state: &PopoverState,
) -> f64 {
    let shown = procs.len().min(5);
    if is_ram {
        *state.ram_procs.borrow_mut() = procs.iter().take(shown).cloned().collect();
    }
    let body_rows = shown.max(1);
    let header_h = 18.0;
    let card_h = CARD_PAD_Y * 2.0 + header_h + 4.0 + (body_rows as f64) * PROC_ROW_HEIGHT;
    let card = CardView::new(
        mtm,
        NSRect::new(NSPoint::new(OUTER_PAD, y), NSSize::new(INNER_WIDTH, card_h)),
        CardKind::Surface,
        CARD_RADIUS,
    );

    let (title_text, title_color) = if is_ram {
        match ram_alert {
            AlertLevel::Warning => (
                "RAM Tinggi · klik ✕ untuk akhiri",
                if dark_mode {
                    srgb(1.0, 0.78, 0.34, 1.0)
                } else {
                    srgb(0.76, 0.42, 0.02, 1.0)
                },
            ),
            AlertLevel::Critical => (
                "RAM Tinggi · klik ✕ untuk akhiri",
                if dark_mode {
                    srgb(1.0, 0.42, 0.38, 1.0)
                } else {
                    srgb(0.82, 0.16, 0.14, 1.0)
                },
            ),
            AlertLevel::Normal => ("Top Processes", NSColor::secondaryLabelColor()),
        }
    } else {
        ("Top Processes", NSColor::secondaryLabelColor())
    };
    let title = make_label(
        mtm,
        title_text,
        system_font(11.0, unsafe { NSFontWeightSemibold }),
        &title_color,
        NSTextAlignment::Left,
    );
    title.setFrame(NSRect::new(
        NSPoint::new(CARD_PAD_X, CARD_PAD_Y),
        NSSize::new(CARD_INNER_WIDTH - 68.0, header_h),
    ));
    card.addSubview(&title);

    let metric_lbl = make_label(
        mtm,
        if is_ram { "Memory" } else { "CPU" },
        system_font(10.5, unsafe { NSFontWeightMedium }),
        &NSColor::tertiaryLabelColor(),
        NSTextAlignment::Right,
    );
    metric_lbl.setFrame(NSRect::new(
        NSPoint::new(CARD_PAD_X + CARD_INNER_WIDTH - 64.0, CARD_PAD_Y),
        NSSize::new(64.0, header_h),
    ));
    card.addSubview(&metric_lbl);

    let list_y = CARD_PAD_Y + header_h + 4.0;
    if shown == 0 {
        let empty = make_label(
            mtm,
            "No process data available",
            system_font(11.0, unsafe { NSFontWeightRegular }),
            &NSColor::tertiaryLabelColor(),
            NSTextAlignment::Left,
        );
        empty.setFrame(NSRect::new(
            NSPoint::new(CARD_PAD_X, list_y + 2.0),
            NSSize::new(CARD_INNER_WIDTH, 16.0),
        ));
        card.addSubview(&empty);
    } else {
        let peak = procs
            .iter()
            .take(5)
            .map(|p| {
                if is_ram {
                    p.memory_bytes as f64
                } else {
                    sanitize_non_neg(p.cpu_percent as f64)
                }
            })
            .fold(0.0_f64, f64::max)
            .max(1.0);

        let self_pid = std::process::id() as i32;
        let (name_w, bar_x, bar_w, val_x, val_w) = if is_ram {
            (
                152.0,
                CARD_PAD_X + 158.0,
                46.0,
                CARD_PAD_X + 210.0,
                60.0,
            )
        } else {
            let bw = 56.0;
            let vw = 58.0;
            let nw = CARD_INNER_WIDTH - bw - vw - 14.0;
            let bx = CARD_PAD_X + nw + 7.0;
            let vx = bx + bw + 7.0;
            (nw, bx, bw, vx, vw)
        };

        for (i, proc_entry) in procs.iter().take(5).enumerate() {
            let row_y = list_y + (i as f64) * PROC_ROW_HEIGHT;
            let raw = if is_ram {
                proc_entry.memory_bytes as f64
            } else {
                sanitize_non_neg(proc_entry.cpu_percent as f64)
            };
            let ratio = (raw / peak).clamp(0.0, 1.0);
            let value_text = if is_ram {
                format_bytes(proc_entry.memory_bytes)
            } else {
                format!("{:.1}%", sanitize_non_neg(proc_entry.cpu_percent as f64))
            };

            let name_lbl = make_label(
                mtm,
                &proc_entry.name,
                system_font(11.5, unsafe { NSFontWeightRegular }),
                &NSColor::labelColor(),
                NSTextAlignment::Left,
            );
            name_lbl.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
            name_lbl.setFrame(NSRect::new(
                NSPoint::new(CARD_PAD_X, row_y + 2.0),
                NSSize::new(name_w, 16.0),
            ));
            card.addSubview(&name_lbl);

            let bar = BarView::new(
                mtm,
                NSRect::new(NSPoint::new(bar_x, row_y + 8.0), NSSize::new(bar_w, 4.0)),
                ratio,
                accent,
            );
            card.addSubview(&bar);

            let val_lbl = make_label(
                mtm,
                &value_text,
                mono_digit_font(11.0, unsafe { NSFontWeightMedium }),
                &NSColor::secondaryLabelColor(),
                NSTextAlignment::Right,
            );
            val_lbl.setFrame(NSRect::new(
                NSPoint::new(val_x, row_y + 2.0),
                NSSize::new(val_w, 16.0),
            ));
            card.addSubview(&val_lbl);

            if is_ram && proc_entry.pid > 1 && proc_entry.pid != self_pid {
                let tooltip = format!("Akhiri {} (PID {})", proc_entry.name, proc_entry.pid);
                let kill_btn = make_icon_button(
                    mtm,
                    "xmark.circle.fill",
                    "✕",
                    &tooltip,
                    sel!(killRamProcess:),
                    action_target,
                );
                kill_btn.setTag(i as isize);
                kill_btn.setFrame(NSRect::new(
                    NSPoint::new(CARD_PAD_X + CARD_INNER_WIDTH - 18.0, row_y + 1.0),
                    NSSize::new(18.0, 18.0),
                ));
                card.addSubview(&kill_btn);
            }
        }
    }

    container.addSubview(&card);
    y + card_h
}

struct HeroData {
    value: String,
    right_top: Option<String>,
    right_bottom: Option<String>,
    chart_caption: &'static str,
    span: Duration,
    primary_series: Vec<f32>,
    secondary_series: Option<Vec<f32>>,
    secondary_color: Option<ChartColor>,
}

fn build_hero_data(module: ModuleId, snapshot: &SystemSnapshot, cfg: &ModuleConfig) -> HeroData {
    match module {
        ModuleId::Cpu => {
            let cpu = snapshot.cpu;
            let value = cpu
                .map(|c| format_pct_1(c.total_pct))
                .unwrap_or_else(|| "N/A".to_string());
            let right_top = cfg
                .show_temp_in_popover
                .then(|| format_temp(cpu.and_then(|c| c.temp_celsius)));
            let right_bottom = cfg
                .show_power_in_popover
                .then(|| format_watts(cpu.and_then(|c| c.power_watts)));
            HeroData {
                value,
                right_top,
                right_bottom,
                chart_caption: "Usage",
                span: snapshot.cpu_history.time_span(),
                primary_series: snapshot.cpu_history.iter().map(|(_, v)| v).collect(),
                secondary_series: None,
                secondary_color: None,
            }
        }
        ModuleId::Gpu => {
            let gpu = snapshot.gpu;
            let value = gpu
                .and_then(|g| g.usage_pct)
                .map(format_pct_1)
                .unwrap_or_else(|| "N/A".to_string());
            let right_top = cfg
                .show_temp_in_popover
                .then(|| format_temp(gpu.and_then(|g| g.temp_celsius)))
                .or_else(|| gpu.and_then(|g| g.freq_mhz).map(|m| format!("{m} MHz")));
            let right_bottom = cfg
                .show_power_in_popover
                .then(|| format_watts(gpu.and_then(|g| g.power_watts)));
            HeroData {
                value,
                right_top,
                right_bottom,
                chart_caption: "Usage",
                span: snapshot.gpu_history.time_span(),
                primary_series: snapshot.gpu_history.iter().map(|(_, v)| v).collect(),
                secondary_series: None,
                secondary_color: None,
            }
        }
        ModuleId::Ram => {
            let ram = snapshot.ram;
            let value = ram
                .map(|r| format_pct_1(r.used_pct()))
                .unwrap_or_else(|| "N/A".to_string());
            let right_top = ram.map(|r| format!("{} pressure", pressure_label(r.pressure)));
            let right_bottom = ram.map(|r| {
                format!(
                    "{:.1} / {:.1} GB",
                    r.used_bytes as f64 / GIB,
                    r.total_bytes as f64 / GIB
                )
            });
            HeroData {
                value,
                right_top,
                right_bottom,
                chart_caption: "Memory Used",
                span: snapshot.ram_history.time_span(),
                primary_series: snapshot.ram_history.iter().map(|(_, v)| v).collect(),
                secondary_series: None,
                secondary_color: None,
            }
        }
        ModuleId::Disk => {
            let disk = snapshot.disk;
            let value = disk
                .map(|d| format_pct_1(d.used_pct()))
                .unwrap_or_else(|| "N/A".to_string());
            let right_top = disk.map(|d| format!("{:.0} GB free", d.available_bytes as f64 / GIB));
            let right_bottom = disk.map(|d| {
                format!(
                    "R {:.1} · W {:.1} MB/s",
                    sanitize_non_neg(d.read_mb_s),
                    sanitize_non_neg(d.write_mb_s)
                )
            });
            let read_span = snapshot.disk_read_history.time_span();
            let write_span = snapshot.disk_write_history.time_span();
            HeroData {
                value,
                right_top,
                right_bottom,
                chart_caption: "Read / Write Throughput",
                span: read_span.max(write_span),
                primary_series: snapshot.disk_read_history.iter().map(|(_, v)| v).collect(),
                secondary_series: Some(
                    snapshot
                        .disk_write_history
                        .iter()
                        .map(|(_, v)| v)
                        .collect(),
                ),
                secondary_color: Some(ChartColor {
                    r: 0.25,
                    g: 0.80,
                    b: 0.52,
                    a: 1.0,
                }),
            }
        }
        ModuleId::Battery => {
            let bat = snapshot.battery;
            let value = bat
                .map(|b| format_pct_1(b.percent))
                .unwrap_or_else(|| "N/A".to_string());
            let right_top = bat.map(|b| battery_state_label(b.state).to_string());
            let right_bottom = cfg
                .show_power_in_popover
                .then(|| format_watts(bat.and_then(|b| b.power_watts.map(f32::abs))))
                .or_else(|| {
                    cfg.show_temp_in_popover
                        .then(|| format_temp(bat.and_then(|b| b.temp_celsius)))
                });
            HeroData {
                value,
                right_top,
                right_bottom,
                chart_caption: "Charge Level",
                span: snapshot.battery_history.time_span(),
                primary_series: snapshot.battery_history.iter().map(|(_, v)| v).collect(),
                secondary_series: None,
                secondary_color: None,
            }
        }
    }
}

fn build_detail_pairs(
    module: ModuleId,
    snapshot: &SystemSnapshot,
    cfg: &ModuleConfig,
) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    match module {
        ModuleId::Cpu => {
            let c = snapshot.cpu;
            rows.push(("User", c.map_or("N/A".into(), |s| format_pct_1(s.user_pct))));
            rows.push(("System", c.map_or("N/A".into(), |s| format_pct_1(s.sys_pct))));
            rows.push(("Idle", c.map_or("N/A".into(), |s| format_pct_1(s.idle_pct))));
            rows.push((
                "P-Core",
                c.and_then(|s| s.p_core_pct)
                    .map_or("N/A".into(), format_pct_1),
            ));
            rows.push((
                "E-Core",
                c.and_then(|s| s.e_core_pct)
                    .map_or("N/A".into(), format_pct_1),
            ));
            rows.push((
                "P-Freq",
                c.and_then(|s| s.p_core_mhz)
                    .map_or("N/A".into(), |m| format!("{m} MHz")),
            ));
            rows.push((
                "E-Freq",
                c.and_then(|s| s.e_core_mhz)
                    .map_or("N/A".into(), |m| format!("{m} MHz")),
            ));
            if cfg.show_temp_in_popover {
                rows.push(("Temp", format_temp(c.and_then(|s| s.temp_celsius))));
            }
            if cfg.show_power_in_popover {
                rows.push(("Power", format_watts(c.and_then(|s| s.power_watts))));
            }
        }
        ModuleId::Gpu => {
            let g = snapshot.gpu;
            rows.push((
                "Usage",
                g.and_then(|s| s.usage_pct)
                    .map_or("N/A".into(), format_pct_1),
            ));
            rows.push((
                "Freq",
                g.and_then(|s| s.freq_mhz)
                    .map_or("N/A".into(), |m| format!("{m} MHz")),
            ));
            if cfg.show_temp_in_popover {
                rows.push(("Temp", format_temp(g.and_then(|s| s.temp_celsius))));
            }
            if cfg.show_power_in_popover {
                rows.push(("Power", format_watts(g.and_then(|s| s.power_watts))));
            }
        }
        ModuleId::Ram => {
            let r = snapshot.ram;
            rows.push(("App", r.map_or("N/A".into(), |s| format_gb(s.app_bytes))));
            rows.push(("Wired", r.map_or("N/A".into(), |s| format_gb(s.wired_bytes))));
            rows.push((
                "Compressed",
                r.map_or("N/A".into(), |s| format_gb(s.compressed_bytes)),
            ));
            rows.push(("Cached", r.map_or("N/A".into(), |s| format_gb(s.cached_bytes))));
            rows.push((
                "Swap",
                r.map_or("N/A".into(), |s| format_gb(s.swap_used_bytes)),
            ));
            rows.push((
                "Pressure",
                r.map_or("N/A".into(), |s| pressure_label(s.pressure).to_string()),
            ));
        }
        ModuleId::Disk => {
            let d = snapshot.disk;
            rows.push(("Used", d.map_or("N/A".into(), |s| format_gb(s.used_bytes))));
            rows.push((
                "Free",
                d.map_or("N/A".into(), |s| format_gb(s.available_bytes)),
            ));
            rows.push(("Total", d.map_or("N/A".into(), |s| format_gb(s.total_bytes))));
            rows.push(("Usage", d.map_or("N/A".into(), |s| format_pct_1(s.used_pct()))));
            rows.push((
                "Read",
                d.map_or("N/A".into(), |s| {
                    format!("{:.1} MB/s", sanitize_non_neg(s.read_mb_s))
                }),
            ));
            rows.push((
                "Write",
                d.map_or("N/A".into(), |s| {
                    format!("{:.1} MB/s", sanitize_non_neg(s.write_mb_s))
                }),
            ));
        }
        ModuleId::Battery => {
            let b = snapshot.battery;
            rows.push((
                "State",
                b.map_or("N/A".into(), |s| battery_state_label(s.state).to_string()),
            ));
            rows.push((
                "Remaining",
                b.and_then(|s| s.time_remaining_mins)
                    .map_or("N/A".into(), format_mins),
            ));
            rows.push((
                "Health",
                b.and_then(|s| s.health_pct)
                    .map_or("N/A".into(), format_pct_0),
            ));
            rows.push((
                "Cycles",
                b.and_then(|s| s.cycle_count)
                    .map_or("N/A".into(), |c| c.to_string()),
            ));
            rows.push((
                "Voltage",
                b.and_then(|s| s.voltage_v)
                    .filter(|v| v.is_finite())
                    .map_or("N/A".into(), |v| format!("{v:.2} V")),
            ));
            rows.push((
                "Current",
                b.and_then(|s| s.current_ma)
                    .map_or("N/A".into(), |ma| format!("{ma} mA")),
            ));
            if cfg.show_temp_in_popover {
                rows.push(("Temp", format_temp(b.and_then(|s| s.temp_celsius))));
            }
            if cfg.show_power_in_popover {
                rows.push(("Power", format_watts(b.and_then(|s| s.power_watts))));
            }
        }
    }
    rows
}

fn clear_subviews(view: &NSView) {
    let subviews = view.subviews();
    for i in (0..subviews.len()).rev() {
        subviews.objectAtIndex(i).removeFromSuperview();
    }
}

fn make_label(
    mtm: MainThreadMarker,
    text: &str,
    font: Retained<NSFont>,
    color: &NSColor,
    alignment: NSTextAlignment,
) -> Retained<NSTextField> {
    let label = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    label.setFont(Some(&font));
    label.setTextColor(Some(color));
    label.setAlignment(alignment);
    label
}

fn make_icon_button(
    mtm: MainThreadMarker,
    symbol: &str,
    fallback: &str,
    tooltip: &str,
    action: objc2::runtime::Sel,
    target: &PopoverActionTarget,
) -> Retained<NSButton> {
    let desc = NSString::from_str(tooltip);
    let btn = if let Some(img) =
        NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(symbol), Some(&desc))
    {
        let b = unsafe { NSButton::buttonWithImage_target_action(&img, Some(target), Some(action), mtm) };
        b.setImagePosition(NSCellImagePosition::ImageOnly);
        b.setImageScaling(NSImageScaling::ScaleProportionallyDown);
        b.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        b
    } else {
        let b = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::from_str(fallback),
                Some(target),
                Some(action),
                mtm,
            )
        };
        b.setFont(Some(&system_font(13.0, unsafe { NSFontWeightRegular })));
        b
    };
    btn.setBordered(false);
    btn.setButtonType(NSButtonType::MomentaryChange);
    btn.setToolTip(Some(&desc));
    btn
}

fn module_accent(module: ModuleId, dark_mode: bool) -> ChartColor {
    match (module, dark_mode) {
        (ModuleId::Cpu, true) => ChartColor { r: 0.28, g: 0.64, b: 1.0, a: 1.0 },
        (ModuleId::Cpu, false) => ChartColor { r: 0.04, g: 0.48, b: 0.96, a: 1.0 },
        (ModuleId::Gpu, true) => ChartColor { r: 0.66, g: 0.50, b: 1.0, a: 1.0 },
        (ModuleId::Gpu, false) => ChartColor { r: 0.46, g: 0.30, b: 0.88, a: 1.0 },
        (ModuleId::Ram, true) => ChartColor { r: 0.24, g: 0.82, b: 0.72, a: 1.0 },
        (ModuleId::Ram, false) => ChartColor { r: 0.06, g: 0.62, b: 0.54, a: 1.0 },
        (ModuleId::Disk, true) => ChartColor { r: 0.28, g: 0.64, b: 1.0, a: 1.0 },
        (ModuleId::Disk, false) => ChartColor { r: 0.04, g: 0.48, b: 0.96, a: 1.0 },
        (ModuleId::Battery, true) => ChartColor { r: 0.28, g: 0.82, b: 0.48, a: 1.0 },
        (ModuleId::Battery, false) => ChartColor { r: 0.14, g: 0.64, b: 0.32, a: 1.0 },
    }
}

fn system_font(size: f64, weight: f64) -> Retained<NSFont> {
    NSFont::systemFontOfSize_weight(size, weight)
}

fn mono_digit_font(size: f64, weight: f64) -> Retained<NSFont> {
    NSFont::monospacedDigitSystemFontOfSize_weight(size, weight)
}

fn format_pct_1(value: f32) -> String {
    if value.is_finite() {
        format!("{:.1}%", value.clamp(0.0, 100.0))
    } else {
        "N/A".to_string()
    }
}

fn format_pct_0(value: f32) -> String {
    if value.is_finite() {
        format!("{:.0}%", value.clamp(0.0, 100.0))
    } else {
        "N/A".to_string()
    }
}

fn format_temp(temp: Option<f32>) -> String {
    temp.filter(|v| v.is_finite())
        .map_or_else(|| "N/A".to_string(), |v| format!("{v:.0}°C"))
}

fn format_watts(watts: Option<f32>) -> String {
    watts
        .filter(|v| v.is_finite())
        .map_or_else(|| "N/A".to_string(), |v| format!("{v:.1} W"))
}

fn format_gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / GIB)
}

fn format_bytes(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.1} GB", b / GIB)
    } else {
        format!("{:.0} MB", b / MIB)
    }
}

fn format_mins(mins: u32) -> String {
    let h = mins / 60;
    let m = mins % 60;
    if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m")
    }
}

fn pressure_label(pressure: MemoryPressure) -> &'static str {
    match pressure {
        MemoryPressure::Normal => "Normal",
        MemoryPressure::Warning => "Warning",
        MemoryPressure::Critical => "Critical",
    }
}

fn battery_state_label(state: BatteryState) -> &'static str {
    match state {
        BatteryState::Charging => "Charging",
        BatteryState::Discharging => "Discharging",
        BatteryState::AcPower => "AC Power",
        BatteryState::Unknown => "Unknown",
    }
}

fn sanitize_non_neg(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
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

/// Collapses multi-line config errors (such as TOML parse diagnostics) onto one banner line.
fn format_config_error_banner(err: &str) -> String {
    let collapsed = err.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("Config: {collapsed}")
}

fn compute_popover_render_key(
    active_tab: Option<ModuleId>,
    tabs: &[ModuleId],
    snapshot: &SystemSnapshot,
    config: &Config,
    dark_mode: bool,
    scale: f64,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    active_tab.hash(&mut hasher);
    tabs.hash(&mut hasher);
    dark_mode.hash(&mut hasher);
    scale.to_bits().hash(&mut hasher);
    snapshot
        .config_error
        .as_deref()
        .map(format_config_error_banner)
        .hash(&mut hasher);

    if let Some(module) = active_tab {
        let default_cfg = ModuleConfig::default_for(module);
        let cfg = config.modules.get(&module).unwrap_or(&default_cfg);
        let hero = build_hero_data(module, snapshot, cfg);
        hero.value.hash(&mut hasher);
        hero.right_top.hash(&mut hasher);
        hero.right_bottom.hash(&mut hasher);
        hero.chart_caption.hash(&mut hasher);
        format_time_span_label(hero.span).hash(&mut hasher);
        hash_series(&hero.primary_series, &mut hasher);
        if let Some(sec) = hero.secondary_series.as_deref() {
            true.hash(&mut hasher);
            hash_series(sec, &mut hasher);
        } else {
            false.hash(&mut hasher);
        }
        build_detail_pairs(module, snapshot, cfg).hash(&mut hasher);
        match module {
            ModuleId::Cpu => {
                for p in snapshot.top_cpu_procs.iter().take(5) {
                    p.pid.hash(&mut hasher);
                    p.name.hash(&mut hasher);
                    quantize_f32(p.cpu_percent).hash(&mut hasher);
                }
            }
            ModuleId::Ram => {
                for p in snapshot.top_ram_procs.iter().take(5) {
                    p.pid.hash(&mut hasher);
                    p.name.hash(&mut hasher);
                    (p.memory_bytes / (1024 * 1024)).hash(&mut hasher);
                }
            }
            ModuleId::Gpu | ModuleId::Disk | ModuleId::Battery => {}
        }
    }

    hasher.finish()
}

fn hash_series(samples: &[f32], hasher: &mut DefaultHasher) {
    samples.len().hash(hasher);
    for &v in samples {
        quantize_f32(v).hash(hasher);
    }
}

fn quantize_f32(value: f32) -> i32 {
    if value.is_finite() {
        (value * 10.0).round() as i32
    } else {
        i32::MIN
    }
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
    fn popover_tab_fallback_selects_first_enabled_module() {
        let mut config = Config::default();
        config.module_order = vec![
            ModuleId::Gpu,
            ModuleId::Battery,
            ModuleId::Ram,
            ModuleId::Cpu,
            ModuleId::Disk,
        ];
        config.modules.get_mut(&ModuleId::Gpu).unwrap().enabled = false;
        config.modules.get_mut(&ModuleId::Battery).unwrap().enabled = true;
        config.modules.get_mut(&ModuleId::Ram).unwrap().enabled = true;
        config.modules.get_mut(&ModuleId::Cpu).unwrap().enabled = false;
        config.modules.get_mut(&ModuleId::Disk).unwrap().enabled = false;

        // Requested module is disabled -> falls back to first enabled in module_order.
        assert_eq!(
            resolve_popover_tab(Some(ModuleId::Gpu), &config),
            Some(ModuleId::Battery)
        );
        // Requested module is enabled -> keeps it.
        assert_eq!(
            resolve_popover_tab(Some(ModuleId::Ram), &config),
            Some(ModuleId::Ram)
        );
        // No module requested -> selects first enabled in module_order.
        assert_eq!(resolve_popover_tab(None, &config), Some(ModuleId::Battery));

        // Zero enabled modules -> None.
        for id in ModuleId::ALL {
            config.modules.get_mut(&id).unwrap().enabled = false;
        }
        assert_eq!(resolve_popover_tab(Some(ModuleId::Cpu), &config), None);
        assert_eq!(resolve_popover_tab(None, &config), None);
    }

    #[test]
    fn format_config_error_banner_collapses_multiline_toml_errors() {
        let raw = "config TOML parse error: TOML parse error at line 3, column 1\n  |\n3 | foo = [\n  |       ^\ninvalid array\n";
        assert_eq!(
            format_config_error_banner(raw),
            "Config: config TOML parse error: TOML parse error at line 3, column 1 | 3 | foo = [ | ^ invalid array"
        );
    }

    #[test]
    fn popover_render_key_skips_unchanged_and_tracks_active_tab_changes() {
        use crate::model::CpuSample;
        use std::time::Instant;

        let config = Config::default();
        let tabs = enabled_modules(&config);
        let mut snap = SystemSnapshot {
            cpu: Some(CpuSample {
                total_pct: 25.0,
                user_pct: 15.0,
                sys_pct: 10.0,
                idle_pct: 75.0,
                p_core_pct: None,
                e_core_pct: None,
                p_core_mhz: None,
                e_core_mhz: None,
                temp_celsius: Some(50.0),
                power_watts: Some(4.2),
            }),
            ..SystemSnapshot::default()
        };
        let now = Instant::now();
        snap.cpu_history.push(now, 25.0);

        let base = compute_popover_render_key(Some(ModuleId::Cpu), &tabs, &snap, &config, true, 2.0);
        // Identical inputs yield identical key (skip rebuild).
        assert_eq!(
            base,
            compute_popover_render_key(Some(ModuleId::Cpu), &tabs, &snap, &config, true, 2.0)
        );
        // Sub-display floating-point jitter stays unchanged.
        snap.cpu.as_mut().unwrap().total_pct = 25.01;
        assert_eq!(
            base,
            compute_popover_render_key(Some(ModuleId::Cpu), &tabs, &snap, &config, true, 2.0)
        );
        // Inactive module changes do not invalidate the active CPU tab.
        snap.battery_history.push(now, 80.0);
        assert_eq!(
            base,
            compute_popover_render_key(Some(ModuleId::Cpu), &tabs, &snap, &config, true, 2.0)
        );
        // Visible CPU readout change, appearance change, and config error all invalidate.
        snap.cpu.as_mut().unwrap().total_pct = 31.5;
        let cpu_changed =
            compute_popover_render_key(Some(ModuleId::Cpu), &tabs, &snap, &config, true, 2.0);
        assert_ne!(base, cpu_changed);
        assert_ne!(
            cpu_changed,
            compute_popover_render_key(Some(ModuleId::Cpu), &tabs, &snap, &config, false, 2.0)
        );
        snap.config_error = Some("line 1\nline 2".to_string());
        assert_ne!(
            cpu_changed,
            compute_popover_render_key(Some(ModuleId::Cpu), &tabs, &snap, &config, true, 2.0)
        );
    }
}
