mod flyouts;

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use thiserror::Error;
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, LPARAM, RECT, WPARAM},
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::{
            Com::CoTaskMemFree,
            Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SEM_NOOPENFILEERRORBOX, SetErrorMode},
            Threading::{
                AttachThreadInput, GetCurrentThreadId, OpenProcess, OpenProcessToken,
                PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
                KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput,
                VIRTUAL_KEY, VK_A, VK_B, VK_CONTROL, VK_D, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE,
                VK_HOME, VK_INSERT, VK_LCONTROL, VK_LEFT, VK_LWIN, VK_MENU, VK_N, VK_NEXT,
                VK_PRIOR, VK_RIGHT, VK_RWIN, VK_S, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP, VK_V, VK_W,
            },
            Shell::{
                AO_NONE, ApplicationActivationManager, Common::ITEMIDLIST,
                IApplicationActivationManager, SEE_MASK_DOENVSUBST, SEE_MASK_FLAG_NO_UI,
                SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems,
                SHParseDisplayName, ShellExecuteExW,
            },
            WindowsAndMessaging::{
                ASFW_ANY, AllowSetForegroundWindow, BringWindowToTop, FindWindowW, GWL_EXSTYLE,
                GetForegroundWindow, GetShellWindow, GetWindowLongW, GetWindowPlacement,
                GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
                PostMessageW, SHOW_WINDOW_CMD, SMTO_ABORTIFHUNG, SW_MINIMIZE, SW_RESTORE,
                SW_SHOWMAXIMIZED, SW_SHOWNORMAL, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE,
                SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SendMessageTimeoutW,
                SetForegroundWindow, SetWindowPos, ShowWindowAsync, SwitchToThisWindow,
                WINDOWPLACEMENT, WM_CLOSE, WM_NULL, WPF_RESTORETOMAXIMIZED, WS_EX_TOPMOST,
            },
        },
    },
    core::{HSTRING, PCWSTR, w},
};

#[derive(Debug, Error)]
#[error("no se pudo abrir `{id}` (código {code} del shell)")]
pub struct LaunchError {
    id: String,
    code: isize,
}

/// The dock never takes the focus, so Windows may refuse the foreground to the
/// app it starts and open it behind other windows. The click that asked for it
/// was the dock's, which lets the dock hand that right on.
/// Grants foreground activation privilege so Muelle popups and launched apps
/// reliably receive keyboard/window focus.
pub fn allow_foreground() {
    // SAFETY: No pointers; failure only means Windows keeps its default.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
}

pub fn open(id: &str) -> Result<(), LaunchError> {
    shell_execute(w!("open"), id, None)
}

/// Opens `id` with explicit command-line `arguments`.
pub fn open_with_args(id: &str, arguments: Option<&str>) -> Result<(), LaunchError> {
    shell_execute(w!("open"), id, arguments)
}

/// Opens `id` as administrator, with the UAC prompt, as the taskbar's
/// "Run as administrator" and Ctrl+Shift+click do.
pub fn open_as_admin(id: &str) -> Result<(), LaunchError> {
    shell_execute(w!("runas"), id, None)
}

/// Opens `id` as administrator with explicit command-line `arguments`.
pub fn open_as_admin_with(id: &str, arguments: Option<&str>) -> Result<(), LaunchError> {
    shell_execute(w!("runas"), id, arguments)
}

fn shell_execute(verb: PCWSTR, id: &str, arguments: Option<&str>) -> Result<(), LaunchError> {
    // Launches normally run in Muelle's shell worker/helper. Dismiss a shell
    // panel before asking the new process for focus, just as a taskbar click does.
    if let Some(panel) = flyouts::foreground() {
        let _ = flyouts::dismiss(panel);
    }
    let profile = crate::browser_profiles::Profile::parse(id);
    if crate::browser_profiles::is_profile(id) && profile.is_none() {
        return Err(LaunchError {
            id: id.to_owned(),
            code: windows::Win32::Foundation::E_INVALIDARG.0 as isize,
        });
    }
    let profile_arguments = profile.as_ref().map(|profile| {
        let mut selected = profile.arguments();
        if let Some(arguments) = arguments {
            selected.push(' ');
            selected.push_str(arguments);
        }
        selected
    });
    allow_foreground();
    // SAFETY: Suppresses system modal error popups (e.g. broken shell extensions or missing ordinals).
    unsafe {
        let _ = SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOOPENFILEERRORBOX);
    }
    let raw_target = profile
        .as_ref()
        .map_or(id, |profile| profile.executable.as_str());
    // For `shell:AppsFolder\<AUMID>` on plain `"open"` without explicit args, prefer
    // `IApplicationActivationManager::ActivateApplication` so Windows natively honors
    // UWP/MSIX manifests AND Win32 Start Menu `.lnk` WorkingDirectory + Arguments.
    if verb == w!("open")
        && profile.is_none()
        && arguments.is_none()
        && let Some(aumid) = crate::pins::strip_apps_folder(raw_target)
        && activate_app_aumid(aumid)
    {
        return Ok(());
    }
    let fallback_shortcut = (profile.is_none()
        && arguments.is_none()
        && crate::pins::strip_apps_folder(raw_target)
            .is_some_and(crate::browser_profiles::is_web_app_aumid))
    .then(|| crate::pins::kept_shortcut_for(raw_target))
    .flatten();
    let target = canonical_program_path(fallback_shortcut.as_deref().unwrap_or(raw_target));
    let file = HSTRING::from(target.as_ref());
    let arguments = profile_arguments
        .as_deref()
        .or(arguments)
        .map(HSTRING::from);
    let directory = start_folder(target.as_ref()).map(HSTRING::from);
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // A disposable caller must finish activation (including DDE) before
        // its thread exits. This does not wait for the launched app to close.
        // SEE_MASK_FLAG_NO_UI suppresses shell error dialogs without hiding UAC prompts.
        // SEE_MASK_DOENVSUBST expands `%VAR%` tokens in target paths and directories.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI | SEE_MASK_DOENVSUBST,
        lpVerb: verb,
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: arguments
            .as_ref()
            .map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr())),
        lpDirectory: directory
            .as_ref()
            .map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: The strings live for the duration of the call.
    match unsafe { ShellExecuteExW(&mut request) } {
        Ok(()) => Ok(()),
        Err(error) => {
            if verb == w!("open") && id.to_ascii_lowercase().starts_with("shell:") {
                request.lpVerb = PCWSTR::null();
                // SAFETY: Retry default verb for shell namespace items (`shell:AppsFolder\...`).
                if unsafe { ShellExecuteExW(&mut request) }.is_ok() {
                    return Ok(());
                }
            }
            Err(LaunchError {
                id: id.to_owned(),
                code: error.code().0 as isize,
            })
        }
    }
}

/// Activates an AppsFolder AUMID natively via `IApplicationActivationManager`.
fn activate_app_aumid(aumid: &str) -> bool {
    use windows::Win32::System::Com::{
        CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    // SAFETY: Standard COM activation on an AUMID; cleans up COM if we initialized it.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let ok = CoCreateInstance::<_, IApplicationActivationManager>(
            &ApplicationActivationManager,
            None,
            CLSCTX_LOCAL_SERVER,
        )
        .and_then(|mgr| mgr.ActivateApplication(&HSTRING::from(aumid), PCWSTR::null(), AO_NONE))
        .is_ok();
        if init.is_ok() {
            CoUninitialize();
        }
        ok
    }
}

/// Restores the on-disk casing of an absolute executable path without
/// following symlinks, junctions, or execution aliases (upstream v0.1.48 PR #302).
///
/// Dock IDs are lowercased for deduplication (`tracker::normalize_id`).
/// Windows passes `lpFile`'s casing through to `GetModuleFileNameW`, so apps
/// that hash or check their own executable path case-sensitively treat a
/// lowercased launch as a separate instance or misread relative paths.
#[must_use]
pub(crate) fn canonical_program_path(program: &str) -> std::borrow::Cow<'_, str> {
    if !crate::tracker::is_program(program) {
        return std::borrow::Cow::Borrowed(program);
    }
    resolve_disk_casing(program)
        .map_or(std::borrow::Cow::Borrowed(program), std::borrow::Cow::Owned)
}

fn resolve_disk_casing(path: &str) -> Option<String> {
    use std::path::{Component, Path, Prefix};
    use windows::Win32::Storage::FileSystem::{FindClose, FindFirstFileW, WIN32_FIND_DATAW};

    let mut resolved = String::with_capacity(path.len());
    let mut components = Path::new(path).components();
    match components.next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(drive) => {
                resolved.push((drive as char).to_ascii_uppercase());
                resolved.push(':');
            }
            _ => return None,
        },
        _ => return None,
    }
    match components.next()? {
        Component::RootDir => resolved.push('\\'),
        _ => return None,
    }
    for component in components {
        let Component::Normal(segment) = component else {
            return None;
        };
        if !resolved.ends_with('\\') {
            resolved.push('\\');
        }
        let segment = segment.to_str()?;
        let keep = resolved.len();
        resolved.push_str(segment);
        let query = HSTRING::from(&resolved);
        let mut data = WIN32_FIND_DATAW::default();
        // SAFETY: `query` lives for the call and `handle` is closed below.
        let handle = unsafe { FindFirstFileW(PCWSTR(query.as_ptr()), &mut data) }.ok()?;
        // SAFETY: `handle` was just returned by `FindFirstFileW`.
        let _ = unsafe { FindClose(handle) };
        let len = data
            .cFileName
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(data.cFileName.len());
        let name = String::from_utf16(&data.cFileName[..len]).ok()?;
        resolved.truncate(keep);
        resolved.push_str(&name);
    }
    Some(resolved)
}

/// The working folder ("Start in") a program or shortcut starts in when Kirlo
/// opens it: honors `.lnk` `WorkingDirectory` (e.g. OBS Studio, Epic Games),
/// falling back to the target `.exe`'s parent folder so relative data/DLL
/// lookups never fail by inheriting Kirlo's own working directory.
#[must_use]
fn start_folder(target: &str) -> Option<String> {
    use std::path::Path;
    if target.starts_with("shell:")
        || target.starts_with("ms-settings:")
        || target.starts_with("::")
        || target.contains("://")
    {
        return None;
    }
    let path = Path::new(target);
    if crate::tracker::is_shortcut(target) {
        if let Some(dir) = crate::pins::link_working_dir(path) {
            return Some(dir);
        }
        if let Some(exe) = crate::pins::link_target(path) {
            let parent = Path::new(&exe).parent()?;
            if parent.is_dir() {
                return Some(parent.to_string_lossy().into_owned());
            }
        }
        return None;
    }
    let parent = path.parent()?;
    parent
        .is_dir()
        .then(|| parent.to_string_lossy().into_owned())
}

/// Opens `files` with the executable `app`.
pub fn open_with(app: &str, files: &[String]) -> Result<(), LaunchError> {
    let arguments: Vec<String> = files
        .iter()
        .map(|file| crate::command_line::quote(file))
        .collect();
    shell_execute(w!("open"), app, Some(&arguments.join(" ")))
}

/// `true` if the window in front belongs to a program running as
/// administrator (Task Manager, an admin terminal, an installer), or to one
/// the dock cannot even inspect, which is never less privileged.
fn foreground_is_elevated() -> bool {
    // SAFETY: Read-only queries on the foreground window.
    let pid = unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(window, Some(&mut pid));
        pid
    };
    process_is_elevated(pid)
}

/// See [`foreground_is_elevated`].
#[must_use]
pub fn process_is_elevated(pid: u32) -> bool {
    // SAFETY: Read-only queries; both handles are closed before returning.
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return true;
        };
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token).is_ok();
        let _ = CloseHandle(process);
        if !opened {
            return true;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = 0u32;
        let read = GetTokenInformation(
            token,
            TokenElevation,
            Some((&raw mut elevation).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(token);
        !read || elevation.TokenIsElevated != 0
    }
}

fn is_extended_vk(vk: VIRTUAL_KEY) -> bool {
    matches!(
        vk,
        VK_LWIN
            | VK_RWIN
            | VK_LEFT
            | VK_RIGHT
            | VK_UP
            | VK_DOWN
            | VK_HOME
            | VK_END
            | VK_INSERT
            | VK_DELETE
            | VK_PRIOR
            | VK_NEXT
    )
}

pub(crate) fn any_modifier_held() -> bool {
    // SAFETY: Read-only key state checks.
    unsafe {
        GetAsyncKeyState(i32::from(VK_CONTROL.0)) < 0
            || GetAsyncKeyState(i32::from(VK_MENU.0)) < 0
            || GetAsyncKeyState(i32::from(VK_SHIFT.0)) < 0
    }
}

/// Presses the given keys together and releases them.
///
/// Windows drops simulated input aimed at a program running as administrator
/// (UIPI), so with one in front the Windows key did nothing. In that case the
/// dock first takes the focus itself, which it may because the user just
/// clicked it, and the keys then go to an ordinary process.
fn tap(keys: &[VIRTUAL_KEY]) {
    if foreground_is_elevated() {
        // SAFETY: Looks up the dock's own window and focuses it.
        unsafe {
            if let Ok(dock) = FindWindowW(crate::dock_link::DOCK_WINDOW_CLASS, None) {
                bring_to_front(dock, false);
            }
        }
    }
    let key = |vk: VIRTUAL_KEY, base_flags: KEYBD_EVENT_FLAGS| {
        // SAFETY: Read-only virtual-key scan mapping.
        let scan = unsafe { MapVirtualKeyW(u32::from(vk.0), MAPVK_VK_TO_VSC) as u16 };
        let flags = if is_extended_vk(vk) {
            base_flags | KEYEVENTF_EXTENDEDKEY
        } else {
            base_flags
        };
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: scan,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        }
    };
    let inputs: Vec<INPUT> = keys
        .iter()
        .map(|&vk| key(vk, KEYBD_EVENT_FLAGS(0)))
        .chain(keys.iter().rev().map(|&vk| key(vk, KEYEVENTF_KEYUP)))
        .collect();
    // SAFETY: The array lives for the duration of the call.
    unsafe {
        SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

/// Opens the Windows Start menu, exactly as the Windows key does.
pub fn open_start_menu() {
    tap(&[VK_LWIN]);
}

/// Opens the Windows 11 quick settings panel (network, volume, battery): Win+A.
pub fn open_quick_settings() {
    tap(&[VK_LWIN, VK_A]);
}

/// Opens the notification center and calendar: Win+N on Windows 11. Windows
/// 10 keeps notifications in the Action Center, which is Win+A there.
pub fn open_notifications() {
    if crate::system::is_windows_11() {
        tap(&[VK_LWIN, VK_N]);
    } else {
        tap(&[VK_LWIN, VK_A]);
    }
}

/// Sends `Escape` to close a transiently opened Windows shell flyout only when
/// that flyout still owns foreground and no modifier (`Ctrl`/`Alt`/`Shift`) is held.
pub(crate) fn dismiss_active_popup() {
    let _ = flyouts::dismiss_current();
}

/// Windows Search, as the taskbar's search button: Win+S.
pub fn open_search() {
    tap(&[VK_LWIN, VK_S]);
}

/// Task View (open windows and virtual desktops): Win+Tab.
pub fn open_task_view() {
    tap(&[VK_LWIN, VK_TAB]);
}

/// The Widgets board: Win+W.
pub fn open_widgets() {
    tap(&[VK_LWIN, VK_W]);
}

/// The sound output page of quick settings (Windows 11 22H2+): Win+Ctrl+V.
/// Windows 10 has no shortcut for its volume flyout, so it opens the sound
/// page of Settings instead.
pub fn open_sound() {
    if crate::system::is_windows_11() {
        tap(&[VK_LWIN, VK_LCONTROL, VK_V]);
    } else {
        let _ = open("ms-settings:sound");
    }
}

/// Opens the Windows Bluetooth settings page.
pub fn open_bluetooth() {
    let _ = open("ms-settings:bluetooth");
}

/// Power & battery in Settings (Power & sleep on Windows 10), as clicking the
/// battery on macOS shows its power options (issue #55).
pub fn open_power_settings() {
    let _ = open("ms-settings:powersleep");
}

/// Opens Windows' Ethernet settings page directly (Settings -> Network & internet -> Ethernet).
pub fn open_ethernet_settings() {
    let _ = open("ms-settings:network-ethernet");
}

/// The list of available networks, as the Wi-Fi icon shows it on macOS,
/// instead of all of quick settings (which the control center icon already
/// opens, issue #55). Falls back to Wi-Fi Settings before Quick Settings.
pub fn open_network_list() {
    if open("ms-availablenetworks:").is_err() && open("ms-settings:network-wifi").is_err() {
        open_quick_settings();
    }
}

/// Shows the desktop, or brings the windows back: what the taskbar's corner
/// button does (Win+D).
pub fn show_desktop() {
    tap(&[VK_LWIN, VK_D]);
}

/// How long the taskbar takes to put the focus on its notification area.
const HIDDEN_ICONS_DELAY: Duration = Duration::from_millis(250);
/// How long Win+B may take to give the taskbar the focus at all; past it the
/// key that opens the flyout is not sent, since it would reach another app.
const HIDDEN_ICONS_FOCUS_WAIT: Duration = Duration::from_millis(800);
/// How long the flyout is kept under the arrow while Windows finishes
/// opening it (it may place it again during its animation).
const HIDDEN_ICONS_HOLD: Duration = Duration::from_millis(1200);
/// Space between the menu bar and the flyout, in physical pixels.
const HIDDEN_ICONS_GAP: i32 = 6;
/// The hidden-icons flyout: Windows 11, then Windows 10.
const OVERFLOW_CLASSES: [PCWSTR; 2] = [
    w!("TopLevelWindowForOverflowXamlIsland"),
    w!("NotifyIconOverflowWindow"),
];

/// The notification area's hidden icons, the taskbar's "^" button: Win+B
/// moves the focus to that button and Space opens it. Not Enter: the button
/// opens on Enter's key-down, the flyout then puts the focus on its first
/// icon, and Enter's key-up started that app (issue #52). Space opens it on
/// its key-up, once the key is over. The taskbar itself
/// stays invisible while Muelle runs; only its flyout shows.
///
/// Windows opens the flyout at the bottom of the screen, above where the
/// taskbar would be, so it is then moved under the arrow that opened it:
/// `anchor` is the arrow's centre and the bottom of the menu bar.
///
/// A second click closes it, as with the taskbar's own button. Win+B with the
/// flyout open would instead move the focus, and the pointer, to its first
/// icon.
pub fn toggle_hidden_icons(anchor: (i32, i32)) {
    let was_open = OVERFLOW_OPEN_AT_PRESS.swap(false, Ordering::Relaxed);
    if let Some(flyout) = open_overflow() {
        // SAFETY: Focuses the flyout so that Escape reaches it and not the
        // app the user was working in.
        unsafe {
            if GetForegroundWindow() != flyout {
                bring_to_front(flyout, false);
            }
            if GetForegroundWindow() == flyout {
                tap(&[VK_ESCAPE]);
            }
        }
        return;
    }
    if was_open {
        // The press itself already dismissed it.
        return;
    }
    // Win+B gives the hidden taskbar the focus on purpose: the dock must
    // leave it there until Enter has opened the flyout.
    OPENING_HIDDEN_ICONS.store(true, Ordering::Relaxed);
    tap(&[VK_LWIN, VK_B]);
    let pressed = Instant::now();
    // The rest waits on its own short-lived thread so the dock never sleeps.
    std::thread::spawn(move || {
        // Space goes only to the taskbar: in any other window it would press
        // whatever has the focus there.
        // SAFETY: Read-only lookup of the foreground window.
        while !crate::taskbar::is_taskbar(unsafe { GetForegroundWindow() }) {
            if pressed.elapsed() >= HIDDEN_ICONS_FOCUS_WAIT {
                OPENING_HIDDEN_ICONS.store(false, Ordering::Relaxed);
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(HIDDEN_ICONS_DELAY.saturating_sub(pressed.elapsed()));
        tap(&[VK_SPACE]);
        let until = Instant::now() + HIDDEN_ICONS_HOLD;
        while Instant::now() < until {
            if let Some(flyout) = open_overflow() {
                keep_under(flyout, anchor);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        OPENING_HIDDEN_ICONS.store(false, Ordering::Relaxed);
    });
}

/// From Win+B until the hidden-icons flyout has had time to open.
static OPENING_HIDDEN_ICONS: AtomicBool = AtomicBool::new(false);

/// Whether the taskbar has the focus because Muelle is opening its
/// hidden-icons flyout (see `toggle_hidden_icons`).
#[must_use]
pub fn opening_hidden_icons() -> bool {
    OPENING_HIDDEN_ICONS.load(Ordering::Relaxed)
}

/// Gives the focus to the first of `windows` (front to back) that is on
/// screen, or to the desktop when none is, as a click on it would.
pub fn focus_front_or_desktop(windows: &[isize]) {
    // SAFETY: Read-only checks and one focus request; they have no effect on
    // a window that is gone, or when Windows refuses the request.
    unsafe {
        let front = windows
            .iter()
            .map(|&raw| HWND(raw as *mut _))
            .find(|&hwnd| {
                IsWindowVisible(hwnd).as_bool()
                    && !IsIconic(hwnd).as_bool()
                    && !crate::tracker::is_cloaked(hwnd)
            })
            .unwrap_or_else(|| GetShellWindow());
        if !front.is_invalid() {
            bring_to_front(front, true);
        }
    }
}

/// Whether the hidden-icons flyout was open when the mouse button went down
/// on the menu bar: if that press dismissed it, the click must not reopen it.
static OVERFLOW_OPEN_AT_PRESS: AtomicBool = AtomicBool::new(false);

/// Call on mouse-button down over the menu bar, before its click.
pub fn note_menu_bar_press() {
    OVERFLOW_OPEN_AT_PRESS.store(open_overflow().is_some(), Ordering::Relaxed);
}

/// The hidden-icons flyout, if it is open.
fn open_overflow() -> Option<HWND> {
    OVERFLOW_CLASSES.iter().find_map(|&class| {
        // SAFETY: Read-only window lookups.
        unsafe {
            FindWindowW(class, None)
                .ok()
                .filter(|&window| IsWindowVisible(window).as_bool())
        }
    })
}

/// Moves `flyout` (keeping its size) so it hangs centred under `anchor`,
/// inside the primary monitor. Does nothing once it is there.
fn keep_under(flyout: HWND, (center, top): (i32, i32)) {
    let Some(monitor) = crate::system::primary_monitor() else {
        return;
    };
    let mut rect = RECT::default();
    // SAFETY: `rect` is a valid out parameter.
    if unsafe { GetWindowRect(flyout, &mut rect) }.is_err() {
        return;
    }
    let width = rect.right - rect.left;
    let screen = monitor.screen;
    let left = (center - width / 2).clamp(
        screen.left + HIDDEN_ICONS_GAP,
        (screen.right - HIDDEN_ICONS_GAP - width).max(screen.left),
    );
    let top = top + HIDDEN_ICONS_GAP;
    if (rect.left, rect.top) == (left, top) {
        return;
    }
    // SAFETY: Moves a window of the same user session; its size and
    // z-order stay as Windows set them.
    unsafe {
        let _ = SetWindowPos(
            flyout,
            None,
            left,
            top,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        );
    }
}

pub fn reveal(path: &str) -> Result<(), LaunchError> {
    let program = crate::browser_profiles::program(path);
    let path = program.as_deref().unwrap_or(path);
    if let Some(panel) = flyouts::foreground() {
        let _ = flyouts::dismiss(panel);
    }
    with_reveal_item(path, |item| {
        allow_foreground();
        // The shell worker initializes COM. With no child array this opens
        // the parent and selects the item, including a drive root in This PC.
        unsafe { SHOpenFolderAndSelectItems(item, None, 0) }
    })
    .map_err(|error| LaunchError {
        id: path.to_owned(),
        code: error.code().0 as isize,
    })
}

fn with_reveal_item(
    path: &str,
    select: impl FnOnce(*const ITEMIDLIST) -> windows::core::Result<()>,
) -> windows::core::Result<()> {
    if path.is_empty() || path.contains('\0') {
        return Err(windows::Win32::Foundation::E_INVALIDARG.into());
    }
    struct Item(*mut ITEMIDLIST);
    impl Drop for Item {
        fn drop(&mut self) {
            unsafe { CoTaskMemFree(Some(self.0.cast())) };
        }
    }
    let mut item = Item(std::ptr::null_mut());
    // Pass the actual path, not Explorer's separate command-line grammar.
    // Item owns the shell allocation even if parsing/selection fails.
    unsafe { SHParseDisplayName(&HSTRING::from(path), None, &mut item.0, 0, None) }?;
    select(item.0)
}

/// Asks the windows to close, as the close button does; each app can prompt
/// the user to save changes.
pub fn close(windows: &[isize]) {
    for &hwnd in windows {
        // SAFETY: Only a message is sent; if the window no longer exists, the call has no effect.
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

/// Brings an app's windows to the foreground. `windows` is ordered from front
/// to back; the first window receives focus.
///
/// If all windows are minimized, restores only the first one, as macOS does.
/// Chooses the idempotent restore command for an iconic window so a window
/// minimized from maximized state never toggles back to normal size even if a
/// second restore message arrives.
#[must_use]
const fn restore_cmd_for_placement_flags(flags: u32) -> SHOW_WINDOW_CMD {
    if flags & WPF_RESTORETOMAXIMIZED.0 != 0 {
        SW_SHOWMAXIMIZED
    } else {
        SW_RESTORE
    }
}

/// Brings one of Kirlo's own windows (e.g. Start Menu over a fullscreen app)
/// into the foreground reliably via temporary thread-input attachment.
pub fn focus_own_window(hwnd: HWND) -> bool {
    // SAFETY: Caller passes a live top-level Kirlo window; never calls restore.
    unsafe { force_bring_to_front(hwnd, false) }
}

pub fn activate(windows: &[isize]) {
    if let Some(panel) = flyouts::foreground() {
        let panel = panel.0 as isize;
        let windows = windows.to_vec();
        // A panel may lock activation during its close animation. Wait only on
        // this short-lived worker; the UI and the restore flight keep running.
        if let Err(error) = std::thread::Builder::new()
            .name("muelle-dismiss-panel".into())
            .spawn(move || {
                let _ = flyouts::dismiss(HWND(panel as *mut _));
                // Restoration still works if Windows refuses dismissal/focus.
                // Request activation once, respecting its normal foreground lock.
                activate_with(&windows, |front, allow_switch| unsafe {
                    bring_to_front(front, allow_switch)
                });
            })
        {
            crate::log::line(&format!("cerrar panel de Windows: {error}"));
        }
        return;
    }
    activate_with(windows, |front, allow_switch| {
        // SAFETY: The activation helper validates the handle before calling us.
        unsafe { bring_to_front(front, allow_switch) }
    });
}

/// Brings a window selected from a keyboard/mouse switcher (`Alt+Tab` or `Win+Tab`)
/// reliably into foreground even when Windows' foreground lock or thread input
/// separation would reject plain `SetForegroundWindow`.
pub fn activate_switched(windows: &[isize]) {
    if let Some(panel) = flyouts::foreground() {
        let _ = flyouts::dismiss(panel);
    }
    allow_foreground();
    activate_with(windows, |front, allow_switch| {
        // SAFETY: `activate_with` verifies `front` is a live visible HWND.
        unsafe { force_bring_to_front(front, allow_switch) }
    });
}

/// Attaches foreground input queue briefly so `Alt+Tab` / `Win+Tab` commits
/// activate background, Electron, UWP, or cross-desktop windows as reliably as a mouse click.
///
/// Never calls `ShowWindowAsync(SW_RESTORE)` here — restoration happens once in
/// `activate_with` using `SW_SHOWMAXIMIZED` when `WPF_RESTORETOMAXIMIZED` is set,
/// preventing double-restore from shrinking maximized windows back to normal size.
unsafe fn force_bring_to_front(hwnd: HWND, allow_switch_fallback: bool) -> bool {
    // SAFETY: Validated HWND; thread attachments are always paired and detached.
    unsafe {
        let fg = GetForegroundWindow();
        let our_tid = GetCurrentThreadId();
        let fg_tid = if !fg.is_invalid() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let target_tid = GetWindowThreadProcessId(hwnd, None);
        let attached_fg =
            fg_tid != 0 && fg_tid != our_tid && AttachThreadInput(our_tid, fg_tid, true).as_bool();
        let attached_target = target_tid != 0
            && target_tid != our_tid
            && target_tid != fg_tid
            && AttachThreadInput(our_tid, target_tid, true).as_bool();

        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let _ = BringWindowToTop(hwnd);
        let mut ok = SetForegroundWindow(hwnd).as_bool();
        if (!ok || GetForegroundWindow() != hwnd) && allow_switch_fallback {
            SwitchToThisWindow(hwnd, true);
            ok = SetForegroundWindow(hwnd).as_bool() || GetForegroundWindow() == hwnd;
        }

        if attached_target {
            let _ = AttachThreadInput(our_tid, target_tid, false);
        }
        if attached_fg {
            let _ = AttachThreadInput(our_tid, fg_tid, false);
        }
        ok
    }
}

fn activate_with(windows: &[isize], request_focus: impl FnOnce(HWND, bool) -> bool) {
    let handles = || windows.iter().map(|&raw| HWND(raw as *mut _));
    // SAFETY: Requests targeting another process are queued, so its hung UI
    // cannot block the dock. Calls on a closed window fail without effect.
    unsafe {
        let valid = |hwnd: HWND| IsWindow(Some(hwnd)).as_bool() && IsWindowVisible(hwnd).as_bool();
        let Some(front) = handles()
            .find(|&hwnd| {
                valid(hwnd) && !IsIconic(hwnd).as_bool() && !crate::tracker::is_cloaked(hwnd)
            })
            .or_else(|| handles().find(|&hwnd| valid(hwnd) && !IsIconic(hwnd).as_bool()))
            .or_else(|| handles().find(|&hwnd| valid(hwnd)))
        else {
            return;
        };
        let iconic = IsIconic(front).as_bool();
        let cloaked = crate::tracker::is_cloaked(front);
        if iconic {
            let mut wp = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            let cmd = if GetWindowPlacement(front, &mut wp).is_ok() {
                restore_cmd_for_placement_flags(wp.flags.0)
            } else {
                SW_RESTORE
            };
            if !ShowWindowAsync(front, cmd).as_bool() {
                // As in native Alt+Tab, this also restores elevated applications.
                SwitchToThisWindow(front, true);
            }
        } else if cloaked {
            // Never send SW_RESTORE to a non-iconic cloaked window (e.g. a maximized
            // window on another virtual desktop): SW_RESTORE would un-maximize/shrink it.
            SwitchToThisWindow(front, true);
        }
        // Restoration and focus are separate requests. Avoid SwitchToThisWindow
        // fallback right after queuing SW_RESTORE on an iconic window so we never
        // deliver a second SC_RESTORE that un-maximizes the window.
        let allow_switch_fallback = !iconic && !cloaked;
        if !request_focus(front, allow_switch_fallback) {
            return;
        }
        // Foreground activation is asynchronous across input queues. Wait
        // briefly for it to settle; never stack background peers on refusal.
        if SendMessageTimeoutW(
            front,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            100,
            None,
        )
        .0 == 0
        {
            return;
        }
        stack_group_behind(front, windows, || GetForegroundWindow());
    }
}

/// Requests focus cleanly; if Windows' foreground lock rejects plain
/// `SetForegroundWindow` (e.g. clicking a `WS_EX_NOACTIVATE` dock icon while
/// a browser/YouTube window holds focus), falls back to thread-input attach.
unsafe fn bring_to_front(hwnd: HWND, allow_switch_fallback: bool) -> bool {
    // SAFETY: Validated live HWND; `force_bring_to_front` pairs every attach/detach.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        if SetForegroundWindow(hwnd).as_bool() && GetForegroundWindow() == hwnd {
            return true;
        }
        force_bring_to_front(hwnd, allow_switch_fallback)
    }
}

/// Stack peers beneath the confirmed foreground window, never above it.
/// This also keeps all peers behind the next app when native Alt+Tab wins.
fn stack_group_behind(front: HWND, windows: &[isize], foreground: impl Fn() -> HWND) {
    // SAFETY: Read-only checks and queued positioning of live top-level windows.
    unsafe {
        if foreground() != front || GetWindowLongW(front, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0
        {
            return;
        }
        let mut previous = front;
        for &raw in windows {
            let hwnd = HWND(raw as *mut _);
            if foreground() != front {
                break;
            }
            if hwnd == front
                || !IsWindow(Some(hwnd)).as_bool()
                || !IsWindowVisible(hwnd).as_bool()
                || IsIconic(hwnd).as_bool()
                || crate::tracker::is_cloaked(hwnd)
                || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0
            {
                continue;
            }
            if SetWindowPos(
                hwnd,
                Some(previous),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS,
            )
            .is_ok()
            {
                previous = hwnd;
            }
        }
    }
}

/// Minimizes an app's windows, as clicking the active app's taskbar button
/// does. Asynchronous, so an app that is not responding cannot block the dock.
pub fn minimize(windows: &[isize]) {
    for &raw in windows {
        let hwnd = HWND(raw as *mut _);
        // SAFETY: Calls on another window; they fail without effect if it is gone.
        unsafe {
            if IsWindowVisible(hwnd).as_bool()
                && !IsIconic(hwnd).as_bool()
                && !crate::tracker::is_cloaked(hwnd)
            {
                let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_resolves_drive_roots_and_files_without_an_explorer_command_line()
    -> Result<(), Box<dyn std::error::Error>> {
        use windows::Win32::{
            System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            UI::Shell::SHGetPathFromIDListW,
        };
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        }
        struct Com;
        impl Drop for Com {
            fn drop(&mut self) {
                unsafe {
                    CoUninitialize();
                }
            }
        }
        let _com = Com;
        let root = format!("{}\\", std::env::var("SystemDrive")?);
        for path in [std::path::PathBuf::from(root), std::env::current_exe()?] {
            with_reveal_item(&path.to_string_lossy(), |item| {
                let mut actual = [0u16; 260];
                assert!(unsafe { SHGetPathFromIDListW(item, &mut actual) }.as_bool());
                let length = actual
                    .iter()
                    .position(|&unit| unit == 0)
                    .unwrap_or(actual.len());
                let actual = std::path::PathBuf::from(String::from_utf16_lossy(&actual[..length]));
                assert_eq!(
                    std::fs::canonicalize(actual).ok(),
                    std::fs::canonicalize(&path).ok()
                );
                Ok(())
            })?;
        }
        assert!(
            with_reveal_item("", |_| panic!("invalid input must not reach selection")).is_err()
        );
        Ok(())
    }

    use windows::{
        Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, EnumWindows, HWND_TOP, HWND_TOPMOST, SW_SHOWNOACTIVATE,
            ShowWindow, WS_EX_TOOLWINDOW, WS_OVERLAPPEDWINDOW,
        },
        core::BOOL,
    };

    struct Desktop {
        windows: Vec<HWND>,
    }

    impl Desktop {
        fn new() -> windows::core::Result<Self> {
            let mut desktop = Self {
                windows: Vec::new(),
            };
            // Only test-owned windows are moved or activated. The third covers
            // both side-by-side peers, like a maximized browser.
            for (index, (x, width)) in [(40, 240), (280, 240), (40, 480)].into_iter().enumerate() {
                let hwnd = unsafe {
                    CreateWindowExW(
                        WS_EX_TOOLWINDOW,
                        w!("STATIC"),
                        &HSTRING::from(format!("Muelle stacking test {index}")),
                        WS_OVERLAPPEDWINDOW,
                        x,
                        40,
                        width,
                        240,
                        None,
                        None,
                        None,
                        None,
                    )?
                };
                desktop.windows.push(hwnd);
                unsafe {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
            }
            Ok(desktop)
        }

        fn order(&self) -> windows::core::Result<Vec<isize>> {
            unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> BOOL {
                // SAFETY: The vector outlives the synchronous enumeration.
                unsafe {
                    (*(data.0 as *mut Vec<isize>)).push(hwnd.0 as isize);
                }
                true.into()
            }
            let mut order: Vec<isize> = Vec::new();
            unsafe {
                EnumWindows(Some(collect), LPARAM(&raw mut order as isize))?;
            }
            order.retain(|raw| self.windows.iter().any(|hwnd| hwnd.0 as isize == *raw));
            Ok(order)
        }
    }

    impl Drop for Desktop {
        fn drop(&mut self) {
            unsafe {
                for &hwnd in &self.windows {
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
    }

    #[test]
    #[ignore = "requires a Windows desktop; cloaks only a test-owned window without taking focus"]
    fn native_workspace_activation_prefers_visible_peers_and_preserves_background_cloaks()
    -> windows::core::Result<()> {
        use std::cell::Cell;
        use windows::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};

        let desktop = Desktop::new()?;
        let [cloaked, visible, _] = desktop.windows[..] else {
            unreachable!("three test windows");
        };
        let cloak = windows::core::BOOL::from(true);
        // SAFETY: Only the fixture's own window is cloaked, never user apps.
        unsafe {
            DwmSetWindowAttribute(
                cloaked,
                DWMWA_CLOAK,
                (&raw const cloak).cast(),
                size_of::<windows::core::BOOL>() as u32,
            )?;
        }
        assert!(crate::tracker::is_cloaked(cloaked));
        let group = [cloaked.0 as isize, visible.0 as isize];
        let selected = Cell::new(HWND::default());
        activate_with(&group, |target, _| {
            selected.set(target);
            false // Record the request without changing the user's foreground.
        });
        assert_eq!(selected.get(), visible);
        activate_with(&group[..1], |target, _| {
            selected.set(target);
            false
        });
        assert_eq!(
            selected.get(),
            cloaked,
            "a remote-only window remains activatable"
        );
        let before = desktop.order()?;
        stack_group_behind(visible, &group, || visible);
        assert_eq!(desktop.order()?, before, "do not reposition a cloaked peer");
        minimize(&group[..1]);
        assert!(!unsafe { IsIconic(cloaked) }.as_bool());
        assert!(crate::tracker::is_cloaked(cloaked));
        Ok(())
    }

    #[test]
    #[ignore = "Requires a Windows desktop; briefly restores only a test-owned window"]
    fn native_minimized_window_restores_even_when_the_focus_request_is_refused()
    -> windows::core::Result<()> {
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SW_SHOWMINNOACTIVE,
        };
        let desktop = Desktop::new()?;
        let target = desktop.windows[0];
        // SAFETY: Minimize only a window this fixture owns without activating it.
        unsafe {
            let _ = ShowWindow(target, SW_SHOWMINNOACTIVE);
        }
        assert!(unsafe { IsIconic(target) }.as_bool());
        activate_with(&[target.0 as isize], |_, _| false);
        let deadline = Instant::now() + Duration::from_millis(300);
        let mut message = MSG::default();
        // SAFETY: Drain this test thread's queue so asynchronous restoration
        // can complete. All windows are destroyed by the fixture afterwards.
        while unsafe { IsIconic(target) }.as_bool() && Instant::now() < deadline {
            unsafe {
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&message);
                }
            }
            std::thread::yield_now();
        }
        assert!(!unsafe { IsIconic(target) }.as_bool());
        Ok(())
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop; positions only test-owned windows"]
    fn native_group_should_not_restack_after_foreground_changes() -> windows::core::Result<()> {
        let desktop = Desktop::new()?;
        let [left, right, cover] = desktop.windows[..] else {
            unreachable!("three test windows");
        };
        let group = [right.0 as isize, left.0 as isize];
        // Inject the foreground identity to exercise the real native stacking
        // without fighting the foreground lock or interrupting the user's app.
        unsafe {
            SetWindowPos(
                right,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )?;
        }
        stack_group_behind(right, &group, || right);
        assert_eq!(
            desktop.order()?,
            [right.0 as isize, left.0 as isize, cover.0 as isize]
        );
        // The next app's position must cover both side-by-side peers.
        unsafe {
            SetWindowPos(
                cover,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )?;
        }
        let order = desktop.order()?;
        assert_eq!(order[0], cover.0 as isize);
        // A stale activation must not restack the old group over the browser.
        stack_group_behind(right, &group, || cover);
        assert_eq!(desktop.order()?, order);
        // An app's explicit always-on-top choice must not spread to peers.
        unsafe {
            SetWindowPos(
                left,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )?;
        }
        stack_group_behind(left, &[left.0 as isize, right.0 as isize], || left);
        assert_eq!(
            unsafe { GetWindowLongW(right, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0,
            0
        );
        Ok(())
    }

    #[test]
    fn restore_cmd_preserves_maximized_flag_idempotently() {
        assert_eq!(
            restore_cmd_for_placement_flags(WPF_RESTORETOMAXIMIZED.0),
            SW_SHOWMAXIMIZED
        );
        assert_eq!(restore_cmd_for_placement_flags(0), SW_RESTORE);
    }

    #[test]
    fn canonical_program_path_restores_on_disk_casing() {
        let dir = std::env::temp_dir().join(format!("KirloCaseTest_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("MixedCaseApp.exe");
        let _ = std::fs::write(&file, b"");
        let lowered = file.to_string_lossy().to_ascii_lowercase();
        let restored = canonical_program_path(&lowered);
        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_dir(&dir);
        assert!(
            restored.ends_with("MixedCaseApp.exe"),
            "expected on-disk casing, got {restored}"
        );
    }
}
