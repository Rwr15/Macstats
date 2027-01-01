pub mod launch_agent;

pub use launch_agent::{default_launch_agents_dir, sync_launch_agent_plist};

use crate::collectors::CollectorBundle;
use crate::config::{Config, ConfigWatcher, ReloadOutcome};
use crate::model::{ModuleId, SystemSnapshot};
use dispatch2::DispatchQueue;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const CONFIG_POLL_INTERVAL: Duration = Duration::from_secs(2);

fn module_index(id: ModuleId) -> usize {
    match id {
        ModuleId::Cpu => 0,
        ModuleId::Gpu => 1,
        ModuleId::Ram => 2,
        ModuleId::Disk => 3,
        ModuleId::Battery => 4,
    }
}

fn effective_interval(id: ModuleId, config: &Config, active_tab: Option<ModuleId>) -> Duration {
    let base_secs = config
        .modules
        .get(&id)
        .and_then(|m| m.refresh_interval_secs)
        .unwrap_or(config.general.refresh_interval_secs)
        .max(1);
    let secs = if active_tab == Some(id) {
        base_secs.min(config.general.popover_refresh_secs.max(1))
    } else {
        base_secs
    };
    Duration::from_secs(secs)
}

fn should_include_processes(module: ModuleId, active_tab: Option<ModuleId>) -> bool {
    matches!(
        (active_tab, module),
        (Some(ModuleId::Cpu), ModuleId::Cpu) | (Some(ModuleId::Ram), ModuleId::Ram)
    )
}

/// Tracks next-due sampling timestamps for each hardware module.
#[derive(Debug, Clone)]
pub struct SchedulerState {
    next_due: [Instant; 5],
}

impl SchedulerState {
    /// Creates a scheduler with all modules due immediately at `now`.
    pub fn new(now: Instant) -> Self {
        Self { next_due: [now; 5] }
    }

    /// Returns enabled modules due at `now` and the wait duration until the next due module.
    pub fn next_due_modules(
        &mut self,
        now: Instant,
        config: &Config,
        active_tab: Option<ModuleId>,
    ) -> (Vec<ModuleId>, Duration) {
        let mut due = Vec::new();
        let mut min_wait: Option<Duration> = None;

        for id in ModuleId::ALL {
            let enabled = config.modules.get(&id).is_some_and(|m| m.enabled);
            if !enabled {
                continue;
            }

            let idx = module_index(id);
            let interval = effective_interval(id, config, active_tab);
            if self.next_due[idx] <= now {
                due.push(id);
                self.next_due[idx] = now + interval;
            } else {
                self.next_due[idx] = self.next_due[idx].min(now + interval);
            }

            let wait = self.next_due[idx].saturating_duration_since(now);
            min_wait = Some(min_wait.map_or(wait, |cur| cur.min(wait)));
        }

        let fallback = Duration::from_secs(config.general.refresh_interval_secs.max(1));
        (due, min_wait.unwrap_or(fallback))
    }

    /// Marks every module due immediately at `now`.
    pub fn reset_all(&mut self, now: Instant) {
        self.next_due = [now; 5];
    }

    fn mark_due(&mut self, id: ModuleId, now: Instant) {
        self.next_due[module_index(id)] = now;
    }
}

/// Events pushed from the background runtime thread to the macOS main queue.
#[derive(Debug, Clone)]
pub enum RuntimeEvent {
    Snapshot {
        config_gen: u64,
        snapshot: Arc<SystemSnapshot>,
    },
    ConfigReloaded {
        config_gen: u64,
        config: Config,
    },
    ConfigError {
        config_gen: u64,
        message: String,
    },
}

enum Command {
    SetPopoverTab(Option<ModuleId>),
    UpdateConfig(Config, u64),
    MarkConfigSaved,
    TriggerReload,
    Shutdown,
}

/// Handle controlling the background polling and config-reload thread.
pub struct RuntimeHandle {
    tx: mpsc::Sender<Command>,
    config_gen: Arc<AtomicU64>,
    join: Option<JoinHandle<()>>,
}

impl RuntimeHandle {
    /// Spawns the background runtime thread and dispatches events on the macOS main queue.
    pub fn start(
        initial_config: Config,
        config_path: PathBuf,
        on_event: impl Fn(RuntimeEvent) + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let config_gen = Arc::new(AtomicU64::new(0));
        let callback = Arc::new(Mutex::new(on_event));

        let join = thread::Builder::new()
            .name("macstats-runtime".to_string())
            .spawn(move || run_loop(initial_config, config_path, rx, callback))
            .expect("spawn macstats runtime thread");

        Self {
            tx,
            config_gen,
            join: Some(join),
        }
    }

    /// Returns the monotonic local-save config generation counter.
    pub fn config_gen(&self) -> u64 {
        self.config_gen.load(Ordering::Acquire)
    }

    /// Updates the currently open popover tab (or `None` when closed).
    pub fn set_popover_tab(&self, tab: Option<ModuleId>) {
        let _ = self.tx.send(Command::SetPopoverTab(tab));
    }

    /// Replaces the in-memory config and reschedules all enabled modules immediately.
    pub fn update_config(&self, config: Config) {
        let next_gen = self.config_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = self.tx.send(Command::UpdateConfig(config, next_gen));
    }

    /// Records the current config file metadata so self-saves do not trigger a reload.
    pub fn mark_config_saved(&self) {
        let _ = self.tx.send(Command::MarkConfigSaved);
    }

    /// Wakes the runtime thread to check for external config file changes immediately.
    pub fn trigger_reload(&self) {
        let _ = self.tx.send(Command::TriggerReload);
    }

    /// Stops the background thread and waits for it to exit cleanly.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        let _ = self.tx.send(Command::Shutdown);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for RuntimeHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn dispatch_event<F>(callback: &Arc<Mutex<F>>, event: RuntimeEvent)
where
    F: Fn(RuntimeEvent) + Send + 'static,
{
    let callback = Arc::clone(callback);
    DispatchQueue::main().exec_async(move || {
        if let Ok(handler) = callback.lock() {
            handler(event);
        }
    });
}

fn apply_command(
    cmd: Command,
    config: &mut Config,
    config_gen: &mut u64,
    watcher: &mut ConfigWatcher,
    scheduler: &mut SchedulerState,
    active_tab: &mut Option<ModuleId>,
    last_config_error: &mut Option<String>,
) -> bool {
    match cmd {
        Command::SetPopoverTab(tab) => {
            if *active_tab != tab {
                *active_tab = tab;
                if let Some(id) = tab {
                    scheduler.mark_due(id, Instant::now());
                }
            }
        }
        Command::UpdateConfig(new_config, new_gen) => {
            *config_gen = (*config_gen).max(new_gen);
            *config = new_config;
            *last_config_error = None;
            scheduler.reset_all(Instant::now());
        }
        Command::MarkConfigSaved => watcher.mark_saved(),
        Command::TriggerReload => {}
        Command::Shutdown => return false,
    }
    true
}

fn drain_commands(
    rx: &mpsc::Receiver<Command>,
    config: &mut Config,
    config_gen: &mut u64,
    watcher: &mut ConfigWatcher,
    scheduler: &mut SchedulerState,
    active_tab: &mut Option<ModuleId>,
    last_config_error: &mut Option<String>,
) -> bool {
    loop {
        match rx.try_recv() {
            Ok(next_cmd) => {
                if !apply_command(
                    next_cmd,
                    config,
                    config_gen,
                    watcher,
                    scheduler,
                    active_tab,
                    last_config_error,
                ) {
                    return false;
                }
            }
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => return false,
        }
    }
}

fn run_loop<F>(
    mut config: Config,
    config_path: PathBuf,
    rx: mpsc::Receiver<Command>,
    callback: Arc<Mutex<F>>,
) where
    F: Fn(RuntimeEvent) + Send + 'static,
{
    let mut watcher = ConfigWatcher::new(config_path);
    let mut bundle = CollectorBundle::new();
    let mut scheduler = SchedulerState::new(Instant::now());
    let mut active_tab: Option<ModuleId> = None;
    let mut last_config_error: Option<String> = None;
    let mut config_gen: u64 = 0;

    loop {
        let now = Instant::now();
        let (due, wait) = scheduler.next_due_modules(now, &config, active_tab);

        if !due.is_empty() {
            for &id in &due {
                bundle.sample_module(id, should_include_processes(id, active_tab));
            }
            let mut snapshot = bundle.snapshot();
            snapshot.config_error = last_config_error.clone();
            dispatch_event(
                &callback,
                RuntimeEvent::Snapshot {
                    config_gen,
                    snapshot: Arc::new(snapshot),
                },
            );
        }

        let sleep_dur = wait.saturating_sub(now.elapsed()).min(CONFIG_POLL_INTERVAL);
        let first_cmd = match rx.recv_timeout(sleep_dur) {
            Ok(cmd) => Some(cmd),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if let Some(cmd) = first_cmd {
            if !apply_command(
                cmd,
                &mut config,
                &mut config_gen,
                &mut watcher,
                &mut scheduler,
                &mut active_tab,
                &mut last_config_error,
            ) {
                break;
            }
        }
        // Drain queued commands on both wakeups and timeouts so MarkConfigSaved/UpdateConfig
        // always take effect before polling the config file.
        if !drain_commands(
            &rx,
            &mut config,
            &mut config_gen,
            &mut watcher,
            &mut scheduler,
            &mut active_tab,
            &mut last_config_error,
        ) {
            break;
        }

        match watcher.poll_reload() {
            ReloadOutcome::Unchanged => {}
            ReloadOutcome::Reloaded(new_config) => {
                config = new_config.clone();
                last_config_error = None;
                scheduler.reset_all(Instant::now());
                dispatch_event(
                    &callback,
                    RuntimeEvent::ConfigReloaded {
                        config_gen,
                        config: new_config,
                    },
                );
            }
            ReloadOutcome::Error(msg) => {
                last_config_error = Some(msg.clone());
                dispatch_event(
                    &callback,
                    RuntimeEvent::ConfigError {
                        config_gen,
                        message: msg,
                    },
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheduler_accelerates_only_active_popover_tab() {
        let mut config = Config::default();
        config.general.refresh_interval_secs = 2;
        config.general.popover_refresh_secs = 1;

        let t0 = Instant::now();
        let mut scheduler = SchedulerState::new(t0);

        let (initial_due, initial_wait) =
            scheduler.next_due_modules(t0, &config, Some(ModuleId::Cpu));
        assert_eq!(initial_due, ModuleId::ALL.to_vec());
        assert_eq!(initial_wait, Duration::from_secs(1));

        let t1 = t0 + Duration::from_secs(1);
        let (second_due, second_wait) =
            scheduler.next_due_modules(t1, &config, Some(ModuleId::Cpu));
        assert_eq!(second_due, vec![ModuleId::Cpu]);
        assert_eq!(second_wait, Duration::from_secs(1));

        let t2 = t0 + Duration::from_secs(2);
        let (third_due, third_wait) = scheduler.next_due_modules(t2, &config, Some(ModuleId::Cpu));
        assert_eq!(third_due, ModuleId::ALL.to_vec());
        assert_eq!(third_wait, Duration::from_secs(1));
    }

    #[test]
    fn scheduler_stops_process_polling_when_popover_closes() {
        for id in ModuleId::ALL {
            assert!(!should_include_processes(id, None));
            assert!(!should_include_processes(id, Some(ModuleId::Gpu)));
            assert!(!should_include_processes(id, Some(ModuleId::Disk)));
            assert!(!should_include_processes(id, Some(ModuleId::Battery)));
        }

        let cpu_flags: Vec<ModuleId> = ModuleId::ALL
            .into_iter()
            .filter(|&id| should_include_processes(id, Some(ModuleId::Cpu)))
            .collect();
        assert_eq!(cpu_flags, vec![ModuleId::Cpu]);

        let ram_flags: Vec<ModuleId> = ModuleId::ALL
            .into_iter()
            .filter(|&id| should_include_processes(id, Some(ModuleId::Ram)))
            .collect();
        assert_eq!(ram_flags, vec![ModuleId::Ram]);
    }
}
