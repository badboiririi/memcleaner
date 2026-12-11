use crate::cleaner::launch_system_clean;
use crate::config::{AutoCleanSettings, Language, tr};
use crate::model::{
    DashboardSnapshot, ProcessInstanceKey, SystemCleanOutcome, SystemMemorySnapshot,
    format_signed_bytes,
};
use crate::monitor::{WindowsMonitor, sample_physical_available_bytes};
use crate::update::{self, PreparedUpdate, Release};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::WindowsAndMessaging::PostThreadMessageW;

const SYSTEM_INTERVAL: Duration = Duration::from_secs(4);
const PROCESS_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Deserialize, Serialize)]
pub enum PanelCommand {
    SystemClean,
    ReloadSettings,
    EndProcess(ProcessInstanceKey),
    DismissFeedback,
    InstallUpdate(Release),
}

enum WorkerCommand {
    RefreshNow,
    Panel(PanelCommand),
    CleanFinished(SystemCleanOutcome, Option<i64>),
    UpdatePrepared(std::io::Result<PreparedUpdate>),
    UpdateStartFailed,
    Shutdown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CleanRequest {
    Manual,
    Automatic,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct RuntimeSnapshot {
    pub dashboard: DashboardSnapshot,
    pub cleaning: bool,
    pub manual_cleaning: bool,
    pub updating: bool,
    pub feedback: Option<Feedback>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Feedback {
    english: String,
    chinese: String,
    pub clean_launch_failed: bool,
}

impl Feedback {
    fn new(english: impl Into<String>, chinese: impl Into<String>) -> Self {
        Self { english: english.into(), chinese: chinese.into(), clean_launch_failed: false }
    }

    pub fn text(&self) -> &str {
        tr(&self.english, &self.chinese)
    }
}

fn update_failed_feedback() -> Feedback {
    Feedback::new("The update did not finish. Try again from Help.", "更新未完成，请从「帮助」重试。")
}

struct SharedStore {
    inner: Mutex<RuntimeSnapshot>,
    update: Mutex<Option<PreparedUpdate>>,
    version: AtomicU64,
    wakeup_thread: AtomicU32,
    wakeup_message: AtomicU32,
}

impl SharedStore {
    fn publish(&self, state: &RuntimeSnapshot) {
        if let Ok(mut snapshot) = self.inner.lock() {
            *snapshot = state.clone();
            self.version.fetch_add(1, Ordering::Release);
        }
        let thread_id = self.wakeup_thread.load(Ordering::Acquire);
        let message = self.wakeup_message.load(Ordering::Relaxed);
        if thread_id != 0 && message != 0 {
            unsafe { PostThreadMessageW(thread_id, message, 0, 0) };
        }
    }
}

#[derive(Clone)]
pub struct RuntimeHandle {
    shared: Arc<SharedStore>,
    cmd_tx: Sender<WorkerCommand>,
    panel_pid: Arc<AtomicU32>,
    stopped: Arc<AtomicBool>,
}

impl RuntimeHandle {
    pub fn version(&self) -> u64 {
        self.shared.version.load(Ordering::Acquire)
    }

    pub fn versioned_snapshot(&self) -> (u64, RuntimeSnapshot) {
        self.shared
            .inner
            .lock()
            .map(|guard| (self.shared.version.load(Ordering::Acquire), guard.clone()))
            .unwrap_or_else(|poisoned| {
                (
                    self.shared.version.load(Ordering::Acquire),
                    poisoned.into_inner().clone(),
                )
            })
    }

    pub fn set_wakeup(&self, thread_id: u32, message: u32) {
        self.shared.wakeup_message.store(message, Ordering::Relaxed);
        self.shared.wakeup_thread.store(thread_id, Ordering::Release);
    }

    pub fn send(&self, command: PanelCommand) {
        let _ = self.cmd_tx.send(WorkerCommand::Panel(command));
    }

    pub fn set_panel_pid(&self, pid: u32) {
        self.panel_pid.store(pid, Ordering::Relaxed);
        if pid != 0 {
            let _ = self.cmd_tx.send(WorkerCommand::RefreshNow);
        }
    }

    pub fn take_update(&self) -> Option<PreparedUpdate> {
        self.shared.update.lock().ok().and_then(|mut update| update.take())
    }

    pub fn update_failed(&self) {
        let _ = self.cmd_tx.send(WorkerCommand::UpdateStartFailed);
    }

    pub fn shutdown_and_wait(&self) {
        let _ = self.cmd_tx.send(WorkerCommand::Shutdown);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !self.stopped.load(Ordering::Acquire) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(25));
        }
    }
}

pub fn spawn_runtime() -> RuntimeHandle {
    let system = WindowsMonitor::new().sample_system().ok();
    let state = RuntimeSnapshot {
        dashboard: DashboardSnapshot {
            system_sample_ok: system.is_some(),
            system: system.unwrap_or_else(empty_system_snapshot),
            processes: Arc::from([]),
            process_sample_ok: true,
        },
        cleaning: false,
        manual_cleaning: false,
        updating: false,
        feedback: None,
    };
    let shared = Arc::new(SharedStore {
        inner: Mutex::new(state.clone()),
        update: Mutex::new(None),
        version: AtomicU64::new(1),
        wakeup_thread: AtomicU32::new(0),
        wakeup_message: AtomicU32::new(0),
    });
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let panel_pid = Arc::new(AtomicU32::new(0));
    let stopped = Arc::new(AtomicBool::new(false));

    let worker_shared = shared.clone();
    let worker_cmd_tx = cmd_tx.clone();
    let worker_panel_pid = panel_pid.clone();
    let worker_stopped = stopped.clone();
    if thread::Builder::new()
        .name("memfree-monitor".to_string())
        .spawn(move || {
            monitor_loop(state, &worker_shared, worker_cmd_tx, cmd_rx, &worker_panel_pid);
            worker_stopped.store(true, Ordering::Release);
        })
        .is_err()
    {
        if let Ok(mut state) = shared.inner.lock() {
            state.feedback = Some(Feedback::new("Memory monitor failed to start", "内存监控启动失败"));
        }
        stopped.store(true, Ordering::Release);
    }

    RuntimeHandle { shared, cmd_tx, panel_pid, stopped }
}

fn monitor_loop(
    mut state: RuntimeSnapshot,
    shared: &SharedStore,
    cmd_tx: Sender<WorkerCommand>,
    cmd_rx: Receiver<WorkerCommand>,
    panel_pid: &AtomicU32,
) {
    let (clean_tx, clean_rx) = mpsc::channel();
    let update_tx = cmd_tx.clone();

    thread::Builder::new()
        .name("memfree-cleaner".to_string())
        .spawn(move || {
            while let Ok(()) = clean_rx.recv() {
                let before = sample_physical_available_bytes();
                let outcome = launch_system_clean();
                let available_change = before
                    .zip(sample_physical_available_bytes())
                    .map(|(a, b)| (b as i64).saturating_sub(a as i64));
                if cmd_tx
                    .send(WorkerCommand::CleanFinished(outcome, available_change))
                    .is_err()
                {
                    break;
                }
            }
        })
        .ok();

    let mut monitor = WindowsMonitor::new();
    let mut last_system = Instant::now();
    let mut last_processes = Instant::now();
    let mut auto_settings = AutoCleanSettings::load();
    let mut next_auto_check = Instant::now() + auto_settings.interval();
    let mut prepared_update = None;
    crate::telemetry::report();

    loop {
        let mut changed = false;
        let mut refresh = false;
        let mut clean_request = None;
        let system_wait = SYSTEM_INTERVAL.saturating_sub(last_system.elapsed());
        let timeout = if !state.cleaning && panel_pid.load(Ordering::Relaxed) != 0 {
            system_wait.min(PROCESS_INTERVAL.saturating_sub(last_processes.elapsed()))
        } else {
            system_wait
        };
        match cmd_rx.recv_timeout(timeout) {
            Ok(WorkerCommand::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Ok(WorkerCommand::RefreshNow) => refresh = true,
            Ok(WorkerCommand::Panel(PanelCommand::DismissFeedback)) => {
                changed = state.feedback.take().is_some();
            }
            Ok(WorkerCommand::Panel(PanelCommand::ReloadSettings)) => {
                crate::telemetry::report();
                let settings = AutoCleanSettings::load();
                if settings != auto_settings {
                    auto_settings = settings;
                    next_auto_check = Instant::now() + settings.interval();
                }
                if Language::reload() {
                    monitor.clear_process_cache();
                    refresh = true;
                }
            }
            Ok(WorkerCommand::Panel(PanelCommand::InstallUpdate(release))) if !state.updating => {
                let update_tx = update_tx.clone();
                state.updating = thread::Builder::new().name("memcleaner-update".into()).spawn(move || {
                    let _ = update_tx.send(WorkerCommand::UpdatePrepared(update::prepare(release)));
                }).is_ok();
                state.feedback = Some(if state.updating {
                    Feedback::new("Downloading update…", "正在下载更新…")
                } else {
                    update_failed_feedback()
                });
                changed = true;
            }
            Ok(WorkerCommand::UpdatePrepared(Ok(update))) => {
                prepared_update = Some(update);
                if state.cleaning {
                    state.feedback = Some(Feedback::new("The update will restart after cleanup.", "清理完成后将自动更新。"));
                    changed = true;
                }
            }
            Ok(WorkerCommand::UpdatePrepared(Err(_)) | WorkerCommand::UpdateStartFailed) => {
                state.updating = false;
                state.feedback = Some(update_failed_feedback());
                changed = true;
            }
            Ok(WorkerCommand::Panel(PanelCommand::SystemClean)) if !state.cleaning && !state.updating => {
                clean_request = Some(CleanRequest::Manual);
            }
            Ok(WorkerCommand::CleanFinished(outcome, available_change)) => {
                state.feedback = Some(clean_feedback(outcome, available_change, !state.manual_cleaning));
                state.cleaning = false;
                state.manual_cleaning = false;
                next_auto_check = Instant::now() + auto_settings.interval();
                shared.publish(&state);
                refresh = true;
            }
            Ok(WorkerCommand::Panel(PanelCommand::EndProcess(key)))
                if !state.cleaning && key.pid != panel_pid.load(Ordering::Relaxed) =>
            {
                let name = state.dashboard.processes.iter()
                    .find(|process| process.key == key)
                    .map(|process| process.name.as_str());
                state.feedback = Some(match monitor.end_process(key) {
                    Ok(()) => Feedback::new(
                        format!("Ended {} (PID {})", name.unwrap_or("selected process"), key.pid),
                        format!("已结束 {}（PID {}）", name.unwrap_or("所选进程"), key.pid),
                    ),
                    Err((english, chinese)) => Feedback::new(english, chinese),
                });
                refresh = true;
            }
            Ok(WorkerCommand::Panel(PanelCommand::SystemClean | PanelCommand::EndProcess(_) | PanelCommand::InstallUpdate(_))) => {}
        }

        if !state.cleaning && let Some(update) = prepared_update.take() {
            if let Ok(mut ready) = shared.update.lock() {
                *ready = Some(update);
                state.feedback = Some(Feedback::new("Installing update and restarting…", "正在安装更新，即将重启…"));
            } else {
                state.updating = false;
                state.feedback = Some(update_failed_feedback());
            }
            changed = true;
        }

        if refresh || last_system.elapsed() >= SYSTEM_INTERVAL {
            state.dashboard.system_sample_ok = match monitor.sample_system() {
                Ok(system) => {
                    state.dashboard.system = system;
                    true
                }
                Err(_) => false,
            };
            last_system = Instant::now();
            if auto_settings.enabled && !state.cleaning && !state.updating
                && clean_request.is_none() && last_system >= next_auto_check
            {
                next_auto_check = last_system + auto_settings.interval();
                if state.dashboard.system_sample_ok
                    && u32::from(state.dashboard.system.physical_used_pct()) >= auto_settings.threshold
                {
                    clean_request = Some(CleanRequest::Automatic);
                }
            }
            changed = true;
        }

        if let Some(request) = clean_request {
            debug_assert!(!state.cleaning);
            state.cleaning = clean_tx.send(()).is_ok();
            state.manual_cleaning = state.cleaning && request == CleanRequest::Manual;
            state.feedback = (!state.cleaning).then(|| clean_feedback(SystemCleanOutcome::LaunchFailed, None, false));
            changed = true;
        }

        let open_panel_pid = panel_pid.load(Ordering::Relaxed);
        if !state.cleaning && open_panel_pid != 0 && (refresh || last_processes.elapsed() >= PROCESS_INTERVAL) {
            match monitor.sample_processes() {
                Ok(mut processes) => {
                    if let Some(panel) = processes.iter_mut().find(|process| process.key.pid == open_panel_pid) {
                        panel.can_end = false;
                    }
                    state.dashboard.processes = processes.into();
                    state.dashboard.process_sample_ok = true;
                }
                Err(_) => {
                    state.dashboard.processes = Arc::from([]);
                    state.dashboard.process_sample_ok = false;
                }
            }
            last_processes = Instant::now();
            changed = true;
        }

        if changed {
            shared.publish(&state);
        }
    }
}

fn clean_feedback(outcome: SystemCleanOutcome, available_change: Option<i64>, automatic: bool) -> Feedback {
    let (english, chinese) = match outcome {
        SystemCleanOutcome::Completed => ("Cleanup complete", "清理完成"),
        SystemCleanOutcome::Partial => ("Partial cleanup", "部分清理完成"),
        SystemCleanOutcome::LaunchFailed => ("Could not start cleanup", "无法启动系统清理"),
        SystemCleanOutcome::MissingPrivilege => ("Cleanup requires privileges", "系统清理所需权限不可用"),
        SystemCleanOutcome::StillRunning => ("Cleanup is already running", "上一次系统清理仍在执行"),
        SystemCleanOutcome::Failed => ("Cleanup failed", "系统清理失败"),
    };
    let mut result = Feedback::new(english, chinese);
    result.clean_launch_failed = outcome == SystemCleanOutcome::LaunchFailed;
    if let Some(change) = available_change.filter(|_| matches!(outcome, SystemCleanOutcome::Completed | SystemCleanOutcome::Partial)) {
        let delta = format_signed_bytes(change);
        result.english = format!("{english} · Available {delta}");
        result.chinese = format!("{chinese} · 整机可用 {delta}");
    }
    if automatic {
        result.english.insert_str(0, "Auto · ");
        result.chinese.insert_str(0, "自动清理 · ");
    }
    result
}

fn empty_system_snapshot() -> SystemMemorySnapshot {
    SystemMemorySnapshot {
        physical_total_bytes: 0,
        physical_available_bytes: 0,
    }
}
