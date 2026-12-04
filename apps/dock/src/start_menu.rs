//! Muelle's own Start menu, drawn with the dock's glass, in two styles:
//!
//! - **Launchpad**: every app on a full-screen, blurred page, as macOS
//!   Launchpad: a search field on top, pages of icons in a grid, dots for
//!   the pages. Clicking empty space closes it.
//! - **Panel**: a compact glass panel over the dock with a search field,
//!   the list of all apps, and a footer with the user, File Explorer and
//!   Settings.
//!
//! Typing filters the apps at once (no need to click the field), Enter opens
//! the selection, Esc clears the search and then closes. Arrow keys, Page
//! Up/Down and the mouse wheel move through the apps.
//!
//! Unlike the dock's other popups, this window takes the keyboard focus, and
//! closes when it loses it, as Start does. It exists only while open.

use std::{
    collections::HashMap,
    rc::Rc,
    sync::atomic::{AtomicIsize, Ordering},
};

use anyhow::Result;
use muelle_shell::system::animations_enabled;
use windows::{
    Foundation::TimeSpan,
    UI::{
        Color,
        Composition::{
            AnimationIterationBehavior, CompositionSurfaceBrush, Compositor, ContainerVisual,
            Desktop::DesktopWindowTarget, SpriteVisual, Visual,
        },
    },
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute},
        System::{LibraryLoader::GetModuleHandleW, WinRT::Composition::ICompositorDesktopInterop},
        UI::{
            Input::KeyboardAndMouse::{
                GetKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
                KEYEVENTF_KEYUP, SendInput, SetFocus, VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_END,
                VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_UP,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GetForegroundWindow, HWND_TOPMOST,
                IDC_ARROW, LoadCursorW, MSG, PostMessageW, RegisterClassW, SWP_SHOWWINDOW,
                SetForegroundWindow, SetWindowPos, TranslateMessage, WA_INACTIVE, WM_ACTIVATE,
                WM_APP, WM_CHAR, WM_CLOSE, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
                WM_MOUSEWHEEL, WM_SYSKEYDOWN, WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP,
                WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            },
        },
    },
    core::{BOOL, Interface, h, w},
};
use windows_numerics::{Vector2, Vector3};

use crate::{
    app,
    gfx::{Gfx, Ink, LabelBrush},
    scene::Theme,
    strings::text,
};

/// Posted to itself when the window loses activation: handled after
/// whatever moved the focus has finished.
const DEACTIVATED: u32 = WM_APP + 1;

/// The open menu's window, so the message loop can translate its keys.
static WINDOW: AtomicIsize = AtomicIsize::new(0);

// Logical pixels, multiplied by the display scale.
const LP_SEARCH_WIDTH: f32 = 300.0;
const LP_SEARCH_TOP: f32 = 64.0;
const LP_ICON: f32 = 76.0;
const LP_CELL_MIN: f32 = 150.0;
const LP_CELL_HEIGHT: f32 = 132.0;
const LP_SIDE_MARGIN: f32 = 110.0;
const LP_FONT: f32 = 13.0;
const LP_DOT: f32 = 8.0;
const LP_DOT_GAP: f32 = 12.0;

const PANEL_WIDTH: f32 = 560.0;
const PANEL_HEIGHT: f32 = 660.0;
const PANEL_GAP: f32 = 12.0;
const PANEL_PAD: f32 = 20.0;
const PANEL_ROW: f32 = 44.0;
const PANEL_ICON: f32 = 28.0;
const PANEL_FOOTER: f32 = 60.0;
const PANEL_RADIUS: f32 = 18.0;

const SEARCH_HEIGHT: f32 = 38.0;
const OPEN_SECONDS: f32 = 0.22;
const PAGE_SECONDS: f32 = 0.24;
const WHEEL_ROWS: usize = 3;

/// Glyphs of the system icon font (Segoe Fluent / MDL2 Assets).
const GLYPH_SEARCH: char = '\u{E721}';
const GLYPH_USER: char = '\u{E77B}';
const GLYPH_FOLDER: char = '\u{EC50}';
const GLYPH_SETTINGS: char = '\u{E713}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Launchpad,
    Panel,
}

/// An app the menu lists.
#[derive(Clone, Debug)]
pub struct MenuApp {
    pub id: String,
    pub name: String,
}

/// Where and how the menu opens.
pub struct Placement {
    pub style: Style,
    /// The whole display the dock is on.
    pub monitor: RECT,
    /// Its work area (without the dock and the menu bar when they reserve space).
    pub work: RECT,
    /// The dock's Start icon on screen, when the dock shows it at the bottom:
    /// the panel opens above it.
    pub anchor: Option<RECT>,
    pub scale: f32,
    pub theme: Theme,
}

/// What an input means to the dock.
pub enum Action {
    Open(String),
    Close,
    Nothing,
}

/// Something in the window the pointer can hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    /// The app at this position of the results.
    App(usize),
    Page(usize),
    Explorer,
    Settings,
    Search,
}

#[derive(Clone, Copy, Debug, Default)]
struct Area {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Area {
    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Pure layout, in the window's pixels.
struct Geometry {
    bounds: RECT,
    search: Area,
    /// Launchpad: the grid's first cell, its cells, and the page dots' line.
    grid: Area,
    columns: usize,
    rows: usize,
    cell: (f32, f32),
    icon: f32,
    dots_y: f32,
    /// Panel: the section title's line, the list and the footer.
    title_y: f32,
    list: Area,
    footer: Area,
}

impl Geometry {
    fn new(place: &Placement) -> Self {
        match place.style {
            Style::Launchpad => Self::launchpad(place),
            Style::Panel => Self::panel(place),
        }
    }

    fn launchpad(place: &Placement) -> Self {
        let s = place.scale;
        let m = place.monitor;
        let (width, height) = ((m.right - m.left) as f32, (m.bottom - m.top) as f32);
        // The menu bar and dock keep their room: the grid sits between them.
        let top_room = (place.work.top - m.top).max(0) as f32;
        // Above the dock, which does not always reserve its room.
        let dock_top = place.anchor.map_or(place.work.bottom, |anchor| {
            anchor.top - (14.0 * s).round() as i32
        });
        let bottom_room = (m.bottom - dock_top.min(place.work.bottom)).max(0) as f32;
        let search_width = (LP_SEARCH_WIDTH * s).round();
        let search = Area {
            x: ((width - search_width) / 2.0).round(),
            y: top_room + (LP_SEARCH_TOP * s).round(),
            w: search_width,
            h: (SEARCH_HEIGHT * s).round(),
        };
        let dots_y = height - bottom_room - (36.0 * s).round();
        let usable_top = search.y + search.h + (40.0 * s).round();
        let usable_bottom = dots_y - (24.0 * s).round();
        let usable_width = (width - 2.0 * LP_SIDE_MARGIN * s).min(1500.0 * s);
        let columns = ((usable_width / (LP_CELL_MIN * s)).floor() as usize).clamp(4, 8);
        let cell_height = (LP_CELL_HEIGHT * s).round();
        let rows = (((usable_bottom - usable_top) / cell_height).floor() as usize).clamp(2, 5);
        let cell_width = (usable_width / columns as f32).floor();
        let grid_width = cell_width * columns as f32;
        let grid_height = cell_height * rows as f32;
        let grid = Area {
            x: ((width - grid_width) / 2.0).round(),
            y: (usable_top + ((usable_bottom - usable_top) - grid_height) / 2.0)
                .round()
                .max(usable_top),
            w: grid_width,
            h: grid_height,
        };
        Self {
            // One pixel short of the display: Windows turns the backdrop
            // blur off for a window that covers it exactly (as a game).
            bounds: RECT {
                left: m.left + 1,
                top: m.top + 1,
                right: m.right - 1,
                bottom: m.bottom - 1,
            },
            search,
            grid,
            columns,
            rows,
            cell: (cell_width, cell_height),
            icon: (LP_ICON * s).round(),
            dots_y,
            title_y: 0.0,
            list: Area::default(),
            footer: Area::default(),
        }
    }

    fn panel(place: &Placement) -> Self {
        let s = place.scale;
        let m = place.monitor;
        let gap = (PANEL_GAP * s).round();
        let width = (PANEL_WIDTH * s)
            .round()
            .min((m.right - m.left) as f32 - 2.0 * gap);
        let (center, bottom) = match place.anchor {
            Some(anchor) => (
                (anchor.left + anchor.right) as f32 / 2.0,
                anchor.top as f32 - gap,
            ),
            None => (
                (place.work.left + place.work.right) as f32 / 2.0,
                place.work.bottom as f32 - gap,
            ),
        };
        let top_limit = place.work.top as f32 + gap;
        let height = (PANEL_HEIGHT * s)
            .round()
            .min(bottom - top_limit)
            .max(200.0 * s);
        let left = (center - width / 2.0).round().clamp(
            m.left as f32 + gap,
            (m.right as f32 - gap - width).max(m.left as f32),
        );
        let top = (bottom - height).round().max(top_limit);
        let bounds = RECT {
            left: left as i32,
            top: top as i32,
            right: (left + width) as i32,
            bottom: (top + height) as i32,
        };
        let pad = (PANEL_PAD * s).round();
        let search = Area {
            x: pad,
            y: pad,
            w: width - 2.0 * pad,
            h: (SEARCH_HEIGHT * s).round(),
        };
        let title_y = search.y + search.h + (18.0 * s).round();
        let list_top = title_y + (28.0 * s).round();
        let footer_height = (PANEL_FOOTER * s).round();
        let footer = Area {
            x: 0.0,
            y: height - footer_height,
            w: width,
            h: footer_height,
        };
        let list = Area {
            x: (pad / 2.0).round(),
            y: list_top,
            w: width - pad,
            h: (footer.y - list_top - (6.0 * s).round()).max(PANEL_ROW * s),
        };
        Self {
            bounds,
            search,
            grid: Area::default(),
            columns: 1,
            rows: 0,
            cell: (0.0, 0.0),
            icon: (PANEL_ICON * s).round(),
            dots_y: 0.0,
            title_y,
            list,
            footer,
        }
    }

    fn per_page(&self) -> usize {
        (self.columns * self.rows).max(1)
    }

    /// Panel: rows the list shows at once.
    fn visible_rows(&self, scale: f32) -> usize {
        ((self.list.h / (PANEL_ROW * scale).round()).floor() as usize).max(1)
    }
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color {
        A: a,
        R: r,
        G: g,
        B: b,
    }
}

fn span(seconds: f32) -> TimeSpan {
    TimeSpan {
        Duration: (seconds * 1e7) as i64,
    }
}

/// A rounded, flat-colored rectangle.
fn rounded(c: &Compositor, size: Vector2, radius: f32, color: Color) -> Result<SpriteVisual> {
    let visual = c.CreateSpriteVisual()?;
    visual.SetSize(size)?;
    visual.SetBrush(&c.CreateColorBrushWithColor(color)?)?;
    let shape = c.CreateRoundedRectangleGeometry()?;
    shape.SetSize(size)?;
    shape.SetCornerRadius(v2(radius, radius))?;
    visual.SetClip(&c.CreateGeometricClipWithGeometry(&shape)?)?;
    Ok(visual)
}

fn picture(
    c: &Compositor,
    brush: &CompositionSurfaceBrush,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) -> Result<SpriteVisual> {
    let visual = c.CreateSpriteVisual()?;
    visual.SetSize(v2(w, h))?;
    visual.SetOffset(v3(x.round(), y.round()))?;
    visual.SetBrush(brush)?;
    Ok(visual)
}

fn label(c: &Compositor, label: &LabelBrush, x: f32, y: f32) -> Result<SpriteVisual> {
    picture(c, &label.brush, x, y, label.width, label.height)
}

fn fade(c: &Compositor, visual: &Visual, from: f32, seconds: f32) -> Result<()> {
    let animation = c.CreateScalarKeyFrameAnimation()?;
    animation.SetDuration(span(seconds))?;
    animation.InsertKeyFrame(0.0, from)?;
    animation.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease_out(c)?)?;
    visual.StartAnimation(h!("Opacity"), &animation)?;
    Ok(())
}

fn slide(c: &Compositor, visual: &Visual, from: Vector3, to: Vector3, seconds: f32) -> Result<()> {
    let animation = c.CreateVector3KeyFrameAnimation()?;
    animation.SetDuration(span(seconds))?;
    animation.InsertKeyFrame(0.0, from)?;
    animation.InsertKeyFrameWithEasingFunction(1.0, to, &ease_out(c)?)?;
    visual.StartAnimation(h!("Offset"), &animation)?;
    Ok(())
}

fn ease_out(c: &Compositor) -> Result<windows::UI::Composition::CubicBezierEasingFunction> {
    Ok(c.CreateCubicBezierEasingFunction(v2(0.2, 0.8), v2(0.2, 1.0))?)
}

/// Lowercase, without accents: "Configuración" matches "configuracion".
fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            other => other,
        })
        .collect()
}

/// How well `name` (folded) matches `query` (folded): names starting with
/// it first, then names with a word starting with it, then the rest.
fn rank(name: &str, query: &str) -> Option<u8> {
    if name.starts_with(query) {
        Some(0)
    } else if name
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| word.starts_with(query))
    {
        Some(1)
    } else if name.contains(query) {
        Some(2)
    } else {
        None
    }
}

/// Brings the menu to the front with the keyboard. Windows lets a process do
/// that only if it received the last input; when the menu was opened by
/// something else (Settings, a script), an empty key event of our own makes
/// it so.
fn take_focus(hwnd: HWND) {
    // SAFETY: Our own window; the synthesized key is an unassigned one.
    unsafe {
        if !SetForegroundWindow(hwnd).as_bool() || GetForegroundWindow() != hwnd {
            let filler = |flags| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0xE8),
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            };
            SendInput(
                &[filler(KEYBD_EVENT_FLAGS(0)), filler(KEYEVENTF_KEYUP)],
                size_of::<INPUT>() as i32,
            );
            let _ = SetForegroundWindow(hwnd);
        }
        let _ = SetFocus(Some(hwnd));
    }
}

/// Lets the main message loop turn the menu's key presses into characters
/// (the dock's own windows do not need it).
pub fn translate(msg: &MSG) {
    let window = WINDOW.load(Ordering::Relaxed);
    if window != 0 && msg.hwnd.0 as isize == window {
        // SAFETY: A message read from this thread's queue.
        unsafe {
            let _ = TranslateMessage(msg);
        }
    }
}

/// Gives the menu the icon of an app, or `None` while it is being loaded
/// (the dock calls `icons_loaded` when it arrives).
pub type Icons<'a> = &'a mut dyn FnMut(&str) -> Option<CompositionSurfaceBrush>;

pub struct StartMenu {
    hwnd: HWND,
    target: Option<DesktopWindowTarget>,
    style: Style,
    geo: Geometry,
    scale: f32,
    theme: Theme,
    ink: Ink,
    animated: bool,
    root: ContainerVisual,
    /// Everything that depends on the results; rebuilt when they move.
    content: ContainerVisual,
    highlight: SpriteVisual,
    field: ContainerVisual,
    apps: Rc<[MenuApp]>,
    folded: Vec<String>,
    query: String,
    /// Positions in `apps`, in display order.
    results: Vec<usize>,
    selected: usize,
    /// The selection follows the keyboard (shown) rather than the pointer.
    keyboard: bool,
    /// Launchpad: first app of the page shown; panel: first row shown.
    first: usize,
    hovered: Option<Target>,
    pressed: Option<Target>,
    targets: Vec<(Area, Target)>,
    labels: HashMap<String, LabelBrush>,
    /// Apps drawn without their icon, which is still loading.
    waiting: Vec<String>,
    wheel: i32,
}

impl StartMenu {
    pub fn show(gfx: &Gfx, apps: Rc<[MenuApp]>, place: &Placement, icons: Icons) -> Result<Self> {
        let geo = Geometry::new(place);
        // SAFETY: Registers this module's class and creates its popup window.
        let hwnd = unsafe {
            let instance = GetModuleHandleW(None)?;
            let class = w!("MuelleStartMenu");
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(start_menu_proc),
                hInstance: instance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: class,
                ..Default::default()
            });
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class,
                w!("Muelle Start"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance.into()),
                None,
            )?
        };
        let enable = BOOL::from(true);
        // SAFETY: Our window; the value outlives the call.
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                (&raw const enable).cast(),
                size_of::<BOOL>() as u32,
            );
        }
        let c = &gfx.compositor;
        let root = c.CreateContainerVisual()?;
        let content = c.CreateContainerVisual()?;
        let field = c.CreateContainerVisual()?;
        let highlight = c.CreateSpriteVisual()?;
        let folded = apps.iter().map(|app| fold(&app.name)).collect();
        let mut menu = Self {
            hwnd,
            target: None,
            style: place.style,
            geo,
            scale: place.scale,
            theme: place.theme,
            ink: if place.theme.light {
                Ink::Dark
            } else {
                Ink::Light
            },
            animated: animations_enabled(),
            root,
            content,
            highlight,
            field,
            apps,
            folded,
            query: String::new(),
            results: Vec::new(),
            selected: 0,
            keyboard: false,
            first: 0,
            hovered: None,
            pressed: None,
            targets: Vec::new(),
            labels: HashMap::new(),
            waiting: Vec::new(),
            wheel: 0,
        };
        menu.target = Some(unsafe {
            gfx.compositor
                .cast::<ICompositorDesktopInterop>()?
                .CreateDesktopWindowTarget(hwnd, true)?
        });
        menu.build_frame(gfx)?;
        menu.filter();
        menu.rebuild(gfx, icons)?;
        menu.draw_field(gfx)?;
        let bounds = menu.geo.bounds;
        // SAFETY: Shows our window and gives it the keyboard; Windows lets us
        // because the key or click that opened it was ours.
        unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                bounds.left,
                bounds.top,
                bounds.right - bounds.left,
                bounds.bottom - bounds.top,
                SWP_SHOWWINDOW,
            )?;
            take_focus(hwnd);
        }
        WINDOW.store(hwnd.0 as isize, Ordering::Relaxed);
        menu.animate_open()?;
        Ok(menu)
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn style(&self) -> Style {
        self.style
    }

    /// What the menu shows, for the test channel (`app::probe`): one
    /// `key=value` per line.
    pub fn probe_state(&self) -> String {
        let selected = self
            .results
            .get(self.selected)
            .map_or("", |&index| self.apps[index].name.as_str());
        let shown: Vec<&str> = self
            .results
            .iter()
            .skip(self.first)
            .take(5)
            .map(|&index| self.apps[index].name.as_str())
            .collect();
        let b = self.geo.bounds;
        format!(
            "estilo={:?}\nbusqueda={}\nresultados={}\nseleccion={} ({selected})\n\
             primero={}\npor_pagina={}\niconos_pendientes={}\netiquetas={}\n\
             ventana={},{},{},{}\nprimeros={}",
            self.style,
            self.query,
            self.results.len(),
            self.selected,
            self.first,
            self.geo.per_page(),
            self.waiting.len(),
            self.labels.len(),
            b.left,
            b.top,
            b.right,
            b.bottom,
            shown.join(" | "),
        )
    }

    /// The background, the search field's frame and the fixed parts.
    fn build_frame(&mut self, gfx: &Gfx) -> Result<()> {
        let c = &gfx.compositor;
        let s = self.scale;
        let bounds = self.geo.bounds;
        let size = v2(
            (bounds.right - bounds.left) as f32,
            (bounds.bottom - bounds.top) as f32,
        );
        let layers = self.root.Children()?;
        match self.style {
            Style::Launchpad => {
                // The glass needs some radius (its rim is inset by its stroke);
                // a small one is invisible at the screen's corners.
                let glass = self.theme.panel(gfx, size, (4.0 * s).round(), s)?;
                layers.InsertAtTop(&glass)?;
                // A veil over the blur, as Launchpad dims the desktop.
                let veil = c.CreateSpriteVisual()?;
                veil.SetSize(size)?;
                veil.SetBrush(&c.CreateColorBrushWithColor(if self.theme.light {
                    rgba(255, 255, 255, 40)
                } else {
                    rgba(0, 0, 0, 70)
                })?)?;
                layers.InsertAtTop(&veil)?;
            }
            Style::Panel => {
                let glass = self.theme.panel(gfx, size, (PANEL_RADIUS * s).round(), s)?;
                layers.InsertAtTop(&glass)?;
                // The footer: a slightly different shade under a hairline.
                let footer = self.geo.footer;
                let band = c.CreateSpriteVisual()?;
                band.SetSize(v2(footer.w, footer.h))?;
                band.SetOffset(v3(footer.x, footer.y))?;
                band.SetBrush(&c.CreateColorBrushWithColor(if self.theme.light {
                    rgba(0, 0, 0, 10)
                } else {
                    rgba(0, 0, 0, 40)
                })?)?;
                let corner = c.CreateRoundedRectangleGeometry()?;
                let radius = (PANEL_RADIUS * s).round();
                corner.SetSize(v2(footer.w, footer.h + radius))?;
                corner.SetCornerRadius(v2(radius, radius))?;
                band.SetClip(&c.CreateGeometricClipWithGeometry(&corner)?)?;
                layers.InsertAtTop(&band)?;
                let line = c.CreateSpriteVisual()?;
                line.SetSize(v2(footer.w, s.max(1.0).round()))?;
                line.SetOffset(v3(footer.x, footer.y))?;
                line.SetBrush(&c.CreateColorBrushWithColor(self.faint(28))?)?;
                layers.InsertAtTop(&line)?;
                self.build_footer(gfx)?;
            }
        }
        let search = self.geo.search;
        let well = rounded(
            c,
            v2(search.w, search.h),
            (search.h / 2.0).round(),
            if self.theme.light {
                rgba(255, 255, 255, 120)
            } else {
                rgba(255, 255, 255, 28)
            },
        )?;
        well.SetOffset(v3(search.x, search.y))?;
        layers.InsertAtTop(&well)?;
        self.field.SetOffset(v3(search.x, search.y))?;
        layers.InsertAtTop(&self.field)?;

        self.highlight
            .SetBrush(&c.CreateColorBrushWithColor(rgba(80, 150, 255, 90))?)?;
        self.highlight.SetOpacity(0.0)?;
        layers.InsertAtTop(&self.highlight)?;
        layers.InsertAtTop(&self.content)?;
        if let Some(target) = &self.target {
            target.SetRoot(&self.root)?;
        }
        Ok(())
    }

    /// The panel's footer: who is signed in, File Explorer and Settings.
    fn build_footer(&mut self, gfx: &Gfx) -> Result<()> {
        let c = &gfx.compositor;
        let s = self.scale;
        let footer = self.geo.footer;
        let layers = self.root.Children()?;
        let pad = (PANEL_PAD * s).round();
        let middle = footer.y + footer.h / 2.0;
        let user = gfx.glyph_brush(&[(GLYPH_USER, 1.0)], s, self.ink)?;
        let avatar_side = (32.0 * s).round();
        let avatar = rounded(
            c,
            v2(avatar_side, avatar_side),
            avatar_side / 2.0,
            self.faint(30),
        )?;
        avatar.SetOffset(v3(pad, (middle - avatar_side / 2.0).round()))?;
        layers.InsertAtTop(&avatar)?;
        layers.InsertAtTop(&label(
            c,
            &user,
            pad + (avatar_side - user.width) / 2.0,
            (middle - user.height / 2.0).round(),
        )?)?;
        let name = std::env::var("USERNAME").unwrap_or_default();
        if !name.is_empty() {
            let text = gfx.text_brush_fitted(&name, s, 13.0, true, self.ink, 220.0 * s)?;
            layers.InsertAtTop(&label(
                c,
                &text,
                pad + avatar_side + (12.0 * s).round(),
                (middle - text.height / 2.0).round(),
            )?)?;
        }
        let button = (40.0 * s).round();
        let mut right = footer.w - pad;
        for (glyph, target) in [
            (GLYPH_SETTINGS, Target::Settings),
            (GLYPH_FOLDER, Target::Explorer),
        ] {
            let area = Area {
                x: right - button,
                y: (middle - button / 2.0).round(),
                w: button,
                h: button,
            };
            let icon = gfx.glyph_brush(&[(glyph, 1.0)], s, self.ink)?;
            layers.InsertAtTop(&label(
                c,
                &icon,
                area.x + (button - icon.width) / 2.0,
                area.y + (button - icon.height) / 2.0,
            )?)?;
            self.targets_fixed().push((area, target));
            right -= button + (6.0 * s).round();
        }
        Ok(())
    }

    /// Targets that stay while the results change (footer buttons); kept at
    /// the front of `targets`, which `rebuild` truncates to them.
    fn targets_fixed(&mut self) -> &mut Vec<(Area, Target)> {
        &mut self.targets
    }

    fn fixed_count(&self) -> usize {
        match self.style {
            Style::Panel => 2,
            Style::Launchpad => 0,
        }
    }

    fn faint(&self, alpha: u8) -> Color {
        if self.theme.light {
            rgba(0, 0, 0, alpha)
        } else {
            rgba(255, 255, 255, alpha)
        }
    }

    /// The search field's contents: the magnifier, then the query and the
    /// caret, or the placeholder.
    fn draw_field(&mut self, gfx: &Gfx) -> Result<()> {
        let c = &gfx.compositor;
        let s = self.scale;
        let search = self.geo.search;
        let children = self.field.Children()?;
        children.RemoveAll()?;
        let glass = gfx.glyph_brush(&[(GLYPH_SEARCH, 1.0)], s, self.ink)?;
        let inset = (12.0 * s).round();
        let glass_visual = label(c, &glass, inset, ((search.h - glass.height) / 2.0).round())?;
        glass_visual.SetOpacity(0.7)?;
        children.InsertAtTop(&glass_visual)?;
        let text_x = inset + glass.width + (8.0 * s).round();
        let room = (search.w - text_x - inset).max(1.0);
        let (shown, placeholder) = if self.query.is_empty() {
            (text().start_search, true)
        } else {
            (self.query.as_str(), false)
        };
        let words = gfx.text_brush_fitted(shown, s, 14.0, false, self.ink, room)?;
        let words_visual = label(c, &words, text_x, ((search.h - words.height) / 2.0).round())?;
        if placeholder {
            words_visual.SetOpacity(0.55)?;
        }
        children.InsertAtTop(&words_visual)?;
        let caret_x = if placeholder {
            text_x
        } else {
            text_x + words.width + 1.0
        };
        let caret_height = (18.0 * s).round();
        let caret = c.CreateSpriteVisual()?;
        caret.SetSize(v2((1.5 * s).max(1.0).round(), caret_height))?;
        caret.SetOffset(v3(
            caret_x.round(),
            ((search.h - caret_height) / 2.0).round(),
        ))?;
        caret.SetBrush(&c.CreateColorBrushWithColor(rgba(80, 150, 255, 255))?)?;
        children.InsertAtTop(&caret)?;
        if self.animated {
            let blink = c.CreateScalarKeyFrameAnimation()?;
            blink.SetDuration(span(1.0))?;
            blink.InsertKeyFrame(0.0, 1.0)?;
            blink.InsertKeyFrame(0.5, 1.0)?;
            blink.InsertKeyFrame(0.51, 0.0)?;
            blink.InsertKeyFrame(1.0, 0.0)?;
            blink.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
            caret.StartAnimation(h!("Opacity"), &blink)?;
        }
        Ok(())
    }

    /// Recomputes the results for the query.
    fn filter(&mut self) {
        if self.query.trim().is_empty() {
            self.results = (0..self.apps.len()).collect();
        } else {
            let query = fold(self.query.trim());
            let mut ranked: Vec<(u8, usize)> = self
                .folded
                .iter()
                .enumerate()
                .filter_map(|(index, name)| rank(name, &query).map(|rank| (rank, index)))
                .collect();
            ranked.sort_unstable();
            self.results = ranked.into_iter().map(|(_, index)| index).collect();
        }
        self.selected = 0;
        self.first = 0;
        self.hovered = None;
    }

    /// Redraws the apps shown (a page, or the rows in view).
    fn rebuild(&mut self, gfx: &Gfx, icons: Icons) -> Result<()> {
        let children = self.content.Children()?;
        children.RemoveAll()?;
        let fixed = self.fixed_count();
        self.targets.truncate(fixed);
        self.waiting.clear();
        match self.style {
            Style::Launchpad => self.build_page(gfx, icons)?,
            Style::Panel => self.build_rows(gfx, icons)?,
        }
        if self.results.is_empty() {
            let c = &gfx.compositor;
            let s = self.scale;
            let none = gfx.text_brush_sized(text().start_no_results, s, 15.0, false, self.ink)?;
            let (x, y) = match self.style {
                Style::Launchpad => (
                    self.geo.grid.x + (self.geo.grid.w - none.width) / 2.0,
                    self.geo.grid.y + (60.0 * s).round(),
                ),
                Style::Panel => (
                    self.geo.list.x + (self.geo.list.w - none.width) / 2.0,
                    self.geo.list.y + (40.0 * s).round(),
                ),
            };
            let visual = label(c, &none, x, y)?;
            visual.SetOpacity(0.6)?;
            children.InsertAtTop(&visual)?;
        }
        self.show_highlight()
    }

    fn label_for(&mut self, gfx: &Gfx, index: usize, size: f32, width: f32) -> Result<&LabelBrush> {
        let app = &self.apps[index];
        let key = format!("{}|{size}|{width}", app.id);
        if !self.labels.contains_key(&key) {
            let brush =
                gfx.text_brush_fitted(&app.name, self.scale, size, false, self.ink, width)?;
            self.labels.insert(key.clone(), brush);
        }
        Ok(&self.labels[&key])
    }

    fn icon_visual(
        &mut self,
        gfx: &Gfx,
        icons: &mut dyn FnMut(&str) -> Option<CompositionSurfaceBrush>,
        index: usize,
        x: f32,
        y: f32,
        side: f32,
    ) -> Result<SpriteVisual> {
        let id = self.apps[index].id.clone();
        match icons(&id) {
            Some(brush) => picture(&gfx.compositor, &brush, x, y, side, side),
            None => {
                self.waiting.push(id);
                let slot = rounded(
                    &gfx.compositor,
                    v2(side, side),
                    (side * 0.22).round(),
                    self.faint(26),
                )?;
                slot.SetOffset(v3(x.round(), y.round()))?;
                Ok(slot)
            }
        }
    }

    fn build_page(&mut self, gfx: &Gfx, icons: Icons) -> Result<()> {
        let c = gfx.compositor.clone();
        let s = self.scale;
        let children = self.content.Children()?;
        let per_page = self.geo.per_page();
        let page = self.first / per_page;
        let (cell_width, cell_height) = self.geo.cell;
        let side = self.geo.icon;
        let grid = self.geo.grid;
        let shown: Vec<usize> = self
            .results
            .iter()
            .copied()
            .skip(page * per_page)
            .take(per_page)
            .collect();
        for (slot, index) in shown.into_iter().enumerate() {
            let position = page * per_page + slot;
            let x = grid.x + (slot % self.geo.columns) as f32 * cell_width;
            let y = grid.y + (slot / self.geo.columns) as f32 * cell_height;
            let icon_x = x + (cell_width - side) / 2.0;
            let icon_y = y + (10.0 * s).round();
            children.InsertAtTop(&self.icon_visual(gfx, icons, index, icon_x, icon_y, side)?)?;
            let name_width = cell_width - (16.0 * s).round();
            let name = self.label_for(gfx, index, LP_FONT, name_width)?;
            let (name_w, name_h) = (name.width, name.height);
            let name_visual = label(
                &c,
                name,
                x + (cell_width - name_w) / 2.0,
                icon_y + side + (8.0 * s).round(),
            )?;
            children.InsertAtTop(&name_visual)?;
            let reach = (6.0 * s).round();
            self.targets.push((
                Area {
                    x: x + (cell_width - side) / 2.0 - reach * 2.0,
                    y: icon_y - reach,
                    w: side + reach * 4.0,
                    h: side + (8.0 * s).round() + name_h + reach * 2.0,
                },
                Target::App(position),
            ));
        }
        // The page dots, when there is more than one page.
        let pages = self.results.len().div_ceil(per_page).max(1);
        if pages > 1 {
            let dot = (LP_DOT * s).round();
            let gap = (LP_DOT_GAP * s).round();
            let total = pages as f32 * dot + (pages - 1) as f32 * gap;
            let width = (self.geo.bounds.right - self.geo.bounds.left) as f32;
            let start = ((width - total) / 2.0).round();
            for number in 0..pages {
                let x = start + number as f32 * (dot + gap);
                let visual = rounded(&c, v2(dot, dot), dot / 2.0, self.faint(255))?;
                visual.SetOffset(v3(x, self.geo.dots_y))?;
                visual.SetOpacity(if number == page { 0.9 } else { 0.3 })?;
                children.InsertAtTop(&visual)?;
                self.targets.push((
                    Area {
                        x: x - gap / 2.0,
                        y: self.geo.dots_y - gap,
                        w: dot + gap,
                        h: dot + 2.0 * gap,
                    },
                    Target::Page(number),
                ));
            }
        }
        Ok(())
    }

    fn build_rows(&mut self, gfx: &Gfx, icons: Icons) -> Result<()> {
        let c = gfx.compositor.clone();
        let s = self.scale;
        let children = self.content.Children()?;
        let list = self.geo.list;
        let pad = (PANEL_PAD * s).round();
        let title = if self.query.trim().is_empty() {
            gfx.text_brush_sized(text().start_all_apps, s, 13.0, true, self.ink)?
        } else {
            gfx.text_brush_sized(text().start_search, s, 13.0, true, self.ink)?
        };
        let title_visual = label(&c, &title, pad, self.geo.title_y)?;
        title_visual.SetOpacity(0.8)?;
        children.InsertAtTop(&title_visual)?;

        let row = (PANEL_ROW * s).round();
        let side = self.geo.icon;
        let visible = self.geo.visible_rows(s);
        let shown: Vec<(usize, usize)> = self
            .results
            .iter()
            .copied()
            .enumerate()
            .skip(self.first)
            .take(visible)
            .collect();
        for (line, (position, index)) in shown.into_iter().enumerate() {
            let y = list.y + line as f32 * row;
            let icon_x = list.x + (12.0 * s).round();
            children.InsertAtTop(&self.icon_visual(
                gfx,
                icons,
                index,
                icon_x,
                y + (row - side) / 2.0,
                side,
            )?)?;
            let name_x = icon_x + side + (14.0 * s).round();
            let name = self.label_for(gfx, index, 14.0, list.w - (name_x - list.x) - pad)?;
            let name_h = name.height;
            let name_visual = label(&c, name, name_x, y + ((row - name_h) / 2.0).round())?;
            children.InsertAtTop(&name_visual)?;
            self.targets.push((
                Area {
                    x: list.x,
                    y,
                    w: list.w,
                    h: row,
                },
                Target::App(position),
            ));
        }
        // A thin scroll indicator when the list goes on.
        if self.results.len() > visible {
            let track = list.h;
            let thumb = (track * visible as f32 / self.results.len() as f32).max(24.0 * s);
            let room = track - thumb;
            let along = self.first as f32 / (self.results.len() - visible) as f32;
            let bar = rounded(
                &c,
                v2((3.0 * s).round(), thumb.round()),
                (1.5 * s).round(),
                self.faint(90),
            )?;
            bar.SetOffset(v3(
                list.x + list.w - (4.0 * s).round(),
                (list.y + room * along).round(),
            ))?;
            children.InsertAtTop(&bar)?;
        }
        Ok(())
    }

    /// Lights the app under the pointer, or the keyboard's selection.
    fn show_highlight(&self) -> Result<()> {
        let lit = match self.hovered {
            Some(Target::App(position)) => Some(Target::App(position)),
            Some(other @ (Target::Explorer | Target::Settings)) => Some(other),
            _ if (self.keyboard || !self.query.trim().is_empty()) && !self.results.is_empty() => {
                Some(Target::App(self.selected))
            }
            _ => None,
        };
        let area = lit.and_then(|lit| {
            self.targets
                .iter()
                .find(|(_, target)| *target == lit)
                .map(|(area, _)| *area)
        });
        match area {
            Some(area) => {
                let size = v2(area.w, area.h);
                self.highlight.SetSize(size)?;
                self.highlight.SetOffset(v3(area.x, area.y))?;
                let radius = match self.style {
                    Style::Launchpad => (16.0 * self.scale).round(),
                    Style::Panel => (8.0 * self.scale).round(),
                };
                let compositor = self.highlight.Compositor()?;
                let shape = compositor.CreateRoundedRectangleGeometry()?;
                shape.SetSize(size)?;
                shape.SetCornerRadius(v2(radius, radius))?;
                self.highlight
                    .SetClip(&compositor.CreateGeometricClipWithGeometry(&shape)?)?;
                self.highlight.SetOpacity(1.0)?;
            }
            None => self.highlight.SetOpacity(0.0)?,
        }
        Ok(())
    }

    fn animate_open(&self) -> Result<()> {
        if !self.animated {
            return Ok(());
        }
        let c = self.root.Compositor()?;
        let root: Visual = self.root.cast()?;
        fade(&c, &root, 0.0, OPEN_SECONDS)?;
        match self.style {
            Style::Launchpad => {
                let content: Visual = self.content.cast()?;
                let bounds = self.geo.bounds;
                content.SetCenterPoint(Vector3 {
                    X: (bounds.right - bounds.left) as f32 / 2.0,
                    Y: (bounds.bottom - bounds.top) as f32 / 2.0,
                    Z: 0.0,
                })?;
                let grow = c.CreateVector3KeyFrameAnimation()?;
                grow.SetDuration(span(OPEN_SECONDS + 0.06))?;
                grow.InsertKeyFrame(
                    0.0,
                    Vector3 {
                        X: 1.08,
                        Y: 1.08,
                        Z: 1.0,
                    },
                )?;
                grow.InsertKeyFrameWithEasingFunction(
                    1.0,
                    Vector3 {
                        X: 1.0,
                        Y: 1.0,
                        Z: 1.0,
                    },
                    &ease_out(&c)?,
                )?;
                content.StartAnimation(h!("Scale"), &grow)?;
            }
            Style::Panel => {
                slide(
                    &c,
                    &root,
                    v3(0.0, (24.0 * self.scale).round()),
                    v3(0.0, 0.0),
                    OPEN_SECONDS,
                )?;
            }
        }
        Ok(())
    }

    /// Slides a new page in from the side it comes from.
    fn animate_page(&self, forward: bool) -> Result<()> {
        if !self.animated {
            return Ok(());
        }
        let c = self.root.Compositor()?;
        let content: Visual = self.content.cast()?;
        let distance = (80.0 * self.scale).round();
        let from = if forward { distance } else { -distance };
        slide(&c, &content, v3(from, 0.0), v3(0.0, 0.0), PAGE_SECONDS)?;
        fade(&c, &content, 0.25, PAGE_SECONDS)?;
        Ok(())
    }

    /// Moves the selection to `position` and brings it into view.
    fn select(&mut self, gfx: &Gfx, position: usize, icons: Icons) -> Result<()> {
        if self.results.is_empty() {
            return Ok(());
        }
        self.keyboard = true;
        self.hovered = None;
        self.selected = position.min(self.results.len() - 1);
        let before = self.first;
        match self.style {
            Style::Launchpad => {
                let per_page = self.geo.per_page();
                self.first = self.selected / per_page * per_page;
            }
            Style::Panel => {
                let visible = self.geo.visible_rows(self.scale);
                if self.selected < self.first {
                    self.first = self.selected;
                } else if self.selected >= self.first + visible {
                    self.first = self.selected + 1 - visible;
                }
            }
        }
        if self.first != before {
            self.rebuild(gfx, icons)?;
            if self.style == Style::Launchpad {
                self.animate_page(self.first > before)?;
            }
            Ok(())
        } else {
            self.show_highlight()
        }
    }

    /// Launchpad: shows page `page`.
    fn go_to_page(&mut self, gfx: &Gfx, page: usize, icons: Icons) -> Result<()> {
        let per_page = self.geo.per_page();
        let pages = self.results.len().div_ceil(per_page).max(1);
        let page = page.min(pages - 1);
        let before = self.first;
        self.first = page * per_page;
        if self.first == before {
            return Ok(());
        }
        self.selected = self.first.min(self.results.len().saturating_sub(1));
        self.hovered = None;
        self.rebuild(gfx, icons)?;
        self.animate_page(self.first > before)
    }

    /// Panel: scrolls the list by `rows` (negative: up).
    fn scroll(&mut self, gfx: &Gfx, rows: isize, icons: Icons) -> Result<()> {
        let visible = self.geo.visible_rows(self.scale);
        let last = self.results.len().saturating_sub(visible);
        let first = (self.first as isize + rows).clamp(0, last as isize) as usize;
        if first != self.first {
            self.first = first;
            self.hovered = None;
            self.rebuild(gfx, icons)?;
        }
        Ok(())
    }

    fn open_selected(&self) -> Action {
        self.results
            .get(self.selected)
            .and_then(|&index| self.apps.get(index))
            .map_or(Action::Nothing, |app| Action::Open(app.id.clone()))
    }

    fn set_query(&mut self, gfx: &Gfx, query: String, icons: Icons) -> Result<()> {
        if query == self.query {
            return Ok(());
        }
        self.query = query;
        self.filter();
        self.draw_field(gfx)?;
        self.rebuild(gfx, icons)
    }

    /// A key went down (not a character: those come through `char`).
    pub fn key(&mut self, gfx: &Gfx, vk: u16, icons: Icons) -> Result<Action> {
        let columns = self.geo.columns;
        let launchpad = self.style == Style::Launchpad;
        let step_page = if launchpad {
            self.geo.per_page()
        } else {
            self.geo.visible_rows(self.scale)
        };
        let at = self.selected;
        match vk {
            vk if vk == VK_ESCAPE.0 => {
                if self.query.is_empty() {
                    return Ok(Action::Close);
                }
                self.set_query(gfx, String::new(), icons)?;
            }
            vk if vk == VK_RETURN.0 => return Ok(self.open_selected()),
            vk if vk == VK_DOWN.0 => {
                self.select(gfx, at + if launchpad { columns } else { 1 }, icons)?;
            }
            vk if vk == VK_UP.0 => {
                self.select(
                    gfx,
                    at.saturating_sub(if launchpad { columns } else { 1 }),
                    icons,
                )?;
            }
            vk if vk == VK_RIGHT.0 && launchpad => self.select(gfx, at + 1, icons)?,
            vk if vk == VK_LEFT.0 && launchpad => self.select(gfx, at.saturating_sub(1), icons)?,
            vk if vk == VK_NEXT.0 => self.select(gfx, at + step_page, icons)?,
            vk if vk == VK_PRIOR.0 => self.select(gfx, at.saturating_sub(step_page), icons)?,
            vk if vk == VK_HOME.0 && self.query.is_empty() => self.select(gfx, 0, icons)?,
            vk if vk == VK_END.0 && self.query.is_empty() => {
                self.select(gfx, usize::MAX, icons)?;
            }
            _ => {}
        }
        Ok(Action::Nothing)
    }

    /// A typed character (from `TranslateMessage`).
    pub fn char(&mut self, gfx: &Gfx, unit: u16, icons: Icons) -> Result<Action> {
        let mut query = self.query.clone();
        match unit {
            // Backspace; Ctrl+Backspace (0x7F) clears the field.
            0x08 => {
                // SAFETY: Read-only key state query.
                if unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0 {
                    query.clear();
                } else {
                    query.pop();
                }
            }
            0x7F => query.clear(),
            unit if unit >= 0x20 => {
                if let Some(c) = char::from_u32(u32::from(unit))
                    && query.chars().count() < 64
                {
                    query.push(c);
                }
            }
            _ => return Ok(Action::Nothing),
        }
        self.set_query(gfx, query, icons)?;
        Ok(Action::Nothing)
    }

    fn hit(&self, x: f32, y: f32) -> Option<Target> {
        if self.geo.search.contains(x, y) {
            return Some(Target::Search);
        }
        self.targets
            .iter()
            .rev()
            .find(|(area, _)| area.contains(x, y))
            .map(|(_, target)| *target)
    }

    pub fn mouse_move(&mut self, x: i32, y: i32) -> Result<()> {
        let hovered = self
            .hit(x as f32, y as f32)
            .filter(|target| !matches!(target, Target::Page(_) | Target::Search));
        if hovered != self.hovered {
            self.hovered = hovered;
            if let Some(Target::App(position)) = hovered {
                self.selected = position;
                self.keyboard = false;
            }
            self.show_highlight()?;
        }
        Ok(())
    }

    pub fn press(&mut self, x: i32, y: i32) {
        self.pressed = self.hit(x as f32, y as f32);
    }

    pub fn release(&mut self, gfx: &Gfx, x: i32, y: i32, icons: Icons) -> Result<Action> {
        let pressed = self.pressed.take();
        let hit = self.hit(x as f32, y as f32);
        if pressed != hit {
            return Ok(Action::Nothing);
        }
        Ok(match hit {
            Some(Target::App(position)) => self
                .results
                .get(position)
                .and_then(|&index| self.apps.get(index))
                .map_or(Action::Nothing, |app| Action::Open(app.id.clone())),
            Some(Target::Page(page)) => {
                self.go_to_page(gfx, page, icons)?;
                Action::Nothing
            }
            Some(Target::Explorer) => Action::Open("explorer.exe".to_owned()),
            Some(Target::Settings) => Action::Open("ms-settings:".to_owned()),
            Some(Target::Search) => Action::Nothing,
            // Launchpad: a click on the empty page closes it, as on macOS.
            None if self.style == Style::Launchpad => Action::Close,
            None => Action::Nothing,
        })
    }

    pub fn wheel(&mut self, gfx: &Gfx, delta: i32, icons: Icons) -> Result<()> {
        match self.style {
            Style::Launchpad => {
                self.wheel += delta;
                let per_page = self.geo.per_page();
                let page = self.first / per_page;
                if self.wheel <= -120 {
                    self.wheel = 0;
                    self.go_to_page(gfx, page + 1, icons)?;
                } else if self.wheel >= 120 {
                    self.wheel = 0;
                    self.go_to_page(gfx, page.saturating_sub(1), icons)?;
                }
            }
            Style::Panel => {
                let notches = delta as f32 / 120.0;
                let rows = -(notches * WHEEL_ROWS as f32).round() as isize;
                self.scroll(gfx, rows, icons)?;
            }
        }
        Ok(())
    }

    /// Whether the menu shows `id` without its icon yet.
    pub fn waits_for(&self, id: &str) -> bool {
        self.waiting.iter().any(|waiting| waiting == id)
    }

    /// Icons the menu was waiting for have loaded: draw them.
    pub fn icons_loaded(&mut self, gfx: &Gfx, icons: Icons) -> Result<()> {
        if self.waiting.is_empty() {
            return Ok(());
        }
        self.rebuild(gfx, icons)
    }

    /// The list of apps changed while the menu was open (an install).
    pub fn set_apps(&mut self, gfx: &Gfx, apps: Rc<[MenuApp]>, icons: Icons) -> Result<()> {
        let same = apps.len() == self.apps.len()
            && apps
                .iter()
                .zip(self.apps.iter())
                .all(|(a, b)| a.id == b.id && a.name == b.name);
        if same {
            return Ok(());
        }
        self.folded = apps.iter().map(|app| fold(&app.name)).collect();
        self.apps = apps;
        let (selected, first) = (self.selected, self.first);
        self.filter();
        if self.query.is_empty() {
            self.selected = selected.min(self.results.len().saturating_sub(1));
            self.first = first.min(self.selected);
        }
        self.rebuild(gfx, icons)
    }
}

impl Drop for StartMenu {
    fn drop(&mut self) {
        let _ = WINDOW.compare_exchange(
            self.hwnd.0 as isize,
            0,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
        self.target = None;
        // SAFETY: Our own window.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// What the menu's window passes on to the dock.
pub enum Event {
    Deactivated,
    Close,
    Key(u16),
    Char(u16),
    Move(i32, i32),
    Press(i32, i32),
    Release(i32, i32),
    Wheel(i32),
}

fn point(l: LPARAM) -> (i32, i32) {
    (
        i32::from((l.0 & 0xFFFF) as u16 as i16),
        i32::from(((l.0 >> 16) & 0xFFFF) as u16 as i16),
    )
}

unsafe extern "system" fn start_menu_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let event = match msg {
        WM_ACTIVATE => {
            if (w.0 & 0xFFFF) as u32 == WA_INACTIVE {
                // SAFETY: Posting to our own window.
                unsafe {
                    let _ = PostMessageW(Some(hwnd), DEACTIVATED, WPARAM(0), LPARAM(0));
                }
            }
            return LRESULT(0);
        }
        DEACTIVATED => Event::Deactivated,
        WM_CLOSE => Event::Close,
        WM_KEYDOWN => Event::Key(w.0 as u16),
        // Alt+F4 and the like go through the default handling.
        WM_SYSKEYDOWN => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
        WM_CHAR => Event::Char(w.0 as u16),
        WM_MOUSEMOVE => {
            let (x, y) = point(l);
            Event::Move(x, y)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = point(l);
            Event::Press(x, y)
        }
        WM_LBUTTONUP => {
            let (x, y) = point(l);
            Event::Release(x, y)
        }
        WM_MOUSEWHEEL => Event::Wheel(i32::from(((w.0 >> 16) & 0xFFFF) as u16 as i16)),
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    };
    app::start_menu_event(hwnd, event);
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::{fold, rank};

    #[test]
    fn search_ignores_case_and_accents() {
        assert_eq!(fold("Configuración"), "configuracion");
        assert_eq!(rank(&fold("Configuración"), &fold("config")), Some(0));
        assert_eq!(rank(&fold("Visual Studio Code"), "code"), Some(1));
        assert_eq!(rank(&fold("Notepad++"), "pad"), Some(2));
        assert_eq!(rank(&fold("Paint"), "word"), None);
    }
}
