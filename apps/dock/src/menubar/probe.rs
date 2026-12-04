//! The menu bar's side of the test channel (`app::probe`): what it shows,
//! clicks on its items and its island by name, and a benchmark of a refresh.

use std::time::Instant;

use anyhow::Result;

use super::{Action, Island, IslandAction, MenuBar};
use crate::{bench, gfx::Gfx};

impl MenuBar {
    /// What the bar and its island show: one `key=value` per line.
    pub fn probe_state(&self) -> String {
        let b = self.bounds;
        let zones: Vec<String> = self
            .zones
            .iter()
            .map(|(left, right, action)| {
                format!("{}@{:.0}-{:.0}", action_name(*action), left, right)
            })
            .collect();
        let hits: Vec<String> = self
            .island_hits
            .iter()
            .map(|hit| island_action_name(hit.action))
            .collect();
        let track = self
            .look
            .as_ref()
            .and_then(|look| look.track.as_ref())
            .map_or_else(String::new, |track| {
                format!(
                    "{} - {} ({})",
                    track.title,
                    track.artist,
                    if track.playing { "sonando" } else { "pausa" }
                )
            });
        format!(
            "visible={}\nauto_ocultar={}\ninteligente={}\ncubierta={}\nrevelada={}\n\
             limites={},{},{},{}\napp={}\nzonas={}\nisla={}\nisla_zonas={}\n\
             musica={}\nuso={}\nmonitor={}\ncopias={}\nvisuales={}\npista={}",
            self.visible,
            self.auto_hide,
            self.smart,
            self.covered,
            self.revealed,
            b.left,
            b.top,
            b.right,
            b.bottom,
            self.app_name,
            zones.join(" "),
            self.panel.map_or("cerrada", island_name),
            hits.join(" "),
            self.media.is_some(),
            self.usage.is_some(),
            self.monitor.is_some(),
            self.mirrors.len(),
            crate::gfx::count_visuals(&self.surface),
            track,
        )
    }

    /// Visuals of this bar and its copies on other displays.
    pub fn visual_count(&self) -> usize {
        crate::gfx::count_visuals(&self.surface)
            + self
                .mirrors
                .iter()
                .map(MenuBar::visual_count)
                .sum::<usize>()
    }

    /// Clicks the bar item `name` (as `probe_state` lists it) at its centre.
    /// `Ok(false)` when the bar shows no such item.
    pub fn probe_click(&mut self, gfx: &Gfx, name: &str) -> Result<bool> {
        let Some(x) = self
            .zones
            .iter()
            .find(|(_, _, action)| action_name(*action) == name)
            .map(|(left, right, _)| (left + right) / 2.0)
        else {
            return Ok(false);
        };
        let y = (self.bounds.bottom - self.bounds.top) as f32 / 2.0;
        self.click(gfx, x, y)?;
        Ok(true)
    }

    /// Opens the island `name` (`musica`, `uso`) through its own trigger,
    /// as a click would, or closes it (`None`). `Ok(false)` when the island
    /// has no such trigger now (nothing playing, no AI usage).
    pub fn probe_island(&mut self, gfx: &Gfx, name: Option<&str>) -> Result<bool> {
        let Some(name) = name else {
            self.dismiss_island(gfx)?;
            return Ok(true);
        };
        let Some((left, top, right, bottom)) = self
            .island_hits
            .iter()
            .find(|hit| matches!(hit.action, IslandAction::Toggle(island) if island_name(island) == name))
            .map(|hit| hit.bounds)
        else {
            return Ok(false);
        };
        if self.panel.is_some_and(|open| island_name(open) == name) {
            return Ok(true);
        }
        self.click(gfx, (left + right) / 2.0, (top + bottom) / 2.0)?;
        Ok(true)
    }

    /// What each source a refresh reads costs, `rounds` times each.
    pub fn probe_profile(&mut self, rounds: usize) -> String {
        use crate::{tray, usage};
        use muelle_shell::system;
        let mut out = String::new();
        let time = |name: &str, out: &mut String, read: &mut dyn FnMut()| {
            let mut timer = bench::Timer::with_capacity(rounds);
            for _ in 0..rounds {
                let started = Instant::now();
                read();
                timer.add(started.elapsed());
            }
            let report = timer.report();
            let field = |key: &str| {
                report
                    .lines()
                    .find_map(|line| line.strip_prefix(key))
                    .unwrap_or("?")
                    .to_owned()
            };
            out.push_str(&format!(
                "{name}: mediana_us={} asignaciones={}\n",
                field("mediana_us="),
                field("asignaciones_por_fotograma=")
            ));
        };
        time("procesos_ia_escaneo", &mut out, &mut || {
            std::hint::black_box(usage::scan_active_providers());
        });
        time("procesos_ia", &mut out, &mut || {
            std::hint::black_box(usage::active_providers());
        });
        let tray = self.tray.as_ref();
        time("bandeja", &mut out, &mut || {
            std::hint::black_box(tray.map(tray::Watch::snapshot));
        });
        time("monitor_principal", &mut out, &mut || {
            std::hint::black_box(system::primary_monitor());
        });
        time("apariencia", &mut out, &mut || {
            std::hint::black_box(crate::appearance::menu_bar());
        });
        time("reloj", &mut out, &mut || {
            std::hint::black_box(system::clock_text());
        });
        time("idioma_entrada", &mut out, &mut || {
            std::hint::black_box(system::input_language());
        });
        time("bateria", &mut out, &mut || {
            std::hint::black_box(system::battery());
        });
        let media = self.media.as_ref();
        time("musica", &mut out, &mut || {
            std::hint::black_box(media.and_then(crate::media::Watch::snapshot));
        });
        let monitor = self.accessories.as_ref();
        time("accesorios", &mut out, &mut || {
            std::hint::black_box(monitor.map(|monitor| monitor.snapshot()));
        });
        let usage = self.usage.as_ref();
        time("uso_ia", &mut out, &mut || {
            std::hint::black_box(usage.map(crate::usage::Monitor::snapshot));
        });
        out
    }

    /// Times `frames` refreshes: as each event does (`redibujo` false: reads
    /// the system, redraws only what changed) or redrawing everything.
    pub fn probe_benchmark(&mut self, gfx: &Gfx, frames: usize, redraw: bool) -> Result<String> {
        let mut timer = bench::Timer::with_capacity(frames);
        for _ in 0..frames {
            if redraw {
                self.look = None;
            }
            let started = Instant::now();
            self.refresh(gfx)?;
            timer.add(started.elapsed());
        }
        Ok(timer.report())
    }
}

fn action_name(action: Action) -> String {
    match action {
        Action::AccessoryIndicator => "accesorio".into(),
        Action::QuickSettings => "ajustes".into(),
        Action::Notifications => "notificaciones".into(),
        Action::Clock => "reloj".into(),
        Action::Power => "bateria".into(),
        Action::Network => "red".into(),
        Action::Sound => "sonido".into(),
        Action::Search => "buscar".into(),
        Action::TaskView => "vista_tareas".into(),
        Action::Widgets => "widgets".into(),
        Action::HiddenIcons => "ocultos".into(),
        Action::TrayIcon(id) => format!("bandeja{id}"),
        Action::InputLanguage => "idioma".into(),
        Action::Microphone => "microfono".into(),
        Action::Camera => "camara".into(),
        Action::Bluetooth => "bluetooth".into(),
        Action::SystemMonitor => "monitor".into(),
    }
}

fn island_name(island: Island) -> &'static str {
    match island {
        Island::Music => "musica",
        Island::Usage => "uso",
        Island::Volume => "volumen",
    }
}

fn island_action_name(action: IslandAction) -> String {
    match action {
        IslandAction::Toggle(island) => island_name(island).to_owned(),
        IslandAction::Media(control) => match control {
            crate::media::Control::Previous => "anterior".into(),
            crate::media::Control::Next => "siguiente".into(),
            _ => "reproducir".into(),
        },
        IslandAction::Player(id) => format!("reproductor{id}"),
        IslandAction::Volume(_) => "volumen".into(),
        IslandAction::Seek(_) => "avance".into(),
        IslandAction::Mute => "silencio".into(),
        IslandAction::Refresh => "actualizar".into(),
        IslandAction::ScrollUsage(direction) => format!("desplazar{direction}"),
    }
}
