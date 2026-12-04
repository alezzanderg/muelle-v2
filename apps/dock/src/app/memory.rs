//! Memory metrics: what the dock takes, sampled every minute and at the
//! moments that change it (Start menu opened, closed, its icons freed), as
//! rows of `%LOCALAPPDATA%\Muelle\memoria.csv`.
//!
//! `scripts/memory-report.ps1` summarizes the file. The interval comes from
//! `MUELLE_MEMORIA_SEGUNDOS` (default 60; 0 turns the metrics off). A sample
//! takes well under a millisecond, and the file is written by the log's own
//! thread, so the UI never waits for the disk.

use std::sync::OnceLock;

use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
        },
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::{
            GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetCurrentProcessId, GetGuiResources,
            GetProcessHandleCount,
        },
    },
    UI::WindowsAndMessaging::SetTimer,
};

use super::App;

/// Periodic sample on the dock's window.
pub(super) const TIMER: usize = 23;

const FILE: &str = "memoria.csv";
const HEADER: &str = "fecha,evento,privada_mb,ram_fisica_mb,pico_ram_fisica_mb,hilos,\
                      handles,gdi,user,rust_mb,rust_pico_mb,asignaciones,iconos,iconos_kb,lado_icono_px,\
                      assets_dock,iconos_inicio,visuales_dock,visuales_barra";
const DEFAULT_SECONDS: u32 = 60;

/// Seconds between samples; `None` when turned off.
fn interval() -> Option<u32> {
    static SECONDS: OnceLock<Option<u32>> = OnceLock::new();
    *SECONDS.get_or_init(|| {
        let seconds = std::env::var("MUELLE_MEMORIA_SEGUNDOS")
            .ok()
            .and_then(|value| value.trim().parse::<u32>().ok())
            .unwrap_or(DEFAULT_SECONDS);
        (seconds > 0).then(|| seconds.max(5))
    })
}

/// Records the first sample and starts the periodic ones.
pub(super) fn start(app: &App) {
    let Some(seconds) = interval() else {
        return;
    };
    record(app, "inicio");
    // SAFETY: `app.input` is the dock's live window, on its UI thread.
    unsafe { SetTimer(Some(app.input), TIMER, seconds.saturating_mul(1000), None) };
}

/// Appends one row, labelled `event`.
pub(super) fn record(app: &App, event: &str) {
    if interval().is_some() {
        muelle_shell::log::record(FILE, HEADER, row(app, event));
    }
}

/// A sample now, with the header, for the test channel. Also recorded.
pub(super) fn sample(app: &App) -> String {
    let row = row(app, "prueba");
    muelle_shell::log::record(FILE, HEADER, row.clone());
    format!(
        "{}\n{row}",
        HEADER.split_once(',').map_or(HEADER, |(_, rest)| rest)
    )
}

fn row(app: &App, event: &str) -> String {
    let process = Process::sample();
    let icons = app.icons.footprint();
    let heap = crate::heap::snapshot();
    let dock_visuals = app
        .stage
        .as_ref()
        .map_or(0, |stage| crate::gfx::count_visuals(&stage.scene.root));
    let bar_visuals = app
        .menubar
        .as_ref()
        .map_or(0, crate::menubar::MenuBar::visual_count);
    format!(
        "{event},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{dock_visuals},{bar_visuals}",
        mb(process.private),
        mb(process.working_set),
        mb(process.peak_working_set),
        process.threads,
        process.handles,
        process.gdi,
        process.user,
        mb(heap.live),
        mb(heap.peak),
        heap.count,
        icons.icons,
        icons.bytes / 1024,
        icons.side,
        app.assets.len(),
        app.start_cached_icons(),
    )
}

fn mb(bytes: usize) -> String {
    format!("{:.1}", bytes as f64 / (1024.0 * 1024.0))
}

/// What Windows reports for this process.
#[derive(Default)]
struct Process {
    private: usize,
    working_set: usize,
    peak_working_set: usize,
    threads: u32,
    handles: u32,
    gdi: u32,
    user: u32,
}

impl Process {
    fn sample() -> Self {
        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        let mut handles = 0;
        // SAFETY: Read-only queries about this process; the out values
        // outlive the calls.
        unsafe {
            let process = GetCurrentProcess();
            let _ = GetProcessMemoryInfo(process, (&raw mut counters).cast(), counters.cb);
            let _ = GetProcessHandleCount(process, &mut handles);
            Self {
                private: counters.PrivateUsage,
                working_set: counters.WorkingSetSize,
                peak_working_set: counters.PeakWorkingSetSize,
                threads: thread_count(),
                handles,
                gdi: GetGuiResources(process, GR_GDIOBJECTS),
                user: GetGuiResources(process, GR_USEROBJECTS),
            }
        }
    }
}

fn thread_count() -> u32 {
    // SAFETY: The snapshot handle is closed below; the entry is sized.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else {
            return 0;
        };
        let own = GetCurrentProcessId();
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut count = 0;
        let mut more = Thread32First(snapshot, &mut entry).is_ok();
        while more {
            if entry.th32OwnerProcessID == own {
                count += 1;
            }
            more = Thread32Next(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(HANDLE(snapshot.0));
        count
    }
}
