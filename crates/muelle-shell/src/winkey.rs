//! Global low-level Windows key (`VK_LWIN` / `VK_RWIN`) hook that intercepts
//! bare Start-key taps to toggle Muelle's custom Start menu while preserving all
//! `Win+<key>` system shortcuts (`Win+E`, `Win+R`, `Win+Tab`, `Win+Shift+S`, ...).

use std::{
    sync::{
        atomic::{AtomicBool, AtomicIsize, AtomicU16, AtomicU32, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::{
        LibraryLoader::GetModuleHandleW,
        Threading::{
            GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
        },
    },
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
            KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput,
            VIRTUAL_KEY, VK_A, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_LMENU, VK_LWIN, VK_MENU,
            VK_N, VK_RETURN, VK_RIGHT, VK_RMENU, VK_RWIN, VK_S, VK_SHIFT, VK_TAB, VK_UP, VK_V,
        },
        WindowsAndMessaging::{
            CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT,
            LLKHF_ALTDOWN, LLKHF_INJECTED, MSG, PM_NOREMOVE, PeekMessageW, PostMessageW,
            PostThreadMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
            WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
        },
    },
};

/// Unassigned virtual key injected to mask a bare `Win` release from Explorer's Start trigger.
const VK_MASK_UNASSIGNED: u16 = 0xE8;
/// Magic `dwExtraInfo` tag identifying synthetic keystrokes emitted by Kirlo itself.
const KIRLO_INJECTED_TAG: usize = 0x4B49_524C;
/// Internal message sent to the dedicated hook thread to reclaim top hook-chain priority.
const HOOK_REFRESH_MSG: u32 = WM_APP + 0x51;

pub const ALT_TAB_STEP: usize = 1;
pub const ALT_TAB_NAV: usize = 2;
pub const ALT_TAB_COMMIT: usize = 3;
pub const ALT_TAB_CANCEL: usize = 4;

pub const SHORTCUT_SOUND_OUTPUT: u32 = 1 << 0;
pub const SHORTCUT_CONTROL_CENTER: u32 = 1 << 1;
pub const SHORTCUT_NOTIFICATIONS: u32 = 1 << 2;
pub const SHORTCUT_SEARCH: u32 = 1 << 3;

static HOOK_HANDLE: AtomicIsize = AtomicIsize::new(0);
static TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
static TOGGLE_MSG: AtomicU32 = AtomicU32::new(0);
static ALT_TAB_MSG: AtomicU32 = AtomicU32::new(0);
static WIN_TAB_MSG: AtomicU32 = AtomicU32::new(0);
static SHORTCUT_MSG: AtomicU32 = AtomicU32::new(0);
static SHORTCUT_MASK: AtomicU32 = AtomicU32::new(0);
static INTERCEPT_ENABLED: AtomicBool = AtomicBool::new(false);
static ALT_TAB_ENABLED: AtomicBool = AtomicBool::new(false);
static WIN_TAB_ENABLED: AtomicBool = AtomicBool::new(false);
static ALT_TAB_ACTIVE: AtomicBool = AtomicBool::new(false);
static LWIN_DOWN: AtomicBool = AtomicBool::new(false);
static RWIN_DOWN: AtomicBool = AtomicBool::new(false);
static COMBO_USED: AtomicBool = AtomicBool::new(false);
static SWALLOWED_VK: AtomicU16 = AtomicU16::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AltTabOutcome {
    Pass,
    Swallow(usize, isize),
    PassAndPost(usize, isize),
}

#[derive(Default)]
struct AltTabTracker {
    enabled: bool,
    active: bool,
}

impl AltTabTracker {
    #[expect(
        clippy::too_many_arguments,
        reason = "Pure keyboard hook transition evaluator covers modifier flags explicitly"
    )]
    fn on_key(
        &mut self,
        vk: u16,
        is_down: bool,
        is_up: bool,
        injected: bool,
        alt_down: bool,
        ctrl_held: bool,
        win_held: bool,
        shift_held: bool,
    ) -> AltTabOutcome {
        if injected {
            return AltTabOutcome::Pass;
        }
        if !self.enabled {
            self.active = false;
            return AltTabOutcome::Pass;
        }
        let is_alt = vk == VK_LMENU.0 || vk == VK_RMENU.0 || vk == VK_MENU.0;
        if is_up && is_alt && self.active {
            self.active = false;
            return AltTabOutcome::PassAndPost(ALT_TAB_COMMIT, 0);
        }
        if is_down {
            if alt_down && !ctrl_held && !win_held {
                if vk == VK_TAB.0 {
                    self.active = true;
                    return AltTabOutcome::Swallow(ALT_TAB_STEP, isize::from(shift_held));
                }
                if self.active {
                    if vk == VK_LEFT.0 || vk == VK_RIGHT.0 || vk == VK_UP.0 || vk == VK_DOWN.0 {
                        return AltTabOutcome::Swallow(ALT_TAB_NAV, vk as isize);
                    }
                    if vk == VK_RETURN.0 {
                        self.active = false;
                        return AltTabOutcome::Swallow(ALT_TAB_COMMIT, 0);
                    }
                    if vk == VK_ESCAPE.0 {
                        self.active = false;
                        return AltTabOutcome::Swallow(ALT_TAB_CANCEL, 0);
                    }
                }
            } else if self.active && vk == VK_ESCAPE.0 {
                self.active = false;
                return AltTabOutcome::Swallow(ALT_TAB_CANCEL, 0);
            }
        }
        AltTabOutcome::Pass
    }
}

/// Enables or disables custom Alt+Tab interception at runtime.
pub fn set_alt_tab_enabled(enabled: bool) {
    ALT_TAB_ENABLED.store(enabled, Ordering::Release);
    if !enabled {
        ALT_TAB_ACTIVE.store(false, Ordering::Release);
    }
}

/// Synchronizes active switcher flag (e.g. when user clicks/cancels with mouse).
pub fn set_alt_tab_active(active: bool) {
    ALT_TAB_ACTIVE.store(active, Ordering::Release);
}

/// Configures the custom Alt+Tab window message delivered via the active keyboard hook.
pub fn configure_alt_tab(alt_tab_msg: u32, enabled: bool) {
    ALT_TAB_MSG.store(alt_tab_msg, Ordering::Release);
    set_alt_tab_enabled(enabled);
}

/// Enables or disables custom `Win+Tab` Task View interception at runtime.
pub fn set_win_tab_enabled(enabled: bool) {
    WIN_TAB_ENABLED.store(enabled, Ordering::Release);
    if !enabled
        && !INTERCEPT_ENABLED.load(Ordering::Acquire)
        && SHORTCUT_MASK.load(Ordering::Acquire) == 0
    {
        reset_win_state();
    }
}

/// Configures the custom `Win+Tab` Task View window message delivered via the hook.
pub fn configure_win_tab(win_tab_msg: u32, enabled: bool) {
    WIN_TAB_MSG.store(win_tab_msg, Ordering::Release);
    set_win_tab_enabled(enabled);
}

/// Updates the enabled system shortcut interception bitmask (`SHORTCUT_*`).
pub fn set_shortcut_mask(mask: u32) {
    SHORTCUT_MASK.store(mask, Ordering::Release);
    if mask == 0
        && !INTERCEPT_ENABLED.load(Ordering::Acquire)
        && !WIN_TAB_ENABLED.load(Ordering::Acquire)
    {
        reset_win_state();
    }
}

/// Configures the system shortcut message and bitmask delivered via the hook.
pub fn configure_shortcuts(shortcut_msg: u32, mask: u32) {
    SHORTCUT_MSG.store(shortcut_msg, Ordering::Release);
    set_shortcut_mask(mask);
}

fn reset_win_state() {
    LWIN_DOWN.store(false, Ordering::Release);
    RWIN_DOWN.store(false, Ordering::Release);
    COMBO_USED.store(false, Ordering::Release);
    SWALLOWED_VK.store(0, Ordering::Release);
}

/// Clears tracked modifier/Win states (e.g., on `WTS_SESSION_LOCK` / `WTS_SESSION_UNLOCK`).
pub fn reset_state() {
    reset_win_state();
    ALT_TAB_ACTIVE.store(false, Ordering::Release);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WinAction {
    Pass,
    Swallow,
    SuppressAndToggle(u16),
    SwallowAndPostWinTab,
    SwallowAndPostShortcut(u32),
}

#[derive(Default)]
struct WinKeyTracker {
    enabled: bool,
    win_tab_enabled: bool,
    shortcut_mask: u32,
    lwin_down: bool,
    rwin_down: bool,
    combo_used: bool,
    swallowed_vk: u16,
}

impl WinKeyTracker {
    const fn any_win_down(&self) -> bool {
        self.lwin_down || self.rwin_down
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Pure Win-key & shortcut transition evaluator covers modifier flags explicitly"
    )]
    fn on_key(
        &mut self,
        vk: u16,
        is_down: bool,
        is_up: bool,
        injected: bool,
        ctrl_held: bool,
        alt_held: bool,
        shift_held: bool,
        physical_lwin_down: bool,
        physical_rwin_down: bool,
    ) -> WinAction {
        if injected {
            return WinAction::Pass;
        }
        if !self.enabled && !self.win_tab_enabled && self.shortcut_mask == 0 {
            self.lwin_down = false;
            self.rwin_down = false;
            self.combo_used = false;
            self.swallowed_vk = 0;
            return WinAction::Pass;
        }
        if is_up && self.swallowed_vk != 0 && vk == self.swallowed_vk {
            self.swallowed_vk = 0;
            return WinAction::Swallow;
        }
        let any_mod = ctrl_held || alt_held || shift_held;
        if vk == VK_LWIN.0 || vk == VK_RWIN.0 {
            let is_left = vk == VK_LWIN.0;
            if is_down {
                // Heal stale Win state left behind by Win+L, UAC, fullscreen focus
                // shifts, or elevated windows whose key-up bypassed the hook.
                if is_left {
                    if !physical_rwin_down {
                        self.rwin_down = false;
                    }
                    // On a genuine fresh press inside WH_KEYBOARD_LL, GetAsyncKeyState
                    // has not yet latched LWIN as down, whereas key-repeat has it down.
                    if self.lwin_down && !physical_lwin_down {
                        self.lwin_down = false;
                        self.combo_used = false;
                    }
                } else {
                    if !physical_lwin_down {
                        self.lwin_down = false;
                    }
                    if self.rwin_down && !physical_rwin_down {
                        self.rwin_down = false;
                        self.combo_used = false;
                    }
                }
                let was_down = self.any_win_down();
                if is_left {
                    if !self.lwin_down {
                        self.lwin_down = true;
                        if !was_down {
                            self.combo_used = any_mod;
                        } else {
                            self.combo_used = true;
                        }
                    }
                } else if !self.rwin_down {
                    self.rwin_down = true;
                    if !was_down {
                        self.combo_used = any_mod;
                    } else {
                        self.combo_used = true;
                    }
                }
                return WinAction::Pass;
            }
            if is_up {
                let held_this = if is_left {
                    self.lwin_down
                } else {
                    self.rwin_down
                };
                if is_left {
                    self.lwin_down = false;
                } else {
                    self.rwin_down = false;
                }
                let lone = self.enabled && held_this && !self.any_win_down() && !self.combo_used;
                if !self.any_win_down() {
                    self.combo_used = false;
                }
                return if lone {
                    WinAction::SuppressAndToggle(vk)
                } else {
                    WinAction::Pass
                };
            }
            return WinAction::Pass;
        }
        if self.any_win_down() && is_down {
            // If Win was held before a key-down, heal any orphaned key if Win is physically up.
            if !physical_lwin_down && !physical_rwin_down {
                self.lwin_down = false;
                self.rwin_down = false;
                self.combo_used = false;
                return WinAction::Pass;
            }
            self.combo_used = true;
            if self.win_tab_enabled && vk == VK_TAB.0 && !any_mod {
                self.swallowed_vk = vk;
                return WinAction::SwallowAndPostWinTab;
            }
            if (self.shortcut_mask & SHORTCUT_SOUND_OUTPUT) != 0
                && ctrl_held
                && !alt_held
                && !shift_held
                && vk == VK_V.0
            {
                self.swallowed_vk = vk;
                return WinAction::SwallowAndPostShortcut(SHORTCUT_SOUND_OUTPUT);
            }
            if !any_mod {
                let flag = if (self.shortcut_mask & SHORTCUT_CONTROL_CENTER) != 0 && vk == VK_A.0 {
                    Some(SHORTCUT_CONTROL_CENTER)
                } else if (self.shortcut_mask & SHORTCUT_NOTIFICATIONS) != 0 && vk == VK_N.0 {
                    Some(SHORTCUT_NOTIFICATIONS)
                } else if (self.shortcut_mask & SHORTCUT_SEARCH) != 0 && vk == VK_S.0 {
                    Some(SHORTCUT_SEARCH)
                } else {
                    None
                };
                if let Some(flag) = flag {
                    self.swallowed_vk = vk;
                    return WinAction::SwallowAndPostShortcut(flag);
                }
            }
        }
        WinAction::Pass
    }
}

/// Enables or disables Windows-key interception at runtime (no hook reinstall needed).
pub fn set_enabled(enabled: bool) {
    INTERCEPT_ENABLED.store(enabled, Ordering::Release);
    if !enabled
        && !WIN_TAB_ENABLED.load(Ordering::Acquire)
        && SHORTCUT_MASK.load(Ordering::Acquire) == 0
    {
        reset_win_state();
    }
}

/// Owned `WH_KEYBOARD_LL` registration running on a dedicated, high-priority,
/// non-EcoQoS message thread so fullscreen GPU/CPU load or main-UI EcoQoS never
/// triggers `LowLevelHooksTimeout` or drops bare Windows-key presses.
pub struct WinkeyHook {
    thread_id: u32,
    worker: Option<JoinHandle<()>>,
}

impl WinkeyHook {
    /// Installs the Windows-key hook on a dedicated high-priority hook thread.
    #[must_use]
    pub fn install(target: HWND, toggle_msg: u32, enabled: bool) -> Option<Self> {
        TARGET_HWND.store(target.0 as isize, Ordering::Release);
        TOGGLE_MSG.store(toggle_msg, Ordering::Release);
        set_enabled(enabled);

        let (tx, rx) = mpsc::sync_channel::<Option<u32>>(1);
        let worker = thread::Builder::new()
            .name("kirlo-winkey-hook".into())
            .spawn(move || {
                // Keep the hook thread out of EcoQoS and at highest normal priority so
                // Windows never times out or silently unhooks us during fullscreen games.
                crate::power::set_thread_efficiency(false);
                // SAFETY: Configures priority & message queue on this dedicated worker thread.
                unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
                    let mut msg = MSG::default();
                    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                    let tid = GetCurrentThreadId();
                    let module = GetModuleHandleW(None).ok().map(Into::into);
                    let Ok(mut hook) =
                        SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard_proc), module, 0)
                    else {
                        let _ = tx.send(None);
                        return;
                    };
                    HOOK_HANDLE.store(hook.0 as isize, Ordering::Release);
                    let _ = tx.send(Some(tid));

                    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                        if msg.hwnd.0.is_null() && msg.message == HOOK_REFRESH_MSG {
                            let _ = UnhookWindowsHookEx(hook);
                            let module = GetModuleHandleW(None).ok().map(Into::into);
                            if let Ok(fresh) = SetWindowsHookExW(
                                WH_KEYBOARD_LL,
                                Some(low_level_keyboard_proc),
                                module,
                                0,
                            ) {
                                hook = fresh;
                                HOOK_HANDLE.store(hook.0 as isize, Ordering::Release);
                            } else {
                                HOOK_HANDLE.store(0, Ordering::Release);
                            }
                            continue;
                        }
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    HOOK_HANDLE.store(0, Ordering::Release);
                    let _ = UnhookWindowsHookEx(hook);
                }
            })
            .ok()?;

        match rx.recv().ok().flatten() {
            Some(thread_id) => Some(Self {
                thread_id,
                worker: Some(worker),
            }),
            None => {
                let _ = worker.join();
                None
            }
        }
    }

    /// Re-registers the hook at the front of the `WH_KEYBOARD_LL` chain (e.g.
    /// after fullscreen transitions or session unlock) in case an overlay or
    /// timeout displaced it.
    pub fn refresh(&self) {
        if self.thread_id == 0 {
            return;
        }
        // SAFETY: Asynchronous thread message to our own live hook worker.
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, HOOK_REFRESH_MSG, WPARAM(0), LPARAM(0));
        }
    }
}

impl Drop for WinkeyHook {
    fn drop(&mut self) {
        TARGET_HWND.store(0, Ordering::Release);
        if self.thread_id != 0 {
            // SAFETY: Signals our own hook worker thread to unhook and exit cleanly.
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn send_mask_key() {
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(VK_MASK_UNASSIGNED),
                    wScan: 0,
                    dwFlags: KEYBD_EVENT_FLAGS(0),
                    time: 0,
                    dwExtraInfo: KIRLO_INJECTED_TAG,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(VK_MASK_UNASSIGNED),
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: KIRLO_INJECTED_TAG,
                },
            },
        },
    ];
    // SAFETY: Well-formed INPUT slice for a harmless unassigned virtual key tap.
    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

/// Atomically emits `[0xE8 down, 0xE8 up, win_vk up]` while swallowing the raw
/// `VK_LWIN`/`VK_RWIN` key-up so Explorer sees the mask strictly before `Win` up.
fn send_masked_win_up(win_vk: u16) -> bool {
    // SAFETY: Read-only virtual-key scan mapping and atomic keyboard input batch.
    let win_scan = unsafe { MapVirtualKeyW(u32::from(win_vk), MAPVK_VK_TO_VSC) as u16 };
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(VK_MASK_UNASSIGNED),
                    wScan: 0,
                    dwFlags: KEYBD_EVENT_FLAGS(0),
                    time: 0,
                    dwExtraInfo: KIRLO_INJECTED_TAG,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(VK_MASK_UNASSIGNED),
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: KIRLO_INJECTED_TAG,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(win_vk),
                    wScan: win_scan,
                    dwFlags: KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY,
                    time: 0,
                    dwExtraInfo: KIRLO_INJECTED_TAG,
                },
            },
        },
    ];
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) == inputs.len() as u32 }
}

unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let hook = HHOOK(HOOK_HANDLE.load(Ordering::Relaxed) as *mut _);
    if code != HC_ACTION as i32 || lparam.0 == 0 {
        // SAFETY: Standard Win32 hook forwarding.
        return unsafe { CallNextHookEx(Some(hook), code, wparam, lparam) };
    }
    // SAFETY: `lparam` points to `KBDLLHOOKSTRUCT` when `code == HC_ACTION`.
    let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
    let msg = wparam.0 as u32;
    let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
    let own_injected = (kb.flags.0 & LLKHF_INJECTED.0 != 0) && kb.dwExtraInfo == KIRLO_INJECTED_TAG;
    let any_injected = kb.flags.0 & LLKHF_INJECTED.0 != 0;

    let mut alt_state = AltTabTracker {
        enabled: ALT_TAB_ENABLED.load(Ordering::Acquire),
        active: ALT_TAB_ACTIVE.load(Ordering::Acquire),
    };
    let (alt_held, ctrl_held, win_held, shift_held) = unsafe {
        (
            (kb.flags.0 & LLKHF_ALTDOWN.0) != 0 || GetAsyncKeyState(i32::from(VK_MENU.0)) < 0,
            GetAsyncKeyState(i32::from(VK_CONTROL.0)) < 0,
            GetAsyncKeyState(i32::from(VK_LWIN.0)) < 0
                || GetAsyncKeyState(i32::from(VK_RWIN.0)) < 0,
            GetAsyncKeyState(i32::from(VK_SHIFT.0)) < 0,
        )
    };
    let alt_outcome = alt_state.on_key(
        kb.vkCode as u16,
        is_down,
        is_up,
        any_injected,
        alt_held,
        ctrl_held,
        win_held,
        shift_held,
    );
    ALT_TAB_ACTIVE.store(alt_state.active, Ordering::Release);
    match alt_outcome {
        AltTabOutcome::Swallow(kind, param) => {
            let target = TARGET_HWND.load(Ordering::Acquire);
            let msg_id = ALT_TAB_MSG.load(Ordering::Acquire);
            if target != 0 && msg_id != 0 {
                // SAFETY: Asynchronous notification onto main UI thread.
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(target as *mut _)),
                        msg_id,
                        WPARAM(kind),
                        LPARAM(param),
                    );
                }
            }
            return LRESULT(1);
        }
        AltTabOutcome::PassAndPost(kind, param) => {
            let target = TARGET_HWND.load(Ordering::Acquire);
            let msg_id = ALT_TAB_MSG.load(Ordering::Acquire);
            if target != 0 && msg_id != 0 {
                // SAFETY: Asynchronous commit/close notification onto main UI thread.
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(target as *mut _)),
                        msg_id,
                        WPARAM(kind),
                        LPARAM(param),
                    );
                }
            }
        }
        AltTabOutcome::Pass => {}
    }

    let (physical_lwin_down, physical_rwin_down) = unsafe {
        (
            GetAsyncKeyState(i32::from(VK_LWIN.0)) < 0,
            GetAsyncKeyState(i32::from(VK_RWIN.0)) < 0,
        )
    };
    let mut state = WinKeyTracker {
        enabled: INTERCEPT_ENABLED.load(Ordering::Acquire),
        win_tab_enabled: WIN_TAB_ENABLED.load(Ordering::Acquire),
        shortcut_mask: SHORTCUT_MASK.load(Ordering::Acquire),
        lwin_down: LWIN_DOWN.load(Ordering::Acquire),
        rwin_down: RWIN_DOWN.load(Ordering::Acquire),
        combo_used: COMBO_USED.load(Ordering::Acquire),
        swallowed_vk: SWALLOWED_VK.load(Ordering::Acquire),
    };
    let action = state.on_key(
        kb.vkCode as u16,
        is_down,
        is_up,
        own_injected,
        ctrl_held,
        alt_held,
        shift_held,
        physical_lwin_down,
        physical_rwin_down,
    );
    LWIN_DOWN.store(state.lwin_down, Ordering::Release);
    RWIN_DOWN.store(state.rwin_down, Ordering::Release);
    COMBO_USED.store(state.combo_used, Ordering::Release);
    SWALLOWED_VK.store(state.swallowed_vk, Ordering::Release);

    match action {
        WinAction::Swallow => return LRESULT(1),
        WinAction::SuppressAndToggle(win_vk) => {
            let masked_atomically = send_masked_win_up(win_vk);
            let target = TARGET_HWND.load(Ordering::Acquire);
            let toggle_msg = TOGGLE_MSG.load(Ordering::Acquire);
            if target != 0 && toggle_msg != 0 {
                // SAFETY: Asynchronous notification onto the main UI message loop.
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(target as *mut _)),
                        toggle_msg,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            if masked_atomically {
                return LRESULT(1);
            }
        }
        WinAction::SwallowAndPostWinTab => {
            send_mask_key();
            let target = TARGET_HWND.load(Ordering::Acquire);
            let win_tab_msg = WIN_TAB_MSG.load(Ordering::Acquire);
            if target != 0 && win_tab_msg != 0 {
                // SAFETY: Asynchronous Win+Tab toggle notification onto main UI loop.
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(target as *mut _)),
                        win_tab_msg,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            return LRESULT(1);
        }
        WinAction::SwallowAndPostShortcut(flag) => {
            send_mask_key();
            let target = TARGET_HWND.load(Ordering::Acquire);
            let shortcut_msg = SHORTCUT_MSG.load(Ordering::Acquire);
            if target != 0 && shortcut_msg != 0 {
                // SAFETY: Asynchronous shortcut toggle notification onto main UI loop.
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(target as *mut _)),
                        shortcut_msg,
                        WPARAM(flag as usize),
                        LPARAM(0),
                    );
                }
            }
            return LRESULT(1);
        }
        WinAction::Pass => {}
    }
    // Always forward key-up cleanly after mask injection so Windows never sticks the Win modifier.
    // SAFETY: Standard Win32 hook forwarding.
    unsafe { CallNextHookEx(Some(hook), code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        VK_A, VK_LWIN, VK_N, VK_RWIN, VK_S, VK_TAB, VK_V,
    };

    use super::{
        SHORTCUT_CONTROL_CENTER, SHORTCUT_NOTIFICATIONS, SHORTCUT_SEARCH, SHORTCUT_SOUND_OUTPUT,
        WinAction, WinKeyTracker,
    };

    #[test]
    fn winkey_state_machine_triggers_only_on_lone_win_tap() {
        let mut tracker = WinKeyTracker {
            enabled: true,
            ..Default::default()
        };

        // Bare Left-Win down then up triggers Muelle Start.
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, true, false, false, false, false, false, true, false
            ),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, false, true, false, false, false, false, false, false
            ),
            WinAction::SuppressAndToggle(VK_LWIN.0)
        );

        // Bare Right-Win tap also triggers Muelle Start.
        assert_eq!(
            tracker.on_key(
                VK_RWIN.0, true, false, false, false, false, false, false, true
            ),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(
                VK_RWIN.0, false, true, false, false, false, false, false, false
            ),
            WinAction::SuppressAndToggle(VK_RWIN.0)
        );

        // Win + E shortcut must NOT trigger Start.
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, true, false, false, false, false, false, true, false
            ),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(
                u16::from(b'E'),
                true,
                false,
                false,
                false,
                false,
                false,
                true,
                false
            ),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(
                u16::from(b'E'),
                false,
                true,
                false,
                false,
                false,
                false,
                true,
                false
            ),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, false, true, false, false, false, false, false, false
            ),
            WinAction::Pass
        );

        // Ctrl+Win or Shift+Win held before Win down passes through.
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, true, false, false, true, false, false, true, false
            ),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, false, true, false, false, false, false, false, false
            ),
            WinAction::Pass
        );

        // Holding LWIN + RWIN as a chord counts as a combo and never double-fires.
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, true, false, false, false, false, false, true, false
            ),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(
                VK_RWIN.0, true, false, false, false, false, false, true, true
            ),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, false, true, false, false, false, false, false, true
            ),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(
                VK_RWIN.0, false, true, false, false, false, false, false, false
            ),
            WinAction::Pass
        );

        // Injected events and disabled tracker pass cleanly.
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, true, false, true, false, false, false, true, false
            ),
            WinAction::Pass
        );
        tracker.enabled = false;
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, true, false, false, false, false, false, true, false
            ),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, false, true, false, false, false, false, false, false
            ),
            WinAction::Pass
        );
    }

    #[test]
    fn win_tab_and_system_shortcuts_intercept_cleanly_without_triggering_start() {
        let mut tracker = WinKeyTracker {
            enabled: true,
            win_tab_enabled: true,
            shortcut_mask: SHORTCUT_SOUND_OUTPUT
                | SHORTCUT_CONTROL_CENTER
                | SHORTCUT_NOTIFICATIONS
                | SHORTCUT_SEARCH,
            ..Default::default()
        };
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, true, false, false, false, false, false, true, false
            ),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(
                VK_TAB.0, true, false, false, false, false, false, true, false
            ),
            WinAction::SwallowAndPostWinTab
        );
        assert_eq!(
            tracker.on_key(
                VK_TAB.0, false, true, false, false, false, false, true, false
            ),
            WinAction::Swallow
        );
        // Releasing Win after Win+Tab must not toggle Start Menu.
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, false, true, false, false, false, false, false, false
            ),
            WinAction::Pass
        );

        // Ctrl+Win+V intercepts Sound Output while bare Win+V (Clipboard) passes through.
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, true, false, false, true, false, false, true, false
            ),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(VK_V.0, true, false, false, true, false, false, true, false),
            WinAction::SwallowAndPostShortcut(SHORTCUT_SOUND_OUTPUT)
        );
        assert_eq!(
            tracker.on_key(VK_V.0, false, true, false, true, false, false, true, false),
            WinAction::Swallow
        );
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, false, true, false, false, false, false, false, false
            ),
            WinAction::Pass
        );

        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, true, false, false, false, false, false, true, false
            ),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(VK_V.0, true, false, false, false, false, false, true, false),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, false, true, false, false, false, false, false, false
            ),
            WinAction::Pass
        );

        // Win+A, Win+N, Win+S intercept cleanly without trailing Start.
        for (vk, expected) in [
            (VK_A.0, SHORTCUT_CONTROL_CENTER),
            (VK_N.0, SHORTCUT_NOTIFICATIONS),
            (VK_S.0, SHORTCUT_SEARCH),
        ] {
            assert_eq!(
                tracker.on_key(
                    VK_LWIN.0, true, false, false, false, false, false, true, false
                ),
                WinAction::Pass
            );
            assert_eq!(
                tracker.on_key(vk, true, false, false, false, false, false, true, false),
                WinAction::SwallowAndPostShortcut(expected)
            );
            assert_eq!(
                tracker.on_key(vk, false, true, false, false, false, false, true, false),
                WinAction::Swallow
            );
            assert_eq!(
                tracker.on_key(
                    VK_LWIN.0, false, true, false, false, false, false, false, false
                ),
                WinAction::Pass
            );
        }

        // Ctrl+Win+Tab does not hijack.
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, true, false, false, false, false, false, true, false
            ),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(
                VK_TAB.0, true, false, false, true, false, false, true, false
            ),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, false, true, false, false, false, false, false, false
            ),
            WinAction::Pass
        );
    }

    #[test]
    fn lock_screen_desync_heals_on_next_bare_win_tap() {
        let mut tracker = WinKeyTracker {
            enabled: true,
            ..Default::default()
        };
        // Simulate Win+L where Win+L key-ups were lost on the Secure Desktop.
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, true, false, false, false, false, false, true, false
            ),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(
                u16::from(b'L'),
                true,
                false,
                false,
                false,
                false,
                false,
                true,
                false
            ),
            WinAction::Pass
        );
        assert!(tracker.lwin_down);
        assert!(tracker.combo_used);

        // Next bare key with physical Win up heals stuck state cleanly.
        assert_eq!(
            tracker.on_key(
                u16::from(b'A'),
                true,
                false,
                false,
                false,
                false,
                false,
                false,
                false
            ),
            WinAction::Pass
        );
        assert!(!tracker.lwin_down);
        assert!(!tracker.combo_used);

        // Bare Win tap now triggers Start normally.
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, true, false, false, false, false, false, true, false
            ),
            WinAction::Pass
        );
        assert_eq!(
            tracker.on_key(
                VK_LWIN.0, false, true, false, false, false, false, false, false
            ),
            WinAction::SuppressAndToggle(VK_LWIN.0)
        );
    }

    #[test]
    fn alt_tab_state_machine_steps_navigates_and_commits_without_sticking_alt() {
        use super::{
            ALT_TAB_CANCEL, ALT_TAB_COMMIT, ALT_TAB_NAV, ALT_TAB_STEP, AltTabOutcome, AltTabTracker,
        };
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_LMENU, VK_RIGHT, VK_TAB};

        let mut tracker = AltTabTracker {
            enabled: true,
            active: false,
        };

        // Alt+Tab initiates switcher and swallows Tab.
        assert_eq!(
            tracker.on_key(VK_TAB.0, true, false, false, true, false, false, false),
            AltTabOutcome::Swallow(ALT_TAB_STEP, 0)
        );
        assert!(tracker.active);

        // Alt+Shift+Tab steps backward cleanly.
        assert_eq!(
            tracker.on_key(VK_TAB.0, true, false, false, true, false, false, true),
            AltTabOutcome::Swallow(ALT_TAB_STEP, 1)
        );

        // Arrow navigation while switcher is open.
        assert_eq!(
            tracker.on_key(VK_RIGHT.0, true, false, false, true, false, false, false),
            AltTabOutcome::Swallow(ALT_TAB_NAV, VK_RIGHT.0 as isize)
        );

        // Releasing Alt posts COMMIT AND passes the Alt-up event to Windows.
        assert_eq!(
            tracker.on_key(VK_LMENU.0, false, true, false, false, false, false, false),
            AltTabOutcome::PassAndPost(ALT_TAB_COMMIT, 0)
        );
        assert!(!tracker.active);

        // Esc cancels active switcher cleanly.
        assert_eq!(
            tracker.on_key(VK_TAB.0, true, false, false, true, false, false, false),
            AltTabOutcome::Swallow(ALT_TAB_STEP, 0)
        );
        assert_eq!(
            tracker.on_key(VK_ESCAPE.0, true, false, false, true, false, false, false),
            AltTabOutcome::Swallow(ALT_TAB_CANCEL, 0)
        );
        assert!(!tracker.active);

        // Win+Alt+Tab / Ctrl+Alt+Tab / disabled tracker never hijack.
        assert_eq!(
            tracker.on_key(VK_TAB.0, true, false, false, true, true, false, false),
            AltTabOutcome::Pass
        );
        assert_eq!(
            tracker.on_key(VK_TAB.0, true, false, false, true, false, true, false),
            AltTabOutcome::Pass
        );
    }
}
