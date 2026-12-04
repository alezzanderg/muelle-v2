//! Muelle's own Start menu (see `crate::start_menu`): opening it from the
//! Windows key or the dock's Start button, the list of installed apps, which
//! is read in the background, and the apps' icons.

use std::{
    rc::Rc,
    sync::mpsc::{Receiver, channel},
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use muelle_config::StartMenuStyle;
use muelle_core::{frame::DockEdge, magnify::magnify};
use muelle_shell::{apps_list, launcher};
use windows::Win32::{
    Foundation::{HWND, LPARAM, RECT, WPARAM},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect},
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
    UI::WindowsAndMessaging::{PostMessageW, SetTimer, WM_APP},
};

use crate::{
    scene::Theme,
    start_key,
    start_menu::{Action, Event, MenuApp, Placement, StartMenu, Style},
};

use super::{App, Outside, Role, with_app, with_app_then};

/// Posted to the dock's window when the list of apps has been read.
pub(super) const START_APPS_READY: u32 = WM_APP + 17;

/// A click on the dock's Start button that took the focus from the open
/// menu closed it; the same click must not open it again.
const REOPEN_GUARD: Duration = Duration::from_millis(350);

/// The list is read again when the menu opens if it is older than this, so
/// apps installed meanwhile appear.
const CATALOG_MAX_AGE: Duration = Duration::from_secs(30);

/// Frees the menu's drawn icons this long after it closes: opened again
/// sooner, it shows at once; left closed, it takes no memory.
pub(super) const CACHE_TIMER: usize = 22;
const CACHE_KEEP_MS: u32 = 30_000;

/// Icons are drawn this big (logical pixels) and scaled down where smaller.
pub(super) const ICON_LOGICAL: f32 = 80.0;

/// The menu's state in the dock.
#[derive(Default)]
pub(super) struct State {
    pub menu: Option<StartMenu>,
    apps: Option<Rc<[MenuApp]>>,
    read_at: Option<Instant>,
    reading: Option<Receiver<Vec<MenuApp>>>,
    closed_at: Option<Instant>,
    icons: std::collections::HashMap<String, windows::UI::Composition::CompositionSurfaceBrush>,
}

impl State {
    /// Ids whose icons the menu is waiting for.
    pub fn waits_for(&self, id: &str) -> bool {
        self.menu.as_ref().is_some_and(|menu| menu.waits_for(id))
    }
}

/// The Windows key or the dock's Start button: Muelle's menu when Settings
/// chose one, Windows' otherwise.
pub(crate) fn open_start() {
    let mut native = false;
    with_app("menú Inicio", |app| {
        if app.config.start_menu == StartMenuStyle::Windows {
            native = true;
            Ok(())
        } else {
            app.toggle_start_menu()
        }
    });
    if native {
        launcher::open_start_menu();
    }
}

/// Input from the menu's window.
pub(crate) fn start_menu_event(hwnd: HWND, event: Event) {
    with_app_then("menú Inicio", |app| app.on_start_menu_event(hwnd, event));
}

impl App {
    /// Takes the Windows key when Settings chose Muelle's menu, and gives it
    /// back otherwise. Called at startup and when the settings change.
    pub(super) fn sync_start_menu(&mut self) {
        let style = self.config.start_menu;
        if style == StartMenuStyle::Windows {
            start_key::remove();
            self.close_start_menu();
            return;
        }
        start_key::install(self.input);
        if self
            .start
            .menu
            .as_ref()
            .is_some_and(|menu| menu.style() != menu_style(style))
        {
            self.close_start_menu();
        }
        // Read the apps ahead, so the first opening is immediate.
        if self.start.apps.is_none() && self.start.reading.is_none() {
            self.read_start_apps();
        }
    }

    pub(super) fn toggle_start_menu(&mut self) -> Result<()> {
        if self.start.menu.is_some() {
            self.close_start_menu();
            return Ok(());
        }
        if self
            .start
            .closed_at
            .is_some_and(|closed| closed.elapsed() < REOPEN_GUARD)
        {
            return Ok(());
        }
        self.open_start_menu()
    }

    fn open_start_menu(&mut self) -> Result<()> {
        self.close_preview();
        self.close_group_view();
        let stale = self
            .start
            .read_at
            .is_none_or(|read| read.elapsed() > CATALOG_MAX_AGE);
        if stale && self.start.reading.is_none() {
            self.read_start_apps();
        }
        let Some(place) = self.start_placement() else {
            return Ok(());
        };
        let apps = self
            .start
            .apps
            .clone()
            .unwrap_or_else(|| Rc::from(Vec::new()));
        let gfx = self.gfx.clone();
        let menu = {
            let mut icons = self.start_icon_source(place.scale);
            StartMenu::show(&gfx, apps, &place, &mut icons)?
        };
        self.start.menu = Some(menu);
        super::memory::record(self, "inicio_abierto");
        Ok(())
    }

    pub(super) fn close_start_menu(&mut self) {
        if self.start.menu.take().is_some() {
            self.start.closed_at = Some(Instant::now());
            super::memory::record(self, "inicio_cerrado");
            // SAFETY: `self.input` is this live window, on its UI thread.
            unsafe { SetTimer(Some(self.input), CACHE_TIMER, CACHE_KEEP_MS, None) };
            self.schedule_trim();
        }
    }

    /// The menu stayed closed: its icons leave memory (the dock's own are
    /// kept by the dock).
    pub(super) fn release_start_cache(&mut self) -> Result<()> {
        if self.start.menu.is_none() && !self.start.icons.is_empty() {
            self.start.icons = std::collections::HashMap::new();
            // The pixels the menu loaded, unless the dock shows them too.
            self.retain_dock_icons();
            super::memory::record(self, "inicio_liberado");
            self.schedule_trim();
        }
        Ok(())
    }

    /// The menu's state for the test channel (`super::probe`).
    pub(super) fn start_probe_state(&self) -> String {
        let mut out = format!(
            "menu={}\nconfig={:?}\ncatalogo={}\niconos_inicio={}\n",
            if self.start.menu.is_some() {
                "abierto"
            } else {
                "cerrado"
            },
            self.config.start_menu,
            self.start.apps.as_ref().map_or(0, |apps| apps.len()),
            self.start.icons.len(),
        );
        if let Some(menu) = &self.start.menu {
            out.push_str(&menu.probe_state());
        }
        out
    }

    /// The open menu's window.
    pub(super) fn start_menu_window(&self) -> Option<HWND> {
        self.start.menu.as_ref().map(StartMenu::hwnd)
    }

    /// Drawn icons the menu keeps for its next opening.
    pub(super) fn start_cached_icons(&self) -> usize {
        self.start.icons.len()
    }

    /// Where the menu opens: the dock's display, above the Start button
    /// for the panel when the dock is at the bottom and showing.
    fn start_placement(&self) -> Option<Placement> {
        let stage = self.stage.as_ref()?;
        let style = menu_style(self.config.start_menu);
        let screen = stage.key.screen;
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: Read-only display query; `info` outlives the call.
        let (monitor, work) = unsafe {
            let handle = MonitorFromRect(&screen, MONITOR_DEFAULTTONEAREST);
            if GetMonitorInfoW(handle, &mut info).as_bool() {
                (info.rcMonitor, info.rcWork)
            } else {
                (screen, screen)
            }
        };
        let showing = self.slide.value < 0.5;
        let anchor = (stage.frame.edge == DockEdge::Bottom && showing)
            .then(|| self.start_button_rect())
            .flatten();
        Some(Placement {
            style,
            monitor,
            work,
            anchor,
            scale: stage.scale,
            theme: Theme::new(stage.key.look),
        })
    }

    fn start_button_rect(&self) -> Option<RECT> {
        let stage = self.stage.as_ref()?;
        let index = self
            .entries
            .iter()
            .position(|entry| entry.role == Role::Start)?;
        let state = magnify(
            &stage.layout,
            self.cursor,
            self.amount.value,
            &stage.magnifier,
        );
        state.rects.get(index).map(|rect| stage.screen_rect(*rect))
    }

    /// Icons for the menu: the ones already drawn, or a request to the
    /// dock's icon loader (`assets_ready` brings them).
    fn start_icon_source(
        &mut self,
        scale: f32,
    ) -> impl FnMut(&str) -> Option<windows::UI::Composition::CompositionSurfaceBrush> + '_ {
        let side = (ICON_LOGICAL * scale).round() as u32;
        let (icons, cache, gfx) = (&mut self.icons, &mut self.start.icons, &self.gfx);
        move |id: &str| {
            if let Some(brush) = cache.get(id) {
                return Some(brush.clone());
            }
            let visual = icons.get(id, "")?;
            let brush = gfx
                .icon_brush(&visual.icon, side.min(visual.icon.width))
                .inspect_err(|error| eprintln!("muelle: icono de `{id}`: {error:#}"))
                .ok()?;
            cache.insert(id.to_owned(), brush.clone());
            Some(brush)
        }
    }

    /// Icons arrived from the loader: the menu draws the ones it waits for.
    /// Returns the ids that matter to the dock itself (the rest were only
    /// the menu's, and need no dock redraw).
    pub(super) fn start_icons_loaded(&mut self, loaded: Vec<String>) -> Result<Vec<String>> {
        if self.start.menu.is_none() {
            return Ok(loaded);
        }
        let waiting = loaded.iter().any(|id| self.start.waits_for(id));
        let rest: Vec<String> = loaded
            .into_iter()
            .filter(|id| !self.start.waits_for(id) || self.dock_shows(id))
            .collect();
        if waiting && let Some(mut menu) = self.start.menu.take() {
            let scale = self.stage.as_ref().map_or(1.0, |stage| stage.scale);
            let gfx = self.gfx.clone();
            let result = {
                let mut icons = self.start_icon_source(scale);
                menu.icons_loaded(&gfx, &mut icons)
            };
            self.start.menu = Some(menu);
            result?;
        }
        Ok(rest)
    }

    fn dock_shows(&self, id: &str) -> bool {
        self.entries.iter().any(|entry| {
            entry.id.as_deref() == Some(id) || entry.members.iter().any(|app| app == id)
        }) || self.windows.iter().any(|window| window.app_id == id)
    }

    /// Reads the installed apps on a worker thread (COM, 50-500 ms).
    fn read_start_apps(&mut self) {
        let (send, receive) = channel();
        let window = self.input.0 as isize;
        let spawned = thread::Builder::new()
            .name("muelle-start-apps".into())
            .spawn(move || {
                // SAFETY: COM for this worker thread only.
                let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
                let apps = apps_list::installed_apps()
                    .inspect_err(|error| {
                        muelle_shell::log::line(&format!("menú Inicio: lista de apps: {error}"));
                    })
                    .unwrap_or_default();
                if com {
                    // SAFETY: Balances the successful CoInitializeEx above.
                    unsafe { CoUninitialize() };
                }
                let apps: Vec<MenuApp> = apps
                    .into_iter()
                    .map(|app| MenuApp {
                        id: app.id,
                        name: app.name,
                    })
                    .collect();
                if send.send(apps).is_ok() {
                    // SAFETY: Posting to the dock's window; ignored if it is gone.
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(window as *mut _)),
                            START_APPS_READY,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            });
        if spawned.is_ok() {
            self.start.reading = Some(receive);
        }
    }

    pub(super) fn start_apps_ready(&mut self) -> Result<()> {
        let Some(apps) = self.start.reading.as_ref().and_then(|r| r.try_recv().ok()) else {
            return Ok(());
        };
        self.start.reading = None;
        self.start.read_at = Some(Instant::now());
        if apps.is_empty() && self.start.apps.is_some() {
            return Ok(());
        }
        let apps: Rc<[MenuApp]> = Rc::from(apps);
        self.start.apps = Some(Rc::clone(&apps));
        if let Some(mut menu) = self.start.menu.take() {
            let scale = self.stage.as_ref().map_or(1.0, |stage| stage.scale);
            let gfx = self.gfx.clone();
            let result = {
                let mut icons = self.start_icon_source(scale);
                menu.set_apps(&gfx, apps, &mut icons)
            };
            self.start.menu = Some(menu);
            result?;
        }
        Ok(())
    }

    fn on_start_menu_event(&mut self, hwnd: HWND, event: Event) -> Result<Option<Outside>> {
        let Some(mut menu) = self.start.menu.take() else {
            return Ok(None);
        };
        if menu.hwnd() != hwnd {
            self.start.menu = Some(menu);
            return Ok(None);
        }
        let scale = self.stage.as_ref().map_or(1.0, |stage| stage.scale);
        let gfx = self.gfx.clone();
        let action = {
            let mut icons = self.start_icon_source(scale);
            match event {
                Event::Deactivated | Event::Close => Ok(Action::Close),
                Event::Key(vk) => menu.key(&gfx, vk, &mut icons),
                Event::Char(unit) => menu.char(&gfx, unit, &mut icons),
                Event::Move(x, y) => menu.mouse_move(x, y).map(|()| Action::Nothing),
                Event::Press(x, y) => {
                    menu.press(x, y);
                    Ok(Action::Nothing)
                }
                Event::Release(x, y) => menu.release(&gfx, x, y, &mut icons),
                Event::Wheel(delta) => menu
                    .wheel(&gfx, delta, &mut icons)
                    .map(|()| Action::Nothing),
            }
        };
        self.start.menu = Some(menu);
        match action? {
            Action::Nothing => Ok(None),
            Action::Close => {
                self.close_start_menu();
                Ok(None)
            }
            Action::Open(id) => {
                self.close_start_menu();
                Ok(Some(Outside::Open(id)))
            }
        }
    }
}

fn menu_style(style: StartMenuStyle) -> Style {
    match style {
        StartMenuStyle::Panel => Style::Panel,
        _ => Style::Launchpad,
    }
}
