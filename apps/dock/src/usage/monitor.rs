//! The menu bar's quota monitor and the short-lived worker process that
//! queries the providers.

use reqwest::blocking::Client;
use std::{
    env,
    io::Read,
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};
use windows::Win32::{
    Foundation::{HANDLE, HWND, LPARAM, WAIT_TIMEOUT, WPARAM},
    System::Threading::WaitForSingleObject,
    UI::WindowsAndMessaging::PostMessageW,
};

use super::{
    Provider, ProviderUsage, Snapshot, State,
    claude::fetch_claude,
    clients::{ActiveClients, active_clients},
    codex::fetch_codex,
    gemini::fetch_gemini,
    opencode::fetch_opencode,
    unavailable_snapshot,
    zai::fetch_zai,
};

const REFRESH_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// Upper bound for one `--usage-worker` run. Providers are queried one after
/// another with a 6 s timeout per request, so a healthy run finishes well
/// inside this. A worker that outlives it is killed, so a hung child can never
/// keep `running` set and stop every later refresh.
const WORKER_DEADLINE_MS: u32 = 60_000;

pub struct Monitor {
    pub(super) current: Arc<Mutex<Snapshot>>,
    pub(super) running: Arc<AtomicBool>,
    pub(super) alive: Arc<AtomicBool>,
    pub(super) last_started: Option<Instant>,
    pub(super) last_active: ActiveClients,
    pub(super) hwnd: isize,
    pub(super) changed_message: u32,
}

impl Monitor {
    pub fn new(hwnd: isize, changed_message: u32) -> Self {
        super::clients::notify_changes_to(hwnd, changed_message);
        Self {
            current: Arc::new(Mutex::new(Snapshot::default())),
            running: Arc::new(AtomicBool::new(false)),
            alive: Arc::new(AtomicBool::new(true)),
            last_started: None,
            last_active: ActiveClients::default(),
            hwnd,
            changed_message,
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        let mut snapshot = self
            .current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        snapshot.providers[Provider::Claude as usize].expire_local(SystemTime::now());
        snapshot.clone()
    }

    pub fn is_refreshing(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn mark_inactive(&mut self) {
        self.last_active = ActiveClients::default();
    }

    pub(super) fn record_active(&mut self, active: ActiveClients) {
        if !active.claude_desktop || !self.last_active.claude_desktop {
            let mut stored = self
                .current
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let claude = &mut stored.providers[Provider::Claude as usize];
            if claude.local_account.is_some() {
                *claude = ProviderUsage::default();
            }
        }
        if active.providers.has(Provider::Gemini)
            && (!self.last_active.providers.has(Provider::Gemini)
                || active.antigravity != self.last_active.antigravity)
        {
            // A stale quota from Gemini CLI cannot stand in for Antigravity
            // (or vice versa) while the newly active client is unavailable.
            self.current
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .providers[Provider::Gemini as usize] = ProviderUsage::default();
        }
        self.last_active = active;
    }

    pub fn refresh(&mut self, force: bool) {
        if self.running.swap(true, Ordering::AcqRel) {
            return;
        }
        let active = active_clients();
        if !active.providers.any() {
            self.running.store(false, Ordering::Release);
            self.mark_inactive();
            return;
        }
        if !force
            && active == self.last_active
            && self
                .last_started
                .is_some_and(|then| then.elapsed() < REFRESH_INTERVAL)
        {
            self.running.store(false, Ordering::Release);
            return;
        }
        self.last_started = Some(Instant::now());
        self.record_active(active);
        let current = Arc::clone(&self.current);
        let running = Arc::clone(&self.running);
        let alive = Arc::clone(&self.alive);
        let hwnd = self.hwnd;
        let message = self.changed_message;
        thread::spawn(move || {
            let fetched = fetch_in_child();
            {
                let mut stored = current
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                for (previous, fetched) in stored.providers.iter_mut().zip(fetched.providers) {
                    merge(previous, fetched);
                }
            }
            running.store(false, Ordering::Release);
            if alive.load(Ordering::Acquire) {
                // SAFETY: The window is owned by the live menu bar; posting is asynchronous.
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as *mut _)), message, WPARAM(0), LPARAM(0));
                }
            }
        });
    }
}

pub fn worker_main() -> anyhow::Result<()> {
    serde_json::to_writer(std::io::stdout().lock(), &fetch_all())?;
    // This one-shot process exits before the Dock's normal log drain runs.
    muelle_shell::log::flush();
    Ok(())
}

pub(super) fn fetch_in_child() -> Snapshot {
    let Ok(executable) = env::current_exe() else {
        return unavailable_snapshot();
    };
    let Ok(mut child) = Command::new(executable)
        .arg("--usage-worker")
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return unavailable_snapshot();
    };
    // Drain stdout on its own thread so a large snapshot can't fill the pipe
    // and block the worker while this thread waits for it to exit.
    let reader = child.stdout.take().map(|mut stdout| {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stdout.read_to_end(&mut bytes);
            bytes
        })
    });
    // SAFETY: `child` owns this process handle throughout the bounded wait.
    let timed_out = unsafe {
        WaitForSingleObject(HANDLE(child.as_raw_handle()), WORKER_DEADLINE_MS) == WAIT_TIMEOUT
    };
    if timed_out {
        muelle_shell::log::line("uso de IA: el proceso auxiliar no terminó en 60 s; se detuvo");
        // Killing closes the pipe, which also ends the reader thread.
        let _ = child.kill();
    }
    let status = child.wait();
    let stdout = reader
        .and_then(|reader| reader.join().ok())
        .unwrap_or_default();
    if timed_out || !status.is_ok_and(|status| status.success()) {
        return unavailable_snapshot();
    }
    serde_json::from_slice(&stdout).unwrap_or_else(|_| unavailable_snapshot())
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
    }
}

pub(super) fn merge(previous: &mut ProviderUsage, fetched: ProviderUsage) {
    if fetched.state == State::Unavailable
        && previous.local_account.is_none()
        && !previous.windows.is_empty()
    {
        previous.state = State::Unavailable;
    } else {
        *previous = fetched;
    }
}

pub(super) fn fetch_all() -> Snapshot {
    let Ok(client) = Client::builder().timeout(Duration::from_secs(6)).build() else {
        return unavailable_snapshot();
    };
    let active = active_clients();
    Snapshot {
        providers: std::array::from_fn(|index| {
            let provider = Provider::ALL[index];
            if !active.providers.has(provider) {
                return ProviderUsage::default();
            }
            match provider {
                Provider::Claude => fetch_claude(&client, active.claude_desktop),
                Provider::Codex => fetch_codex(&client),
                Provider::OpenCode => fetch_opencode(&client),
                Provider::Gemini => fetch_gemini(&client, active.antigravity),
                Provider::Zai => fetch_zai(&client),
            }
        }),
    }
}
