use crate::config::Config;
use crate::model::{ModuleId, SystemSnapshot};
use crate::ui::layout::{compute_menu_bar_layout, hit_test_segment, MenuBarLayout};
use crate::ui::render::render_menu_bar_image;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSEvent,
    NSEventModifierFlags, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength, NSView,
};
use objc2_foundation::{NSArray, NSObject, NSPoint, NSRect, NSSize, NSString};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const DEFAULT_BAR_HEIGHT: f64 = 22.0;

/// User actions emitted by the menu bar status item and its context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusBarAction {
    TogglePopover(Option<ModuleId>),
    OpenSettings,
    OpenConfigFile,
    ReloadConfig,
    Quit,
}

struct MenuTargetIvars {
    on_action: Rc<dyn Fn(StatusBarAction)>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and MenuTarget does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = MenuTargetIvars]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _sender: Option<&AnyObject>) {
            (self.ivars().on_action)(StatusBarAction::OpenSettings);
        }

        #[unsafe(method(openConfigFile:))]
        fn open_config_file(&self, _sender: Option<&AnyObject>) {
            (self.ivars().on_action)(StatusBarAction::OpenConfigFile);
        }

        #[unsafe(method(reloadConfig:))]
        fn reload_config(&self, _sender: Option<&AnyObject>) {
            (self.ivars().on_action)(StatusBarAction::ReloadConfig);
        }

        #[unsafe(method(quitApp:))]
        fn quit_app(&self, _sender: Option<&AnyObject>) {
            (self.ivars().on_action)(StatusBarAction::Quit);
        }
    }
);

impl MenuTarget {
    fn new(mtm: MainThreadMarker, on_action: Rc<dyn Fn(StatusBarAction)>) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(MenuTargetIvars { on_action });
        unsafe { msg_send![super(this), init] }
    }
}

struct StatusBarViewIvars {
    layout: RefCell<MenuBarLayout>,
    image: RefCell<Option<Retained<NSImage>>>,
    last_clicked_module: Cell<Option<ModuleId>>,
    menu: Retained<NSMenu>,
    on_action: Rc<dyn Fn(StatusBarAction)>,
}

define_class!(
    // SAFETY: NSView subclass is main-thread only and does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = StatusBarViewIvars]
    struct StatusBarView;

    impl StatusBarView {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty_rect: NSRect) {
            if let Some(image) = self.ivars().image.borrow().as_ref() {
                let bounds = self.bounds();
                let img_size = image.size();
                let y = ((bounds.size.height - img_size.height) * 0.5).max(0.0);
                image.drawInRect(NSRect::new(NSPoint::new(0.0, y), img_size));
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if event.modifierFlags().contains(NSEventModifierFlags::Control) {
                NSMenu::popUpContextMenu_withEvent_forView(&self.ivars().menu, event, self);
                return;
            }
            let local = self.convertPoint_fromView(event.locationInWindow(), None);
            let hit = hit_test_segment(&self.ivars().layout.borrow(), local.x);
            if let Some(module) = hit {
                self.ivars().last_clicked_module.set(module);
                (self.ivars().on_action)(StatusBarAction::TogglePopover(module));
            }
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            NSMenu::popUpContextMenu_withEvent_forView(&self.ivars().menu, event, self);
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn view_did_change_effective_appearance(&self) {
            let _: () = unsafe { msg_send![super(self), viewDidChangeEffectiveAppearance] };
            let Ok(layout) = self.ivars().layout.try_borrow() else {
                return;
            };
            if layout.segments.is_empty() {
                return;
            }
            let dark_mode = is_dark_appearance(self);
            let scale = backing_scale_factor(self);
            let image = render_menu_bar_image(&layout, dark_mode, scale);
            drop(layout);
            let Ok(mut image_slot) = self.ivars().image.try_borrow_mut() else {
                return;
            };
            *image_slot = Some(image);
            self.setNeedsDisplay(true);
        }
    }
);

impl StatusBarView {
    fn new(
        mtm: MainThreadMarker,
        frame: NSRect,
        menu: Retained<NSMenu>,
        on_action: Rc<dyn Fn(StatusBarAction)>,
    ) -> Retained<Self> {
        let initial_layout = MenuBarLayout {
            total_width: frame.size.width.max(1.0),
            segments: Vec::new(),
            render_key: 0,
        };
        let this = mtm.alloc::<Self>().set_ivars(StatusBarViewIvars {
            layout: RefCell::new(initial_layout),
            image: RefCell::new(None),
            last_clicked_module: Cell::new(None),
            menu,
            on_action,
        });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

/// Manages the single unified `NSStatusItem`, custom hit-tested view, and context menu.
pub struct StatusBarController {
    status_item: Retained<NSStatusItem>,
    view: Retained<StatusBarView>,
    _menu: Retained<NSMenu>,
    _menu_target: Retained<MenuTarget>,
    last_render_state: Option<(u64, bool, u64, u64)>,
}

impl StatusBarController {
    /// Creates a new status bar item using `NSVariableStatusItemLength`.
    pub fn new(mtm: MainThreadMarker, on_action: Rc<dyn Fn(StatusBarAction)>) -> Self {
        let status_item =
            NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let button = status_item
            .button(mtm)
            .expect("NSStatusItem should provide a button");
        button.setTitle(&NSString::from_str(""));

        let menu_target = MenuTarget::new(mtm, Rc::clone(&on_action));
        let menu = build_context_menu(mtm, &menu_target);

        let initial_height = button.bounds().size.height.max(DEFAULT_BAR_HEIGHT);
        let initial_frame = NSRect::new(NSPoint::ZERO, NSSize::new(26.0, initial_height));
        let view = StatusBarView::new(mtm, initial_frame, menu.clone(), on_action);
        button.addSubview(&view);

        Self {
            status_item,
            view,
            _menu: menu,
            _menu_target: menu_target,
            last_render_state: None,
        }
    }

    /// Re-layouts and redraws the menu bar image only when render state changes.
    pub fn update(&mut self, snapshot: &SystemSnapshot, config: &Config) {
        let layout = compute_menu_bar_layout(snapshot, config);
        let dark_mode = is_dark_appearance(&self.view);
        let scale = backing_scale_factor(&self.view);
        let height = unsafe { self.view.superview() } // SAFETY: status_item retains its button superview on the main thread.
            .map(|s| s.bounds().size.height)
            .filter(|&h| h > 0.0)
            .unwrap_or(DEFAULT_BAR_HEIGHT);
        let state = (layout.render_key, dark_mode, scale.to_bits(), height.to_bits());
        if self.last_render_state == Some(state) {
            return;
        }
        self.last_render_state = Some(state);

        let width = layout.total_width.ceil().max(1.0);

        if (self.status_item.length() - width).abs() > 0.5 {
            self.status_item.setLength(width);
        }
        self.view
            .setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(width, height)));

        let image = render_menu_bar_image(&layout, dark_mode, scale);
        *self.view.ivars().layout.borrow_mut() = layout;
        *self.view.ivars().image.borrow_mut() = Some(image);
        self.view.setNeedsDisplay(true);
    }

    /// Returns the status view and segment rectangle for anchoring the popover arrow.
    pub fn anchor_rect(&self) -> (Retained<NSView>, NSRect) {
        let bounds = self.view.bounds();
        let target_module = self.view.ivars().last_clicked_module.get();
        let rect = self
            .view
            .ivars()
            .layout
            .borrow()
            .segments
            .iter()
            .find(|seg| seg.module == target_module)
            .map(|seg| {
                NSRect::new(
                    NSPoint::new(seg.x, 0.0),
                    NSSize::new(seg.width, bounds.size.height),
                )
            })
            .unwrap_or(bounds);
        (Retained::into_super(self.view.clone()), rect)
    }
}

fn build_context_menu(mtm: MainThreadMarker, target: &MenuTarget) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("Macstats"));
    menu.setAutoenablesItems(false);

    let items = [
        Some(("Settings...", sel!(openSettings:))),
        Some(("Buka config.toml", sel!(openConfigFile:))),
        Some(("Muat Ulang Config", sel!(reloadConfig:))),
        None,
        Some(("Quit Macstats", sel!(quitApp:))),
    ];

    for entry in items {
        match entry {
            Some((title, action)) => {
                let item = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        mtm.alloc(),
                        &NSString::from_str(title),
                        Some(action),
                        &NSString::from_str(""),
                    )
                };
                unsafe { item.setTarget(Some(target)) };
                menu.addItem(&item);
            }
            None => menu.addItem(&NSMenuItem::separatorItem(mtm)),
        }
    }

    menu
}

/// Returns `true` when `view`'s effective appearance resolves to Dark Aqua.
pub(crate) fn is_dark_appearance(view: &NSView) -> bool {
    let dark = unsafe { NSAppearanceNameDarkAqua };
    let aqua = unsafe { NSAppearanceNameAqua };
    let names = NSArray::from_slice(&[dark, aqua]);
    view.effectiveAppearance()
        .bestMatchFromAppearancesWithNames(&names)
        .is_some_and(|matched| matched.isEqualToString(dark))
}

/// Returns the backing scale factor of `view`'s window, defaulting to `2.0`.
pub(crate) fn backing_scale_factor(view: &NSView) -> f64 {
    view.window()
        .map(|w| w.backingScaleFactor())
        .filter(|&s| s.is_finite() && s > 0.0)
        .unwrap_or(2.0)
}
