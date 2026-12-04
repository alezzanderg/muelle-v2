//! Test channel: lets a script (or an assistant) drive the dock and read
//! what it shows, without the keyboard or the mouse.
//!
//! Off unless the dock starts with `MUELLE_PRUEBAS=1`. Then it listens on
//! the named pipe `\\.\pipe\muelle-pruebas` (local only, the current user's)
//! for one command per connection and answers in plain text, one
//! `key=value` per line. `scripts/muelle-pruebas.ps1` sends them.
//!
//! The pipe runs on its own thread; each command is carried to the UI
//! thread, which runs it exactly as input from the menu's window would be,
//! and sends the answer back.

use std::{
    sync::{
        Mutex,
        mpsc::{Sender, channel},
    },
    thread,
    time::Duration,
};

use muelle_config::StartMenuStyle;
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, HANDLE, LPARAM, WPARAM},
        Storage::FileSystem::{FlushFileBuffers, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile},
        System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
            PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
        },
        UI::WindowsAndMessaging::{PostMessageW, WM_APP},
    },
    core::w,
};

use super::{App, lifecycle::main_window, with_app};
use crate::start_menu::Event;

/// Posted to the dock's window when a command waits.
pub(super) const PROBE: u32 = WM_APP + 18;

const ANSWER_WAIT: Duration = Duration::from_secs(10);

/// The command waiting for the UI thread, and where its answer goes.
static WAITING: Mutex<Option<(String, Sender<String>)>> = Mutex::new(None);

const HELP: &str = "\
estado                      menú, catálogo y lo que muestra
inicio                      abre o cierra el menú Inicio (como la tecla Windows)
estilo launchpad|panel|windows
escribir <texto>            teclea en la búsqueda
tecla <nombre|vk>           esc enter izquierda derecha arriba abajo repag avpag inicio fin retroceso
rueda <delta>               120 = una muesca (negativo: hacia abajo)
clic <x> <y>                clic en coordenadas de la ventana del menú
memoria                     una muestra de memoria (también en memoria.csv)
liberar                     libera ya los iconos guardados del menú
dock                        lo que muestra el dock
dock medir [n]              n fotogramas de aumento recorriendo el dock
dock recomponer [n]         n recomposiciones completas (abrir/cerrar apps)
limpiar                     vacía el trabajo gráfico pendiente y la RAM física
barra                       lo que muestra la barra superior
barra clic <zona>           clic en una zona de `barra` (reloj, sonido, red…)
barra medir [n] [redibujo]  n actualizaciones (redibujo: desde cero)
isla                        estado de la isla
isla abrir musica|uso       abre la isla por su propio botón
isla cerrar
ayuda";

/// Starts listening when `MUELLE_PRUEBAS=1`.
pub(super) fn start() {
    if std::env::var("MUELLE_PRUEBAS").as_deref() != Ok("1") {
        return;
    }
    let spawned = thread::Builder::new()
        .name("muelle-pruebas".into())
        .spawn(serve);
    match spawned {
        Ok(_) => muelle_shell::log::line("pruebas: canal abierto en \\\\.\\pipe\\muelle-pruebas"),
        Err(error) => muelle_shell::log::line(&format!("pruebas: sin canal: {error}")),
    }
}

fn serve() {
    loop {
        // SAFETY: A fresh pipe instance, closed at the end of the iteration.
        let pipe = unsafe {
            CreateNamedPipeW(
                w!(r"\\.\pipe\muelle-pruebas"),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                64 * 1024,
                4096,
                0,
                None,
            )
        };
        if pipe.is_invalid() {
            muelle_shell::log::line("pruebas: no se pudo crear el canal");
            return;
        }
        // SAFETY: `pipe` is valid; the buffers outlive the calls.
        unsafe {
            // A client that connected first is connected all the same.
            let connected = ConnectNamedPipe(pipe, None).map_or_else(
                |error| error.code() == ERROR_PIPE_CONNECTED.to_hresult(),
                |()| true,
            );
            if connected {
                let mut buffer = [0u8; 4096];
                let mut read = 0;
                if ReadFile(pipe, Some(&mut buffer), Some(&mut read), None).is_ok() {
                    let command = String::from_utf8_lossy(&buffer[..read as usize]).into_owned();
                    let answer = ask(command.trim().to_owned());
                    let mut written = 0;
                    let _ = WriteFile(pipe, Some(answer.as_bytes()), Some(&mut written), None);
                    let _ = FlushFileBuffers(pipe);
                }
                let _ = DisconnectNamedPipe(pipe);
            }
            let _ = CloseHandle(HANDLE(pipe.0));
        }
    }
}

/// Hands `command` to the UI thread and waits for its answer.
fn ask(command: String) -> String {
    let (send, receive) = channel();
    if let Ok(mut waiting) = WAITING.lock() {
        *waiting = Some((command, send));
    }
    // SAFETY: Posting to the dock's own window; the message carries nothing.
    unsafe {
        let _ = PostMessageW(Some(main_window()), PROBE, WPARAM(0), LPARAM(0));
    }
    receive
        .recv_timeout(ANSWER_WAIT)
        .unwrap_or_else(|_| "error: el dock no respondió (¿ocupado?)".to_owned())
}

/// On the UI thread: runs the waiting command.
pub(super) fn on_probe() {
    let Some((command, reply)) = WAITING.lock().ok().and_then(|mut waiting| waiting.take()) else {
        return;
    };
    let answer = run(&command);
    let _ = reply.send(answer);
}

fn run(command: &str) -> String {
    let (verb, rest) = command.split_once(' ').unwrap_or((command, ""));
    let rest = rest.trim();
    match verb {
        "estado" | "" => state(),
        "ayuda" => HELP.to_owned(),
        "inicio" => {
            super::open_start();
            state()
        }
        "estilo" => {
            let style = match rest {
                "launchpad" => StartMenuStyle::Launchpad,
                "panel" => StartMenuStyle::Panel,
                "windows" => StartMenuStyle::Windows,
                _ => return "error: estilo launchpad|panel|windows".to_owned(),
            };
            // Only in memory: the settings file is not changed.
            with_app("pruebas", |app| {
                app.config.start_menu = style;
                app.sync_start_menu();
                Ok(())
            });
            state()
        }
        "escribir" => {
            for unit in rest.encode_utf16() {
                menu_event(Event::Char(unit));
            }
            state()
        }
        "tecla" => {
            let Some(event) = key(rest) else {
                return format!("error: tecla desconocida `{rest}`");
            };
            menu_event(event);
            state()
        }
        "rueda" => match rest.parse() {
            Ok(delta) => {
                menu_event(Event::Wheel(delta));
                state()
            }
            Err(_) => "error: rueda <delta>".to_owned(),
        },
        "clic" => {
            let mut numbers = rest.split_whitespace().map(str::parse::<i32>);
            let (Some(Ok(x)), Some(Ok(y))) = (numbers.next(), numbers.next()) else {
                return "error: clic <x> <y>".to_owned();
            };
            menu_event(Event::Move(x, y));
            menu_event(Event::Press(x, y));
            menu_event(Event::Release(x, y));
            state()
        }
        "memoria" => read(super::memory::sample),
        "limpiar" => change(|app| {
            app.gfx.flush_released_drawings()?;
            muelle_shell::power::trim_memory();
            Ok(super::memory::sample(app))
        }),
        "dock" => dock(rest),
        "barra" => bar(rest),
        "isla" => island(rest),
        "liberar" => {
            with_app("pruebas", App::release_start_cache);
            read(super::memory::sample)
        }
        _ => format!("error: orden desconocida `{verb}`\n{HELP}"),
    }
}

/// `dock`, `dock medir [n]`.
fn dock(rest: &str) -> String {
    let mut words = rest.split_whitespace();
    match words.next() {
        None | Some("estado") => read(dock_state),
        Some("medir") => {
            let frames = frames(words.next());
            change(|app| app.probe_dock_benchmark(frames))
        }
        Some("recomponer") => {
            let frames = frames(words.next()).min(500);
            change(|app| {
                let mut timer = crate::bench::Timer::with_capacity(frames);
                for _ in 0..frames {
                    let started = std::time::Instant::now();
                    app.stage = None;
                    app.refresh()?;
                    timer.add(started.elapsed());
                }
                Ok(timer.report())
            })
        }
        Some(other) => format!("error: dock `{other}`"),
    }
}

fn dock_state(app: &App) -> String {
    let entries: Vec<String> = app
        .entries
        .iter()
        .map(|entry| {
            let name = entry.id.as_deref().map_or_else(String::new, |id| {
                app.icons.peek(id, "").map_or_else(
                    || crate::assets::fallback_name(id),
                    |visual| visual.name.clone(),
                )
            });
            format!("{name}{}", if entry.running { "*" } else { "" })
        })
        .collect();
    let mut out = format!(
        "elementos={}\nventanas={}\noculto={:.2}\nraton_encima={}\nsenalado={:?}\n\
         pantalla_completa={}\nvista_grupo={}\nvista_ventanas={}\n",
        entries.join(" | "),
        app.windows.len(),
        app.slide.value,
        app.hovering,
        app.hovered,
        app.fullscreen,
        app.group_view.is_some(),
        app.preview.is_some(),
    );
    if let Some(stage) = &app.stage {
        out.push_str(&format!(
            "escala={}\nicono_px={}\nancho_px={:.0}\nvisuales={}",
            stage.scale,
            stage.icon,
            stage.layout.width,
            crate::gfx::count_visuals(&stage.scene.root),
        ));
    }
    out
}

/// `barra`, `barra clic <zona>`, `barra medir [n] [redibujo]`.
fn bar(rest: &str) -> String {
    let mut words = rest.split_whitespace();
    let verb = words.next();
    let argument = words.next();
    with_bar(|bar, gfx| match verb {
        None | Some("estado") => Ok(bar.probe_state()),
        Some("clic") => {
            let name = argument.unwrap_or_default();
            Ok(if bar.probe_click(gfx, name)? {
                bar.probe_state()
            } else {
                format!("error: la barra no muestra `{name}`")
            })
        }
        Some("medir") => {
            let redraw = words.next() == Some("redibujo") || argument == Some("redibujo");
            bar.probe_benchmark(gfx, frames(argument), redraw)
        }
        Some("perfil") => Ok(bar.probe_profile(frames(argument).min(200))),
        Some(other) => Ok(format!("error: barra `{other}`")),
    })
}

/// `isla`, `isla abrir musica|uso`, `isla cerrar`.
fn island(rest: &str) -> String {
    let mut words = rest.split_whitespace();
    let verb = words.next();
    let name = words.next();
    with_bar(|bar, gfx| {
        let done = match verb {
            None | Some("estado") => true,
            Some("abrir") => bar.probe_island(gfx, Some(name.unwrap_or("musica")))?,
            Some("cerrar") => bar.probe_island(gfx, None)?,
            Some(other) => return Ok(format!("error: isla `{other}`")),
        };
        let state = bar.probe_state();
        Ok(if done {
            state
        } else {
            format!(
                "error: la isla no tiene `{}` ahora\n{state}",
                name.unwrap_or_default()
            )
        })
    })
}

/// Runs `action` on the primary menu bar.
fn with_bar(
    action: impl FnOnce(&mut crate::menubar::MenuBar, &crate::gfx::Gfx) -> anyhow::Result<String>,
) -> String {
    change(|app| {
        let gfx = app.gfx.clone();
        match app.menubar.as_mut() {
            Some(bar) => action(bar, &gfx),
            None => Ok("error: la barra superior está apagada".to_owned()),
        }
    })
}

/// Frames for a benchmark: `n`, 120 by default, at most 5000.
fn frames(n: Option<&str>) -> usize {
    n.and_then(|n| n.parse().ok()).unwrap_or(120).clamp(1, 5000)
}

/// Like `read`, for commands that change the dock; errors become the answer.
fn change(what: impl FnOnce(&mut App) -> anyhow::Result<String>) -> String {
    let mut out = String::from("error: el dock estaba ocupado");
    with_app("pruebas", |app| {
        out = what(app).unwrap_or_else(|error| format!("error: {error:#}"));
        Ok(())
    });
    out
}

fn read(what: impl FnOnce(&App) -> String) -> String {
    let mut out = String::from("error: el dock estaba ocupado");
    with_app("pruebas", |app| {
        out = what(app);
        Ok(())
    });
    out
}

fn state() -> String {
    read(App::start_probe_state)
}

/// Sends `event` to the open menu, as its window would.
fn menu_event(event: Event) {
    let mut window = None;
    with_app("pruebas", |app| {
        window = app.start_menu_window();
        Ok(())
    });
    if let Some(window) = window {
        super::start_menu_event(window, event);
    }
}

impl App {
    /// Times `frames` frames of magnification with the pointer sweeping the
    /// dock from end to end, as a hovering mouse would; then puts the dock
    /// back as it was.
    fn probe_dock_benchmark(&mut self, frames: usize) -> anyhow::Result<String> {
        let Some(width) = self.stage.as_ref().map(|stage| stage.layout.width) else {
            return Ok("error: el dock no está compuesto".to_owned());
        };
        let saved = (self.cursor, self.amount.value, self.hovering);
        self.amount.value = 1.0;
        self.hovering = true;
        let mut timer = crate::bench::Timer::with_capacity(frames);
        let mut result = Ok(());
        for frame in 0..frames {
            self.cursor = width * (frame as f32 + 0.5) / frames as f32;
            let started = std::time::Instant::now();
            result = self.render();
            timer.add(started.elapsed());
            if result.is_err() {
                break;
            }
        }
        (self.cursor, self.amount.value, self.hovering) = saved;
        result?;
        self.render()?;
        Ok(timer.report())
    }
}

fn key(name: &str) -> Option<Event> {
    let vk: u16 = match name {
        "esc" => 0x1B,
        "enter" => 0x0D,
        "izquierda" => 0x25,
        "arriba" => 0x26,
        "derecha" => 0x27,
        "abajo" => 0x28,
        "repag" => 0x21,
        "avpag" => 0x22,
        "inicio" => 0x24,
        "fin" => 0x23,
        "retroceso" => return Some(Event::Char(0x08)),
        other => other.strip_prefix("0x").map_or_else(
            || other.parse().ok(),
            |hex| u16::from_str_radix(hex, 16).ok(),
        )?,
    };
    Some(Event::Key(vk))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_named_or_numbered() {
        assert!(matches!(key("esc"), Some(Event::Key(0x1B))));
        assert!(matches!(key("retroceso"), Some(Event::Char(8))));
        assert!(matches!(key("0x41"), Some(Event::Key(0x41))));
        assert!(matches!(key("65"), Some(Event::Key(65))));
        assert!(key("nada").is_none());
    }
}
