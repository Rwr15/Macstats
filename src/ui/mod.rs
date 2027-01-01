pub mod layout;
pub mod popover;
pub mod render;
pub mod settings;
pub mod status_bar;

use crate::collectors::{kill_user_process, KillSignal};
use crate::config::Config;
use crate::model::{ModuleId, ProcessEntry, SystemSnapshot};
use crate::runtime::{
    default_launch_agents_dir, sync_launch_agent_plist, RuntimeEvent, RuntimeHandle,
};
use crate::ui::popover::{PopoverCallbacks, PopoverController};
use crate::ui::settings::{SettingsCallbacks, SettingsWindowController};
use crate::ui::status_bar::{StatusBarAction, StatusBarController};
use objc2::rc::Retained;
use objc2::{define_class, msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSAlertStyle, NSApplication,
    NSWorkspace,
};
use objc2_foundation::{NSObject, NSString, NSURL};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::{Rc, Weak};

struct AppData {
    config: Config,
    config_error: Option<String>,
    snapshot: SystemSnapshot,
}

struct AppHandles {
    config_path: PathBuf,
    data: Rc<RefCell<AppData>>,
    runtime: Rc<RefCell<Option<RuntimeHandle>>>,
    status_bar: Rc<RefCell<Option<StatusBarController>>>,
    popover: Rc<RefCell<Option<PopoverController>>>,
    settings: Rc<RefCell<Option<SettingsWindowController>>>,
}

thread_local! {
    static ACTIVE_APP: RefCell<Option<Weak<AppHandles>>> = const { RefCell::new(None) };
}

pub struct AppControllerIvars {
    _handles: Rc<AppHandles>,
}

define_class!(
    // SAFETY: NSObject subclass is main-thread only and does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = AppControllerIvars]
    pub struct AppController;
);

impl AppController {
    /// Initializes config, runtime polling, menu bar item, popover, and lazy Settings controller.
    pub fn start(mtm: MainThreadMarker) -> Retained<Self> {
        let config_path = Config::default_path();
        let (config, mut initial_error) = match Config::load_or_create(&config_path) {
            Ok(cfg) => (cfg, None),
            Err(err) => (Config::default(), Some(err.to_string())),
        };
        if initial_error.is_none() {
            if let Err(err) = sync_launch_agent(&config) {
                initial_error = Some(err);
            }
        }
        let snapshot = SystemSnapshot {
            config_error: initial_error.clone(),
            ..SystemSnapshot::default()
        };

        let handles = Rc::new(AppHandles {
            config_path: config_path.clone(),
            data: Rc::new(RefCell::new(AppData {
                config: config.clone(),
                config_error: initial_error,
                snapshot,
            })),
            runtime: Rc::new(RefCell::new(None)),
            status_bar: Rc::new(RefCell::new(None)),
            popover: Rc::new(RefCell::new(None)),
            settings: Rc::new(RefCell::new(None)),
        });

        let quit: Rc<dyn Fn()> = {
            let handles = Rc::clone(&handles);
            Rc::new(move || {
                let rt = handles.runtime.borrow_mut().take();
                if let Some(runtime) = rt {
                    runtime.shutdown();
                }
                ACTIVE_APP.with(|slot| {
                    *slot.borrow_mut() = None;
                });
                NSApplication::sharedApplication(mtm).terminate(None);
            })
        };

        let open_config: Rc<dyn Fn()> = {
            let handles = Rc::clone(&handles);
            Rc::new(move || open_config_file(&handles))
        };

        let open_settings: Rc<dyn Fn()> = {
            let handles = Rc::clone(&handles);
            Rc::new(move || {
                let (cfg, err) = {
                    let data = handles.data.borrow();
                    (data.config.clone(), data.config_error.clone())
                };
                if let Some(settings) = handles.settings.borrow_mut().as_mut() {
                    settings.show(&cfg, err.as_deref());
                }
            })
        };

        let apply_config = {
            let handles = Rc::clone(&handles);
            Rc::new(move |mut next_cfg: Config| -> Result<(), String> {
                if let Err(err) = next_cfg.validate() {
                    let msg = err.to_string();
                    record_config_error(&handles, msg.clone());
                    return Err(msg);
                }
                if let Err(err) = next_cfg.save_atomic(&handles.config_path) {
                    let msg = err.to_string();
                    record_config_error(&handles, msg.clone());
                    return Err(msg);
                }
                if let Some(runtime) = handles.runtime.borrow().as_ref() {
                    runtime.mark_config_saved();
                    runtime.update_config(next_cfg.clone());
                }
                let launch_err = sync_launch_agent(&next_cfg).err();
                let snap = {
                    let mut data = handles.data.borrow_mut();
                    data.config = next_cfg.clone();
                    data.config_error = launch_err.clone();
                    data.snapshot.config_error = launch_err.clone();
                    data.snapshot.clone()
                };
                if let Some(sb) = handles.status_bar.borrow_mut().as_mut() {
                    sb.update(&snap, &next_cfg);
                }
                if let Some(pop) = handles.popover.borrow_mut().as_mut() {
                    pop.update(&snap, &next_cfg);
                }
                if let Some(settings) = handles.settings.borrow().as_ref() {
                    settings.sync_config(&next_cfg, launch_err.as_deref());
                }
                Ok(())
            })
        };

        let settings_controller = SettingsWindowController::new(
            mtm,
            SettingsCallbacks {
                on_change: {
                    let apply_config = Rc::clone(&apply_config);
                    Rc::new(move |cfg| {
                        let _ = apply_config(cfg);
                    })
                },
                on_open_config: Rc::clone(&open_config),
                on_reset_default: {
                    let apply_config = Rc::clone(&apply_config);
                    let handles = Rc::clone(&handles);
                    Rc::new(move || {
                        let mut default_cfg = Config::default();
                        let _ = default_cfg.validate();
                        if apply_config(default_cfg.clone()).is_ok() {
                            default_cfg
                        } else {
                            handles.data.borrow().config.clone()
                        }
                    })
                },
            },
        );
        *handles.settings.borrow_mut() = Some(settings_controller);

        let popover_controller = PopoverController::new(
            mtm,
            PopoverCallbacks {
                on_tab_change: {
                    let handles = Rc::clone(&handles);
                    Rc::new(move |tab| {
                        if let Some(runtime) = handles.runtime.borrow().as_ref() {
                            runtime.set_popover_tab(tab);
                        }
                    })
                },
                on_open_settings: Rc::clone(&open_settings),
                on_quit: Rc::clone(&quit),
                on_kill_process: {
                    let handles = Rc::clone(&handles);
                    Rc::new(move |entry: ProcessEntry| {
                        confirm_and_kill_process(mtm, &handles, entry);
                    })
                },
            },
        );
        *handles.popover.borrow_mut() = Some(popover_controller);

        let status_bar_controller = StatusBarController::new(
            mtm,
            Rc::new({
                let handles = Rc::clone(&handles);
                let open_settings = Rc::clone(&open_settings);
                let open_config = Rc::clone(&open_config);
                let quit = Rc::clone(&quit);
                move |action| match action {
                    StatusBarAction::TogglePopover(module) => {
                        let anchor = handles
                            .status_bar
                            .borrow()
                            .as_ref()
                            .map(StatusBarController::anchor_rect);
                        let (snap, cfg) = {
                            let data = handles.data.borrow();
                            (data.snapshot.clone(), data.config.clone())
                        };
                        if let (Some((view, rect)), Some(pop)) =
                            (anchor, handles.popover.borrow_mut().as_mut())
                        {
                            pop.toggle(module, &view, rect, &snap, &cfg);
                        }
                    }
                    StatusBarAction::OpenSettings => open_settings(),
                    StatusBarAction::OpenConfigFile => open_config(),
                    StatusBarAction::ReloadConfig => {
                        if let Some(runtime) = handles.runtime.borrow().as_ref() {
                            runtime.trigger_reload();
                        }
                    }
                    StatusBarAction::Quit => quit(),
                }
            }),
        );
        *handles.status_bar.borrow_mut() = Some(status_bar_controller);

        // Draw initial placeholder state immediately before the first snapshot arrives.
        {
            let data = handles.data.borrow();
            if let Some(sb) = handles.status_bar.borrow_mut().as_mut() {
                sb.update(&data.snapshot, &data.config);
            }
        }

        ACTIVE_APP.with(|slot| {
            *slot.borrow_mut() = Some(Rc::downgrade(&handles));
        });

        let runtime = RuntimeHandle::start(config, config_path, |event| {
            ACTIVE_APP.with(|slot| {
                let Some(handles) = slot.borrow().as_ref().and_then(Weak::upgrade) else {
                    return;
                };
                handle_runtime_event(&handles, event);
            });
        });
        *handles.runtime.borrow_mut() = Some(runtime);

        let this = mtm
            .alloc::<Self>()
            .set_ivars(AppControllerIvars { _handles: handles });
        unsafe { msg_send![super(this), init] }
    }
}

fn confirm_and_kill_process(mtm: MainThreadMarker, handles: &AppHandles, entry: ProcessEntry) {
    let mem_str = {
        let b = entry.memory_bytes as f64;
        if b >= 1024.0 * 1024.0 * 1024.0 {
            format!("{:.1} GB", b / (1024.0 * 1024.0 * 1024.0))
        } else {
            format!("{:.0} MB", b / (1024.0 * 1024.0))
        }
    };
    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.setMessageText(&NSString::from_str("Akhiri Proses?"));
    alert.setInformativeText(&NSString::from_str(&format!(
        "{} (PID {}) menggunakan {} RAM.",
        entry.name, entry.pid, mem_str
    )));
    alert.addButtonWithTitle(&NSString::from_str("Akhiri"));
    alert.addButtonWithTitle(&NSString::from_str("Paksa Tutup"));
    alert.addButtonWithTitle(&NSString::from_str("Batal"));

    NSApplication::sharedApplication(mtm).activate();
    let response = alert.runModal();
    let signal = if response == NSAlertFirstButtonReturn {
        KillSignal::Terminate
    } else if response == NSAlertSecondButtonReturn {
        KillSignal::ForceKill
    } else {
        return;
    };

    match kill_user_process(entry.pid, signal) {
        Ok(()) => {
            if let Some(runtime) = handles.runtime.borrow().as_ref() {
                runtime.set_popover_tab(Some(ModuleId::Ram));
            }
        }
        Err(msg) => {
            let err_alert = NSAlert::new(mtm);
            err_alert.setAlertStyle(NSAlertStyle::Informational);
            err_alert.setMessageText(&NSString::from_str("Tidak Dapat Mengakhiri Proses"));
            err_alert.setInformativeText(&NSString::from_str(&msg));
            err_alert.addButtonWithTitle(&NSString::from_str("OK"));
            err_alert.runModal();
        }
    }
}

fn handle_runtime_event(handles: &AppHandles, event: RuntimeEvent) {
    let Some(current_gen) = handles.runtime.borrow().as_ref().map(RuntimeHandle::config_gen) else {
        return;
    };
    match event {
        RuntimeEvent::Snapshot {
            config_gen,
            snapshot: snap,
        } => {
            let is_stale_config = config_gen < current_gen;
            let (snapshot, cfg) = {
                let mut data = handles.data.borrow_mut();
                let mut next = (*snap).clone();
                if is_stale_config || next.config_error.is_none() {
                    next.config_error = data.config_error.clone();
                }
                data.snapshot = next.clone();
                (next, data.config.clone())
            };
            if let Some(sb) = handles.status_bar.borrow_mut().as_mut() {
                sb.update(&snapshot, &cfg);
            }
            if let Some(pop) = handles.popover.borrow_mut().as_mut() {
                pop.update(&snapshot, &cfg);
            }
        }
        RuntimeEvent::ConfigReloaded {
            config_gen,
            config: new_cfg,
        } => {
            if config_gen < current_gen {
                return;
            }
            let launch_err = sync_launch_agent(&new_cfg).err();
            let snap = {
                let mut data = handles.data.borrow_mut();
                data.config = new_cfg.clone();
                data.config_error = launch_err.clone();
                data.snapshot.config_error = launch_err.clone();
                data.snapshot.clone()
            };
            if let Some(settings) = handles.settings.borrow().as_ref() {
                settings.sync_config(&new_cfg, launch_err.as_deref());
            }
            if let Some(sb) = handles.status_bar.borrow_mut().as_mut() {
                sb.update(&snap, &new_cfg);
            }
            if let Some(pop) = handles.popover.borrow_mut().as_mut() {
                pop.update(&snap, &new_cfg);
            }
        }
        RuntimeEvent::ConfigError {
            config_gen,
            message,
        } => {
            if config_gen < current_gen {
                return;
            }
            record_config_error(handles, message);
        }
    }
}

fn record_config_error(handles: &AppHandles, msg: String) {
    let (cfg, snap) = {
        let mut data = handles.data.borrow_mut();
        data.config_error = Some(msg.clone());
        data.snapshot.config_error = Some(msg.clone());
        (data.config.clone(), data.snapshot.clone())
    };
    if let Some(settings) = handles.settings.borrow().as_ref() {
        settings.sync_config(&cfg, Some(&msg));
    }
    if let Some(pop) = handles.popover.borrow_mut().as_mut() {
        pop.update(&snap, &cfg);
    }
}

fn sync_launch_agent(config: &Config) -> Result<(), String> {
    if let (Ok(exe), Some(dir)) = (std::env::current_exe(), default_launch_agents_dir()) {
        sync_launch_agent_plist(config.general.launch_at_login, &exe, &dir)
            .map_err(|err| format!("failed to sync launch agent plist: {err}"))?;
    }
    Ok(())
}

fn open_config_file(handles: &AppHandles) {
    let path = &handles.config_path;
    if !path.exists() {
        if let Err(err) = Config::default().save_atomic(path) {
            record_config_error(handles, err.to_string());
            return;
        }
        if let Some(runtime) = handles.runtime.borrow().as_ref() {
            runtime.mark_config_saved();
        }
    }
    let ns_path = NSString::from_str(&path.to_string_lossy());
    let url = NSURL::fileURLWithPath(&ns_path);
    NSWorkspace::sharedWorkspace().openURL(&url);
}
