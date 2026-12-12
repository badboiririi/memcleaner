use crate::cleaner::clean_system;
use crate::config::{AutoCleanSettings, Language, friendly_app_name_for_language, tr};
use crate::model::{
    ProcessInstanceKey, SystemCleanOutcome, SystemMemorySnapshot, format_signed_bytes,
};
use crate::monitor::{WindowsMonitor, sample_system};
use crate::update::{self, PreparedUpdate, Release};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::WindowsAndMessaging::PostThreadMessageW;

const SYSTEM_INTERVAL: Duration = Duration::from_secs(4);

#[derive(Deserialize, Serialize)]
pub enum PanelCommand {
    SystemClean,
    ReloadSettings,
    EndProcess(ProcessInstanceKey),
    DismissFeedback,
    InstallUpdate(Release),
}

enum WorkerCommand {
    TraySystemClean(u64),
    Panel(u64, PanelCommand),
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
    pub tray_pid: u32,
    pub system: SystemMemorySnapshot,
    pub system_sample_ok: bool,
    pub cleaning: bool,
    pub manual_cleaning: bool,
    pub updating: bool,
    pub feedback: Option<Feedback>,
    pub clean_pending: bool,
    pub clean_attempt_seq: u64,
    pub refresh_seq: u64,
}

impl RuntimeSnapshot {
    pub fn can_clean(&self) -> bool {
        !self.cleaning && !self.clean_pending && !self.updating
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Feedback {
    english: String,
    chinese: String,
    pub clean_launch_failed: bool,
    #[serde(skip)]
    pub show_in_tray: bool,
}

impl Feedback {
    fn new(english: impl Into<String>, chinese: impl Into<String>) -> Self {
        Self { english: english.into(), chinese: chinese.into(), clean_launch_failed: false, show_in_tray: false }
    }

    pub fn text(&self) -> &str {
        tr(&self.english, &self.chinese)
    }
}

fn update_failed_feedback() -> Feedback {
    Feedback::new("The update did not finish. Try again from Help.", "更新未完成，请从「帮助」重试。")
}

struct SharedState {
    snapshot: RuntimeSnapshot,
    tray_clean_ack: u64,
}

struct SharedStore {
    inner: Mutex<SharedState>,
    update: Mutex<Option<PreparedUpdate>>,
    version: AtomicU64,
    clean_requests: AtomicU64,
    panel_pid: AtomicU32,
    panel_session: AtomicU64,
    wakeup_thread: AtomicU32,
    wakeup_message: AtomicU32,
}

impl SharedStore {
    fn publish(&self, state: &RuntimeSnapshot, tray_clean_ack: u64) {
        if let Ok(mut shared) = self.inner.lock() {
            shared.snapshot = state.clone();
            shared.tray_clean_ack = tray_clean_ack;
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
    stopped: Arc<AtomicBool>,
}

impl RuntimeHandle {
    pub fn version(&self) -> u64 {
        self.shared.version.load(Ordering::Acquire)
    }

    pub fn versioned_snapshot(&self) -> (u64, RuntimeSnapshot) {
        let (version, mut snapshot, tray_clean_ack) = self
            .shared
            .inner
            .lock()
            .map(|guard| {
                (
                    self.shared.version.load(Ordering::Acquire),
                    guard.snapshot.clone(),
                    guard.tray_clean_ack,
                )
            })
            .unwrap_or_else(|poisoned| {
                let guard = poisoned.into_inner();
                (
                    self.shared.version.load(Ordering::Acquire),
                    guard.snapshot.clone(),
                    guard.tray_clean_ack,
                )
            });
        snapshot.clean_pending = tray_clean_ack < self.shared.clean_requests.load(Ordering::Acquire);
        (version, snapshot)
    }

    pub fn set_wakeup(&self, thread_id: u32, message: u32) {
        self.shared.wakeup_message.store(message, Ordering::Relaxed);
        self.shared.wakeup_thread.store(thread_id, Ordering::Release);
    }

    pub fn request_system_clean(&self) {
        if self.stopped.load(Ordering::Acquire) {
            return;
        }
        let request = self.shared.clean_requests.fetch_add(1, Ordering::AcqRel) + 1;
        if self.cmd_tx.send(WorkerCommand::TraySystemClean(request)).is_err() {
            self.shared.clean_requests.fetch_sub(1, Ordering::AcqRel);
        } else {
            self.shared.version.fetch_add(1, Ordering::Release);
        }
    }

    pub fn send_panel(&self, session: u64, command: PanelCommand) {
        if self.shared.panel_session.load(Ordering::Acquire) == session {
            let _ = self.cmd_tx.send(WorkerCommand::Panel(session, command));
        }
    }

    pub fn attach_panel(&self, pid: u32) -> u64 {
        self.shared.panel_pid.store(pid, Ordering::Release);
        self.shared.panel_session.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub fn clear_panel_pid(&self, session: u64) {
        if self.shared.panel_session.load(Ordering::Acquire) == session {
            self.shared.panel_pid.store(0, Ordering::Release);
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
    let system = sample_system();
    let state = RuntimeSnapshot {
        tray_pid: std::process::id(),
        system_sample_ok: system.is_some(),
        system: system.unwrap_or_else(empty_system_snapshot),
        cleaning: false,
        manual_cleaning: false,
        updating: false,
        feedback: None,
        clean_pending: false,
        clean_attempt_seq: 0,
        refresh_seq: 0,
    };
    let shared = Arc::new(SharedStore {
        inner: Mutex::new(SharedState { snapshot: state.clone(), tray_clean_ack: 0 }),
        update: Mutex::new(None),
        version: AtomicU64::new(1),
        clean_requests: AtomicU64::new(0),
        panel_pid: AtomicU32::new(0),
        panel_session: AtomicU64::new(0),
        wakeup_thread: AtomicU32::new(0),
        wakeup_message: AtomicU32::new(0),
    });
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let stopped = Arc::new(AtomicBool::new(false));

    let worker_shared = shared.clone();
    let worker_cmd_tx = cmd_tx.clone();
    let worker_stopped = stopped.clone();
    if thread::Builder::new()
        .name("memfree-monitor".to_string())
        .spawn(move || {
            monitor_loop(state, &worker_shared, worker_cmd_tx, cmd_rx);
            worker_stopped.store(true, Ordering::Release);
        })
        .is_err()
    {
        if let Ok(mut shared) = shared.inner.lock() {
            let mut feedback = Feedback::new("Memory monitor failed to start", "内存监控启动失败");
            feedback.show_in_tray = true;
            shared.snapshot.feedback = Some(feedback);
        }
        stopped.store(true, Ordering::Release);
    }

    RuntimeHandle { shared, cmd_tx, stopped }
}

fn monitor_loop(
    mut state: RuntimeSnapshot,
    shared: &SharedStore,
    cmd_tx: Sender<WorkerCommand>,
    cmd_rx: Receiver<WorkerCommand>,
) {
    let monitor = WindowsMonitor::new(0);
    let mut tray_clean_ack = 0u64;
    let mut last_system = Instant::now();
    let mut auto_settings = AutoCleanSettings::load();
    let mut next_auto_check = Instant::now() + auto_settings.interval();
    let mut prepared_update = None;
    crate::telemetry::report();

    loop {
        let mut changed = false;
        let mut refresh = false;
        let mut clean_request = None;
        let timeout = SYSTEM_INTERVAL.saturating_sub(last_system.elapsed());
        match cmd_rx.recv_timeout(timeout) {
            Ok(WorkerCommand::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Ok(WorkerCommand::TraySystemClean(request_id)) => {
                tray_clean_ack = tray_clean_ack.max(request_id);
                state.clean_attempt_seq += 1;
                if state.can_clean() {
                    clean_request = Some(CleanRequest::Manual);
                }
                changed = true;
            }
            Ok(WorkerCommand::Panel(session, command)) => {
                if session == shared.panel_session.load(Ordering::Acquire) {
                    match command {
                        PanelCommand::DismissFeedback => {
                            changed = state.feedback.take().is_some();
                        }
                        PanelCommand::ReloadSettings => {
                            crate::telemetry::report();
                            let settings = AutoCleanSettings::load();
                            if settings != auto_settings {
                                auto_settings = settings;
                                next_auto_check = Instant::now() + settings.interval();
                            }
                            if Language::reload() {
                                changed = true;
                            }
                        }
                        PanelCommand::InstallUpdate(release) if !state.updating => {
                            let update_tx = cmd_tx.clone();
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
                        PanelCommand::SystemClean => {
                            state.clean_attempt_seq += 1;
                            if state.can_clean() {
                                clean_request = Some(CleanRequest::Manual);
                            } else {
                                changed = true;
                            }
                        }
                        PanelCommand::EndProcess(key) if !state.cleaning => {
                            let protected_pid = shared.panel_pid.load(Ordering::Acquire);
                            state.feedback = Some(match monitor.end_process(key, protected_pid) {
                                Ok(raw_path) => Feedback::new(
                                    format!(
                                        "Ended {} (PID {})",
                                        friendly_app_name_for_language(&raw_path, Language::English),
                                        key.pid
                                    ),
                                    format!(
                                        "已结束 {}（PID {}）",
                                        friendly_app_name_for_language(&raw_path, Language::Chinese),
                                        key.pid
                                    ),
                                ),
                                Err((english, chinese)) => Feedback::new(english, chinese),
                            });
                            state.refresh_seq += 1;
                            refresh = true;
                        }
                        PanelCommand::EndProcess(_) | PanelCommand::InstallUpdate(_) => {}
                    }
                }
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
            Ok(WorkerCommand::CleanFinished(outcome, available_change)) => {
                state.feedback = Some(clean_feedback(outcome, available_change, !state.manual_cleaning));
                state.cleaning = false;
                state.manual_cleaning = false;
                state.refresh_seq += 1;
                next_auto_check = Instant::now() + auto_settings.interval();
                refresh = true;
            }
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
            state.system_sample_ok = match sample_system() {
                Some(system) => {
                    state.system = system;
                    true
                }
                None => false,
            };
            last_system = Instant::now();
            if auto_settings.enabled && state.can_clean()
                && clean_request.is_none() && last_system >= next_auto_check
            {
                next_auto_check = last_system + auto_settings.interval();
                if state.system_sample_ok
                    && u32::from(state.system.physical_used_pct()) >= auto_settings.threshold
                {
                    clean_request = Some(CleanRequest::Automatic);
                }
            }
            changed = true;
        }

        if let Some(request) = clean_request {
            debug_assert!(state.can_clean());
            let clean_tx = cmd_tx.clone();
            state.cleaning = thread::Builder::new().name("memfree-cleaner".into()).spawn(move || {
                let before = sample_system();
                let outcome = clean_system();
                let available_change = before.zip(sample_system()).map(|(before, after)| {
                    (after.physical_available_bytes as i64).saturating_sub(before.physical_available_bytes as i64)
                });
                let _ = clean_tx.send(WorkerCommand::CleanFinished(outcome, available_change));
            }).is_ok();
            state.manual_cleaning = state.cleaning && request == CleanRequest::Manual;
            state.feedback = (!state.cleaning).then(|| {
                clean_feedback(SystemCleanOutcome::LaunchFailed, None, request == CleanRequest::Automatic)
            });
            changed = true;
        }

        if changed {
            shared.publish(&state, tray_clean_ack);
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
    result.show_in_tray = true;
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
