//! Low-level mouse hook installed only while a Muelle popup is open so
//! clicks anywhere on the screen (including non-activating windows, desktop,
//! or elevated apps where Windows skips `WM_ACTIVATE`) dismiss open menus cleanly.

use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    UI::WindowsAndMessaging::{
        CallNextHookEx, HHOOK, MSLLHOOKSTRUCT, PostMessageW, SetWindowsHookExW,
        UnhookWindowsHookEx, WH_MOUSE_LL, WM_APP, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN,
        WM_XBUTTONDOWN,
    },
};

pub(crate) const POPUP_OUTSIDE_CLICK: u32 = WM_APP + 150;

static HOOK_TARGET: AtomicIsize = AtomicIsize::new(0);

#[inline]
pub(crate) fn pack_point(pt: POINT) -> isize {
    let x = pt.x as i16 as u16 as u32;
    let y = pt.y as i16 as u16 as u32;
    ((y << 16) | x) as isize
}

#[inline]
pub(crate) fn unpack_point(lparam: isize) -> POINT {
    let raw = lparam as u32;
    POINT {
        x: (raw & 0xffff) as u16 as i16 as i32,
        y: ((raw >> 16) & 0xffff) as u16 as i16 as i32,
    }
}

pub(crate) struct PopupOutsideClickWatch {
    hook: HHOOK,
}

impl PopupOutsideClickWatch {
    /// Installs the global `WH_MOUSE_LL` listener forwarding mouse-down points to `target`.
    pub(crate) fn install(target: HWND) -> Option<Self> {
        HOOK_TARGET.store(target.0 as isize, Ordering::Release);
        // SAFETY: `WH_MOUSE_LL` is thread-bound to this UI message loop and unhooked on Drop.
        match unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0) } {
            Ok(hook) => Some(Self { hook }),
            Err(error) => {
                HOOK_TARGET.store(0, Ordering::Release);
                muelle_shell::log::line(&format!(
                    "popup outside-click hook unavailable: {error:#}"
                ));
                None
            }
        }
    }
}

impl Drop for PopupOutsideClickWatch {
    fn drop(&mut self) {
        HOOK_TARGET.store(0, Ordering::Release);
        // SAFETY: `self.hook` came from `SetWindowsHookExW` on this UI thread.
        unsafe {
            let _ = UnhookWindowsHookEx(self.hook);
        }
    }
}

unsafe extern "system" fn mouse_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        let msg = w.0 as u32;
        if matches!(
            msg,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
        ) {
            let target = HOOK_TARGET.load(Ordering::Acquire);
            if target != 0 && l.0 != 0 {
                // SAFETY: `l` points to `MSLLHOOKSTRUCT` while `code >= 0` in `WH_MOUSE_LL`.
                let pt = unsafe { (*(l.0 as *const MSLLHOOKSTRUCT)).pt };
                // SAFETY: Posts non-blocking notification to our UI window; click still proceeds.
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(target as *mut _)),
                        POPUP_OUTSIDE_CLICK,
                        WPARAM(msg as usize),
                        LPARAM(pack_point(pt)),
                    );
                }
            }
        }
    }
    // SAFETY: Standard Win32 low-level hook chain pass-through.
    unsafe { CallNextHookEx(None, code, w, l) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_packing_preserves_negative_multi_monitor_coords() {
        for pt in [
            POINT { x: 0, y: 0 },
            POINT { x: 1920, y: 1080 },
            POINT { x: -1920, y: -320 },
            POINT { x: -1, y: -1 },
            POINT { x: 3840, y: 2160 },
        ] {
            let decoded = unpack_point(pack_point(pt));
            assert_eq!(decoded.x, pt.x);
            assert_eq!(decoded.y, pt.y);
        }
    }
}
