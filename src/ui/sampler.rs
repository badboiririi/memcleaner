use crate::model::ProcessSnapshot;
use crate::monitor::WindowsMonitor;
use std::cell::RefCell;
use std::io;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

const PROCESS_INTERVAL: Duration = Duration::from_secs(3);
pub(super) const PROCESSES_READY: u32 = WM_APP + 6;

pub(super) struct ProcessSample {
    pub(super) processes: Vec<ProcessSnapshot>,
    pub(super) ok: bool,
}

struct SamplerState {
    window: usize,
    paused: bool,
    refresh_needed: bool,
    clear_cache: bool,
    epoch: u64,
    shutdown: bool,
    pending: Option<ProcessSample>,
}

pub(super) struct ProcessSampler {
    shared: Arc<(Mutex<SamplerState>, Condvar)>,
    worker: RefCell<Option<JoinHandle<()>>>,
}

impl ProcessSampler {
    pub(super) fn start(tray_pid: u32, paused: bool) -> io::Result<Self> {
        if tray_pid == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "panel tray pid unavailable"));
        }
        let shared = Arc::new((
            Mutex::new(SamplerState {
                window: 0,
                paused,
                refresh_needed: true,
                clear_cache: false,
                epoch: 0,
                shutdown: false,
                pending: None,
            }),
            Condvar::new(),
        ));
        let worker_state = shared.clone();
        let handle = thread::Builder::new()
            .name("memfree-panel-sampler".into())
            .spawn(move || sampler_loop(worker_state, tray_pid))?;
        Ok(Self { shared, worker: RefCell::new(Some(handle)) })
    }

    pub(super) fn pause(&self) {
        let (lock, wakeup) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            state.paused = true;
            state.epoch = state.epoch.wrapping_add(1);
            state.pending = None;
            wakeup.notify_one();
        }
    }

    pub(super) fn resume(&self) {
        let (lock, wakeup) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            state.paused = false;
            state.refresh_needed = true;
            state.epoch = state.epoch.wrapping_add(1);
            state.pending = None;
            wakeup.notify_one();
        }
    }

    pub(super) fn request_refresh(&self) {
        let (lock, wakeup) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            state.refresh_needed = true;
            state.epoch = state.epoch.wrapping_add(1);
            state.pending = None;
            wakeup.notify_one();
        }
    }

    pub(super) fn invalidate_language(&self) {
        let (lock, wakeup) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            state.clear_cache = true;
            state.refresh_needed = true;
            state.epoch = state.epoch.wrapping_add(1);
            state.pending = None;
            wakeup.notify_one();
        }
    }

    pub(super) fn take_pending(&self, hwnd: HWND) -> Option<ProcessSample> {
        let (lock, _) = &*self.shared;
        let mut state = lock.lock().ok()?;
        debug_assert!(state.window == 0 || state.window == hwnd as usize);
        state.window = hwnd as usize;
        state.pending.take()
    }

    pub(super) fn signal_shutdown(&self) {
        let (lock, wakeup) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            state.shutdown = true;
            state.pending = None;
            wakeup.notify_one();
        }
    }

    pub(super) fn take_worker(&self) -> Option<JoinHandle<()>> {
        self.worker.borrow_mut().take()
    }
}

impl Drop for ProcessSampler {
    fn drop(&mut self) {
        self.signal_shutdown();
    }
}

fn sampler_loop(shared: Arc<(Mutex<SamplerState>, Condvar)>, tray_pid: u32) {
    let mut monitor = WindowsMonitor::new(tray_pid);
    let mut next_sample: Option<Instant> = None;
    let (lock, wakeup) = &*shared;

    loop {
        let (scan_epoch, clear_cache) = {
            let Ok(mut state) = lock.lock() else { break };
            loop {
                if state.shutdown {
                    return;
                }
                if state.paused {
                    next_sample = None;
                    let Ok(guard) = wakeup.wait(state) else { return };
                    state = guard;
                    continue;
                }
                if state.refresh_needed {
                    state.refresh_needed = false;
                    let clear = std::mem::take(&mut state.clear_cache);
                    break (state.epoch, clear);
                }
                let Some(deadline) = next_sample else {
                    let clear = std::mem::take(&mut state.clear_cache);
                    break (state.epoch, clear);
                };
                let now = Instant::now();
                if now >= deadline {
                    let clear = std::mem::take(&mut state.clear_cache);
                    break (state.epoch, clear);
                }
                let Ok((guard, _)) = wakeup.wait_timeout(state, deadline - now) else { return };
                state = guard;
            }
        };

        if clear_cache {
            monitor.clear_process_cache();
        }

        let sample = match monitor.sample_processes() {
            Ok(processes) => ProcessSample { processes, ok: true },
            Err(_) => ProcessSample { processes: Vec::new(), ok: false },
        };

        let window = {
            let Ok(mut state) = lock.lock() else { break };
            if state.shutdown {
                return;
            }
            if state.paused || state.epoch != scan_epoch {
                continue;
            }
            next_sample = Some(Instant::now() + PROCESS_INTERVAL);
            if state.pending.replace(sample).is_some() {
                continue;
            }
            state.window
        };

        if window != 0 && unsafe { PostMessageW(window as HWND, PROCESSES_READY, 0, 0) } == 0 {
            break;
        }
    }
}
