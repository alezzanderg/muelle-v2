//! Takes the Windows key from the Start menu while Muelle has its own.
//!
//! A low-level keyboard hook watches the Windows keys. Windows opens Start
//! when a Windows key goes down and up with no other key in between, so when
//! one is released alone the hook swallows the release and sends in its
//! place an unassigned key and then the release: Windows sees a chord, not a
//! lone press, and opens nothing. The dock is told to open its own menu.
//!
//! Nothing else is blocked: Win+E, Win+D, Win+L and the rest reach Windows
//! untouched, and Ctrl+Esc still opens Windows' own Start menu.
//!
//! The hook runs on the dock's UI thread (it needs a message loop) and only
//! posts a message, so it returns within microseconds.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
            KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN,
            VK_MENU, VK_RWIN, VK_SHIFT,
        },
        WindowsAndMessaging::{
            CallNextHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED, PostMessageW,
            SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN, WM_KEYUP,
            WM_SYSKEYDOWN, WM_SYSKEYUP,
        },
    },
};

/// Posted to the dock's window when a Windows key was pressed alone.
pub const START_KEY: u32 = WM_APP + 16;

/// An unassigned virtual key (0xE8), used only to break up the lone press.
const FILLER: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

static HOOK: AtomicIsize = AtomicIsize::new(0);
static TARGET: AtomicIsize = AtomicIsize::new(0);
/// A Windows key is down.
static HELD: AtomicBool = AtomicBool::new(false);
/// Nothing else has been pressed since it went down.
static ALONE: AtomicBool = AtomicBool::new(false);

/// Starts taking the Windows key; `target` gets [`START_KEY`]. Idempotent.
pub fn install(target: HWND) {
    TARGET.store(target.0 as isize, Ordering::Relaxed);
    if HOOK.load(Ordering::Relaxed) != 0 {
        return;
    }
    // SAFETY: The hook procedure is a plain function of this module and
    // stays valid for the life of the process.
    let hook = unsafe {
        SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(on_key),
            GetModuleHandleW(None).ok().map(Into::into),
            0,
        )
    };
    match hook {
        Ok(hook) => HOOK.store(hook.0 as isize, Ordering::Relaxed),
        Err(error) => {
            muelle_shell::log::line(&format!("tecla Windows: no se pudo instalar: {error}"));
        }
    }
}

/// Gives the Windows key back to the Start menu. Idempotent.
pub fn remove() {
    let hook = HOOK.swap(0, Ordering::Relaxed);
    if hook != 0 {
        // SAFETY: The handle came from SetWindowsHookExW on this thread.
        unsafe {
            let _ = UnhookWindowsHookEx(HHOOK(hook as *mut _));
        }
    }
    HELD.store(false, Ordering::Relaxed);
    ALONE.store(false, Ordering::Relaxed);
}

fn is_windows_key(vk: u32) -> bool {
    vk == u32::from(VK_LWIN.0) || vk == u32::from(VK_RWIN.0)
}

fn modifier_down() -> bool {
    // SAFETY: Read-only key state query.
    unsafe {
        [VK_CONTROL, VK_SHIFT, VK_MENU]
            .iter()
            .any(|key| GetAsyncKeyState(i32::from(key.0)) < 0)
    }
}

fn key(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

unsafe extern "system" fn on_key(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: For HC_ACTION, `l` points at the event's KBDLLHOOKSTRUCT.
        let event = unsafe { &*(l.0 as *const KBDLLHOOKSTRUCT) };
        let injected = event.flags.0 & LLKHF_INJECTED.0 != 0;
        let message = w.0 as u32;
        let down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
        let up = message == WM_KEYUP || message == WM_SYSKEYUP;
        if !injected && is_windows_key(event.vkCode) {
            if down && !HELD.swap(true, Ordering::Relaxed) {
                // Ctrl+Win, Shift+Win... are someone else's shortcuts.
                ALONE.store(!modifier_down(), Ordering::Relaxed);
            } else if up {
                HELD.store(false, Ordering::Relaxed);
                if ALONE.swap(false, Ordering::Relaxed) {
                    let win = VIRTUAL_KEY(event.vkCode as u16);
                    let inputs = [
                        key(FILLER, KEYBD_EVENT_FLAGS(0)),
                        key(FILLER, KEYEVENTF_KEYUP),
                        key(win, KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY),
                    ];
                    // SAFETY: Synthesized key events; the hook ignores its own
                    // (they arrive flagged as injected).
                    unsafe {
                        SendInput(&inputs, size_of::<INPUT>() as i32);
                        let target = TARGET.load(Ordering::Relaxed);
                        let _ = PostMessageW(
                            Some(HWND(target as *mut _)),
                            START_KEY,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                    return LRESULT(1);
                }
            }
        } else if (down || up) && HELD.load(Ordering::Relaxed) {
            // Win+<key>: a shortcut, not a press of Start.
            ALONE.store(false, Ordering::Relaxed);
        }
    }
    // SAFETY: Passes the event on, as every hook must.
    unsafe { CallNextHookEx(None, code, w, l) }
}
