use std::{
    env,
    ffi::c_void,
    fs,
    path::{Path, PathBuf},
};

use windows::{
    Win32::{
        Storage::{
            EnhancedStorage::{
                PKEY_AppUserModel_ID, PKEY_Link_Arguments, PKEY_Link_TargetParsingPath,
            },
            FileSystem::GetDriveTypeW,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, CLSIDFromString, CoCreateInstance, CoTaskMemFree,
                IPersistFile, STGM_READ,
            },
            Registry::{HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RegGetValueW},
        },
        UI::{
            Shell::{
                BHID_SFUIObject, CMF_NORMAL, CMINVOKECOMMANDINFO, FOLDERID_AppsFolder, GCS_VERBW,
                IContextMenu, IShellItem, IShellItem2, IShellLinkW, KF_FLAG_DEFAULT,
                PropertiesSystem::IPropertyStore, SHCreateItemFromParsingName,
                SHCreateItemInKnownFolder, SHGetIDListFromObject, SHGetKnownFolderPath, ShellLink,
            },
            WindowsAndMessaging::{
                CreatePopupMenu, DestroyMenu, GetMenuItemCount, GetMenuItemID, SW_SHOWNORMAL,
            },
        },
    },
    core::{HSTRING, Interface, PCSTR, PCWSTR, PSTR, PWSTR, w},
};

const TASKBAND: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Taskband");

use crate::{
    tracker::{APPS_FOLDER, is_program, normalize_id},
    watch::RegistryWatch,
};

/// The apps pinned to the Windows taskbar, in the taskbar's order: desktop
/// apps by the program their shortcut opens, Store apps (Media Player, Phone
/// Link, WhatsApp...) as `shell:AppsFolder\<AppUserModelID>`.
///
/// Desktop pins are the shortcuts in `User Pinned\TaskBar`. The order, and
/// the Store apps, which have no shortcut there, come from
/// `Taskband\Favorites`, an undocumented binary list. It is only searched
/// for those shortcut names and for AppUserModelIDs, so if its format
/// changes the desktop pins still come, in alphabetical order.
///
/// Requires COM to be initialized on the calling thread.
#[must_use]
pub fn taskbar_pins() -> Vec<String> {
    taskbar_pins_if_readable().unwrap_or_default()
}

/// Like [`taskbar_pins`], but `None` when Windows' pinned list cannot be
/// read at all, so a failed read is never mistaken for "everything was
/// unpinned".
#[must_use]
pub fn taskbar_pins_if_readable() -> Option<Vec<String>> {
    let appdata = env::var("APPDATA").ok()?;
    let folder = PathBuf::from(appdata)
        .join("Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar");
    let links = fs::read_dir(folder).map(|entries| {
        entries
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
            })
            .collect::<Vec<PathBuf>>()
    });
    // Either source alone still gives pins: Windows 10 may have shortcuts
    // and no `Favorites` value yet, if the taskbar was never edited.
    let (favorites, mut links) = match (favorites(), links) {
        (None, Err(_)) => return None,
        (favorites, links) => (favorites.unwrap_or_default(), links.unwrap_or_default()),
    };
    links.sort();

    // (position in Favorites, id); shortcuts it does not mention go last.
    let mut found: Vec<(usize, String)> = Vec::new();
    for link in &links {
        let Some(id) = shortcut_id(link) else {
            continue;
        };
        let position = link
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| find_utf16(&favorites, name))
            .unwrap_or(usize::MAX);
        found.push((position, id));
    }
    found.extend(
        app_user_model_ids(&favorites)
            .into_iter()
            .map(|(position, aumid)| (position, format!("shell:AppsFolder\\{aumid}"))),
    );
    // Stable: shortcuts with the same (unknown) position keep their alphabetical order.
    found.sort_by_key(|(position, _)| *position);

    let mut pins: Vec<String> = Vec::new();
    for (_, id) in found {
        if !pins.contains(&id) {
            pins.push(id);
        }
    }
    Some(pins)
}

/// Tells a window, by posting it `message`, when apps are pinned to or
/// unpinned from the Windows taskbar (from Start, Explorer or an app's own
/// menu): Explorer rewrites `Taskband` for every pin and unpin.
#[must_use]
pub fn watch(hwnd: isize, message: u32) -> Option<RegistryWatch> {
    RegistryWatch::new(TASKBAND, false, hwnd, message)
}

/// The taskbar's pinned list as Explorer stores it.
fn favorites() -> Option<Vec<u8>> {
    let key = TASKBAND;
    let mut size = 0u32;
    // SAFETY: First call only asks for the size; the second fills a buffer of that size.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("Favorites"),
            RRF_RT_REG_BINARY,
            None,
            None,
            Some(&mut size),
        )
        .ok()
        .ok()?;
        let mut blob = vec![0u8; size as usize];
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("Favorites"),
            RRF_RT_REG_BINARY,
            None,
            Some(blob.as_mut_ptr().cast()),
            Some(&mut size),
        )
        .ok()
        .ok()?;
        blob.truncate(size as usize);
        Some(blob)
    }
}

/// Byte offset of `text`, as UTF-16, inside `blob`, ignoring ASCII case.
fn find_utf16(blob: &[u8], text: &str) -> Option<usize> {
    let needle: Vec<u8> = text
        .to_ascii_lowercase()
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    if needle.is_empty() {
        return None;
    }
    let lowered: Vec<u8> = blob.iter().map(u8::to_ascii_lowercase).collect();
    lowered
        .windows(needle.len())
        .position(|window| window == needle.as_slice())
}

/// AppUserModelIDs of Store apps (`Name_publisherid!App`) found in `blob`,
/// with their byte offsets, in order. Strings may start at any byte, so
/// both alignments are read.
fn app_user_model_ids(blob: &[u8]) -> Vec<(usize, String)> {
    let mut found: Vec<(usize, String)> = Vec::new();
    for start in 0..2 {
        let units: Vec<u16> = blob[start.min(blob.len())..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .collect();
        let allowed = |unit: u16| {
            char::from_u32(u32::from(unit))
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '!'))
        };
        let mut index = 0;
        while index < units.len() {
            if !allowed(units[index]) {
                index += 1;
                continue;
            }
            let begin = index;
            while index < units.len() && allowed(units[index]) {
                index += 1;
            }
            let word = String::from_utf16_lossy(&units[begin..index]);
            if is_app_user_model_id(&word) {
                found.push((start + begin * 2, word));
            }
        }
    }
    found.sort_by_key(|(position, _)| *position);
    found
}

/// `Package.Name_publisherid!AppId`, where the publisher id is 13 lowercase
/// letters and digits.
fn is_app_user_model_id(word: &str) -> bool {
    let Some((family, app)) = word.split_once('!') else {
        return false;
    };
    let Some((name, publisher)) = family.rsplit_once('_') else {
        return false;
    };
    !app.is_empty()
        && !app.contains('!')
        && !name.is_empty()
        && publisher.len() == 13
        && publisher
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// Unpins `id` from the Windows taskbar with the shell's own "Unpin from
/// taskbar" command, so unpinning in the dock unpins there too. Windows lets
/// programs unpin but not pin, so the reverse is not possible. `false` if it
/// is not pinned there or the command is missing.
///
/// Requires COM on the calling thread; it may load shell extensions, so call
/// it off the UI thread.
#[must_use]
pub fn unpin_from_taskbar(id: &str) -> bool {
    let Some(item) = pinned_item(id) else {
        return false;
    };
    invoke_verb(&item, "taskbarunpin")
}

/// Maps a Start Menu `shell:AppsFolder\<AUMID>` (or desktop `.lnk` shortcut)
/// to its underlying normalized desktop `.exe` path when it is an ordinary
/// unpackaged desktop app (e.g. `shell:AppsFolder\app.muelle.settings` -> `muelle-settings.exe`),
/// preventing duplicate Dock icons between Start-pinned aliases and running windows.
#[must_use]
pub fn canonical_desktop_id(id: &str) -> Option<String> {
    if crate::tracker::is_shortcut(id) {
        let path = Path::new(id);
        let (target, args) = read_link(path)?;
        let exe = target.filter(|t| is_program(t))?;
        if args.is_empty()
            && !crate::browser_profiles::is_browser_proxy(&exe)
            && link_app_id(path).is_none_or(|a| {
                !crate::browser_profiles::is_web_app_aumid(&a) && !is_separate_app(&a, &exe)
            })
        {
            return Some(normalize_id(&exe));
        }
        return None;
    }
    if id.starts_with('{')
        && let Some(expanded) = expand_known_folder_path(id)
        && is_program(&expanded)
    {
        return Some(normalize_id(&expanded));
    }
    let aumid = strip_apps_folder(id)?;
    if is_app_user_model_id(aumid) || crate::browser_profiles::is_web_app_aumid(aumid) {
        return None;
    }
    if aumid.eq_ignore_ascii_case("app.muelle.settings")
        && let Ok(exe) = env::current_exe()
    {
        let settings = exe.with_file_name("muelle-settings.exe");
        if settings.is_file() {
            return Some(normalize_id(&settings.to_string_lossy()));
        }
    }
    if let Some((target, args)) = apps_folder_target(id)
        && is_program(&target)
        && !crate::browser_profiles::is_browser_proxy(&target)
        && args.is_none()
        && !is_separate_app(aumid, &target)
    {
        return Some(normalize_id(&target));
    }
    // Check Start Menu shortcuts pointing to a desktop `.exe` matching this AUMID.
    let mut stack = start_menu_folders();
    let mut visited = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if visited < 128 {
                    visited += 1;
                    stack.push(path);
                }
                continue;
            }
            if !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
            {
                continue;
            }
            if link_app_id(&path).is_some_and(|linked| linked.eq_ignore_ascii_case(aumid))
                && let Some((Some(target), args)) = read_link(&path)
                && is_program(&target)
                && args.is_empty()
                && !is_separate_app(aumid, &target)
            {
                return Some(normalize_id(&target));
            }
        }
    }
    None
}

pub(crate) fn start_menu_folders() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(appdata) = env::var_os("APPDATA") {
        let p = PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs");
        if p.is_dir() {
            dirs.push(p);
        }
    }
    if let Some(progdata) = env::var_os("PROGRAMDATA") {
        let p = PathBuf::from(progdata).join(r"Microsoft\Windows\Start Menu\Programs");
        if p.is_dir() {
            dirs.push(p);
        }
    }
    dirs
}

/// What Explorer pinned for `id`: the Store app itself, or the shortcut in
/// `User Pinned\TaskBar` that opens the program.
fn pinned_item(id: &str) -> Option<String> {
    if id.starts_with("shell:AppsFolder\\") || crate::tracker::is_shortcut(id) {
        return Some(id.to_owned());
    }
    let folder = PathBuf::from(env::var("APPDATA").ok()?)
        .join("Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar");
    fs::read_dir(folder)
        .ok()?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .find(|link| {
            if crate::browser_profiles::is_profile(id) {
                shortcut_id(link).as_deref() == Some(id)
            } else {
                read_link_full(link).is_some_and(|info| {
                    !is_web_app_shortcut(link, &info)
                        && info
                            .target
                            .as_deref()
                            .is_some_and(|target| normalize_id(target) == id)
                })
            }
        })
        .map(|link| link.to_string_lossy().into_owned())
}

/// Runs the context menu command `verb` (canonical name) on the shell item
/// at `path`, as clicking it in Explorer would.
fn invoke_verb(path: &str, verb: &str) -> bool {
    // SAFETY: COM objects and the popup menu live for the block; the menu is
    // destroyed before returning.
    unsafe {
        let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(path), None)
        else {
            return false;
        };
        let Ok(menu) = item.BindToHandler::<_, IContextMenu>(None, &BHID_SFUIObject) else {
            return false;
        };
        let Ok(popup) = CreatePopupMenu() else {
            return false;
        };
        let mut done = false;
        if menu
            .QueryContextMenu(popup, 0, 1, 0x7FFF, CMF_NORMAL)
            .is_ok()
        {
            for position in 0..GetMenuItemCount(Some(popup)).max(0) {
                let command = GetMenuItemID(popup, position);
                if command == u32::MAX || command == 0 {
                    continue;
                }
                let offset = (command - 1) as usize;
                let mut name = [0u16; 64];
                let named = menu
                    .GetCommandString(
                        offset,
                        GCS_VERBW,
                        None,
                        PSTR(name.as_mut_ptr().cast()),
                        name.len() as u32,
                    )
                    .is_ok();
                let len = name.iter().position(|&unit| unit == 0).unwrap_or(0);
                if !named || !String::from_utf16_lossy(&name[..len]).eq_ignore_ascii_case(verb) {
                    continue;
                }
                let info = CMINVOKECOMMANDINFO {
                    cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
                    // A command offset passed where a verb name would go.
                    lpVerb: PCSTR(offset as *const u8),
                    nShow: SW_SHOWNORMAL.0,
                    ..Default::default()
                };
                done = menu.InvokeCommand(&info).is_ok();
                break;
            }
        }
        let _ = DestroyMenu(popup);
        done
    }
}

/// `false` only when `id` certainly no longer exists: a program removed from
/// a fixed drive, or a Store app that was uninstalled. Programs on removable
/// or network drives count as present; they may just be unplugged.
///
/// Requires COM on the calling thread.
#[must_use]
pub fn app_exists(id: &str) -> bool {
    if crate::browser_profiles::is_profile(id) {
        return crate::browser_profiles::Profile::parse(id)
            .is_some_and(|profile| app_exists(&profile.executable));
    }
    if id.starts_with("shell:AppsFolder\\") {
        // SAFETY: Only asks the shell whether it can resolve the item.
        let exists =
            unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(id), None) }
                .is_ok();
        if !exists {
            // PWAs that are not registered in AppsFolder (e.g. desktop-only
            // shortcuts or `--app=` web apps) still exist while their shortcut
            // or live window metadata is present.
            if strip_apps_folder(id).is_some_and(crate::browser_profiles::is_web_app_aumid)
                && (crate::browser_profiles::has_live_visual(id) || kept_shortcut_for(id).is_some())
            {
                return true;
            }
            return false;
        }
        // Win32 AppsFolder entries can outlive an uninstalled app on disk; verify
        // their fixed-drive target executable actually exists when resolved.
        if let Some((target, _)) = apps_folder_target(id)
            && !target.starts_with("shell:")
            && !target.contains("://")
        {
            return app_exists(&target);
        }
        return true;
    }
    let path = Path::new(id);
    let Some(root) = id.get(..3).filter(|root| root.ends_with(":\\")) else {
        return true;
    };
    const DRIVE_FIXED: u32 = 3;
    // SAFETY: Read-only query on a drive root.
    let fixed = unsafe { GetDriveTypeW(&HSTRING::from(root)) } == DRIVE_FIXED;
    if fixed && !path.exists() {
        return false;
    }
    // For `.lnk` shortcuts, also verify their fixed-drive target still exists.
    if crate::tracker::is_shortcut(id)
        && let Some(target) = link_target(path)
        && !target.is_empty()
        && !target.starts_with("shell:")
        && !target.contains("://")
        && !target.eq_ignore_ascii_case(id)
    {
        return app_exists(&target);
    }
    true
}

pub fn link_target(link: &Path) -> Option<String> {
    read_link(link)?.0
}

/// What the dock pins for the shortcut `link`, as the Windows taskbar does:
/// the program it opens, whatever its arguments, so the program's windows
/// gather under one icon (the arguments still apply when it is opened, see
/// [`launch_target`]); a web app's own identity, under which its windows
/// gather instead (see [`is_separate_app`]); or the shortcut itself when it
/// opens something that is not a program (a script, a document). `None` for
/// shortcuts to no file (File Explorer, Control Panel items) or to a file
/// that no longer exists.
///
/// Requires COM to be initialized on the calling thread.
#[must_use]
pub fn shortcut_id(link: &Path) -> Option<String> {
    let (target, arguments) = read_link(link)?;
    let target = target.filter(|target| Path::new(target).exists())?;
    let aumid = link_app_id(link);
    if let Some(aumid) = aumid.as_deref()
        && let Some(id) = crate::browser_profiles::shortcut_id(link, &target, &arguments, aumid)
    {
        return Some(id);
    }
    // A web app's shortcut opens a launcher (`msedge_proxy.exe`), but the
    // app's windows carry its own identity: pinned by it, they gather under
    // the pin, as on the taskbar.
    if let Some(app) = aumid
        .filter(|app| {
            crate::browser_profiles::web_app_arguments(&arguments) || is_separate_app(app, &target)
        })
        .filter(|app| app_exists(&format!("{APPS_FOLDER}{app}")))
    {
        return Some(format!("{APPS_FOLDER}{app}"));
    }
    Some(if is_program(&target) {
        normalize_id(&target)
    } else {
        normalize_id(&link.to_string_lossy())
    })
}

/// `true` when Windows lists `app_id` as an app of its own rather than as a
/// shortcut to `program`, the program that runs it: a web app inside a
/// browser. The browser's own identity (`MSEdge`, `Chrome`) is a shortcut to
/// the browser and stays with it.
///
/// Requires COM to be initialized on the calling thread.
#[must_use]
pub fn is_separate_app(app_id: &str, program: &str) -> bool {
    if crate::browser_profiles::is_web_app_aumid(app_id)
        || crate::browser_profiles::is_browser_proxy(program)
    {
        return true;
    }
    // SAFETY: Resolves only the registered app's existing shell item.
    let item = unsafe {
        SHCreateItemFromParsingName::<_, _, IShellItem2>(
            &HSTRING::from(format!("{APPS_FOLDER}{app_id}")),
            None,
        )
    };
    item.is_ok_and(|item| separate_item(&item, program))
}

fn separate_item(item: &IShellItem2, program: &str) -> bool {
    // SAFETY: Reads an existing shell item without resolving or launching it.
    let target = unsafe {
        item.GetString(&PKEY_Link_TargetParsingPath)
            .ok()
            .and_then(|target| take_string(target))
    };
    if target.is_none_or(|target| normalize_id(&target) != normalize_id(program)) {
        return true;
    }
    // Firefox web apps open firefox.exe itself too, with `-taskbar-tab`
    // (issue #72). Its own shortcut, private browsing's (a separate
    // `private_browsing.exe`) and its tabs keep their usual grouping.
    if crate::browser_profiles::is_gecko(program) {
        // SAFETY: Reads one property of an existing shell item.
        return unsafe {
            item.GetString(&PKEY_Link_Arguments)
                .ok()
                .and_then(|args| take_string(args))
        }
        .is_some_and(|args| crate::browser_profiles::taskbar_tab_arguments(&args));
    }
    // Chrome web apps can use chrome.exe itself, unlike proxy-based launchers.
    // Compare the registered shortcut's app argument as well as its executable.
    // Browser profiles and ordinary tabs must still group with the browser.
    crate::browser_profiles::browser_name(program).is_some()
        && unsafe {
            item.GetString(&PKEY_Link_Arguments)
                .ok()
                .and_then(|args| take_string(args))
        }
        .is_some_and(|args| crate::browser_profiles::web_app_arguments(&args))
}

/// The identity a shortcut gives the app it opens (`AppUserModelID`), when
/// it sets one.
fn link_app_id(link: &Path) -> Option<String> {
    // SAFETY: The shortcut is loaded into an object that lives through the read.
    let value = unsafe {
        let shell_link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        shell_link
            .cast::<IPersistFile>()
            .ok()?
            .Load(&HSTRING::from(link.as_os_str()), STGM_READ)
            .ok()?;
        shell_link
            .cast::<IPropertyStore>()
            .ok()?
            .GetValue(&PKEY_AppUserModel_ID)
            .ok()?
    };
    Some(value.to_string()).filter(|app_id| !app_id.is_empty())
}

/// Returns `true` when `link` is a browser PWA / web-app shortcut (targeting a
/// browser proxy, passing `--app-id=` / `--app=` / `-taskbar-tab`, or carrying a
/// web-app AUMID). Such shortcuts must never hijack launches or metadata for the
/// host browser itself.
fn is_web_app_shortcut(link: &Path, info: &LinkInfo) -> bool {
    crate::browser_profiles::web_app_arguments(&info.arguments)
        || crate::browser_profiles::taskbar_tab_arguments(&info.arguments)
        || info
            .target
            .as_deref()
            .is_some_and(crate::browser_profiles::is_browser_proxy)
        || link_app_id(link)
            .as_deref()
            .is_some_and(crate::browser_profiles::is_web_app_aumid)
}

/// `true` when `link` opens the dock item `id`: the program it targets, or,
/// for a web app pinned by its identity, the app it names.
fn opens(link: &Path, id: &str) -> bool {
    match id.strip_prefix(APPS_FOLDER) {
        Some(app_id) => link_app_id(link).is_some_and(|linked| linked.eq_ignore_ascii_case(app_id)),
        None => read_link_full(link).is_some_and(|info| {
            !is_web_app_shortcut(link, &info)
                && info
                    .target
                    .as_deref()
                    .is_some_and(|target| normalize_id(target) == id)
        }),
    }
}

/// Reads and frees a string the shell allocated.
///
/// # Safety
/// `text` must be null or a string allocated with `CoTaskMemAlloc`.
unsafe fn take_string(text: PWSTR) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: Guaranteed by the caller.
    unsafe {
        let value = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as *const c_void));
        value.filter(|value| !value.is_empty())
    }
}

fn collect_shortcuts(folder: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth > 0 {
                collect_shortcuts(&path, depth - 1, out);
            }
        } else if crate::tracker::is_shortcut(&path.to_string_lossy()) {
            out.push(path);
        }
    }
}

/// Expands `%VAR%` tokens in Windows shortcut paths/working directories.
pub(crate) fn expand_env_vars(raw: &str) -> String {
    if !raw.contains('%') {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            out.push('%');
            out.push_str(after);
            return out;
        };
        let key = &after[..end];
        if !key.is_empty()
            && let Some(val) = env::var_os(key)
        {
            out.push_str(&val.to_string_lossy());
        } else {
            out.push('%');
            out.push_str(key);
            out.push('%');
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Returns whether a shortcut carries launch metadata beyond its bare `.exe`
/// (either command-line arguments OR a custom `WorkingDirectory` different from
/// the executable's own folder).
fn link_needs_shortcut(info: &LinkInfo) -> bool {
    if !info.arguments.is_empty() {
        return true;
    }
    let Some(dir) = info.working_dir.as_deref() else {
        return false;
    };
    let Some(target) = info.target.as_deref() else {
        return true;
    };
    let expanded = expand_env_vars(dir);
    let default_parent = Path::new(target)
        .parent()
        .map(|p| p.to_string_lossy().into_owned());
    default_parent.is_none_or(|p| !p.eq_ignore_ascii_case(expanded.trim_end_matches('\\')))
}

/// Generic Windows/runtime host binaries that many unrelated Start Menu
/// shortcuts target with task-specific arguments (e.g. `cmd.exe /k ...`,
/// `explorer.exe "C:\...\Windows Kits"`, `python.exe -m pydoc -b`).
fn is_shared_host_executable(path: &str) -> bool {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| {
            [
                "cmd.exe",
                "powershell.exe",
                "pwsh.exe",
                "explorer.exe",
                "control.exe",
                "python.exe",
                "pythonw.exe",
                "java.exe",
                "javaw.exe",
                "wscript.exe",
                "cscript.exe",
                "msiexec.exe",
                "rundll32.exe",
                "mmc.exe",
                "mshta.exe",
                "conhost.exe",
                "wt.exe",
            ]
            .iter()
            .any(|host| name.eq_ignore_ascii_case(host))
        })
}

/// Secondary maintenance/safe-mode/reset shortcuts (e.g. VLC's
/// `--reset-config --reset-plugins-cache vlc://quit`, REAPER's `-resetconfig`,
/// Winamp's `/SAFE=1`) that must never be picked as an app's default launch.
fn is_utility_or_reset_shortcut(link: &Path, arguments: &str) -> bool {
    let args = arguments.to_ascii_lowercase();
    if [
        "vlc://quit",
        "--reset",
        "-reset",
        "/reset",
        "/safe",
        "--safe-mode",
        "-safe-mode",
        "uninstall",
        "/x ",
        "/u ",
    ]
    .iter()
    .any(|needle| args.contains(needle))
    {
        return true;
    }
    let stem = link
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    [
        "reset ",
        "reset-",
        "safe mode",
        "uninstall",
        "remove ",
        "skinned",
        "repair",
    ]
    .iter()
    .any(|needle| stem.contains(needle))
}

/// Selects an appropriate Start Menu shortcut for a bare `.exe` launch, if any:
/// - If any plain (argument-free) shortcut exists for the same `.exe` (e.g.
///   `VLC media player.lnk` alongside `VLC media player - reset preferences...lnk`,
///   or `REAPER (x64).lnk` alongside `-resetconfig`), never pick a secondary
///   shortcut with arguments; return the plain shortcut only if it carries a
///   custom `WorkingDirectory`, otherwise `None` (launch the `.exe` directly).
/// - Only when there is a single non-utility shortcut targeting the `.exe`
///   (e.g. `CapCut.lnk --src3` or `Discord.lnk --processStart Discord.exe`)
///   does that shortcut supply default launch arguments.
fn pick_start_menu_launch_shortcut(candidates: &[(PathBuf, LinkInfo)]) -> Option<String> {
    if candidates.is_empty() {
        return None;
    }
    let plain: Vec<&(PathBuf, LinkInfo)> = candidates
        .iter()
        .filter(|(_, info)| info.arguments.is_empty())
        .collect();
    if !plain.is_empty() {
        return plain
            .into_iter()
            .find(|(_, info)| link_needs_shortcut(info))
            .map(|(path, _)| path.to_string_lossy().into_owned());
    }
    let eligible: Vec<&(PathBuf, LinkInfo)> = candidates
        .iter()
        .filter(|(path, info)| !is_utility_or_reset_shortcut(path, &info.arguments))
        .collect();
    if eligible.len() == 1 && link_needs_shortcut(&eligible[0].1) {
        return Some(eligible[0].0.to_string_lossy().into_owned());
    }
    None
}

/// The shortcut to open `id` with, when one carries more than the program:
/// `wscript.exe "script.vbs"`, a custom `WorkingDirectory`, or a unique launcher
/// argument (e.g. `CapCut.lnk --src3`). Searched among Muelle's kept shortcuts,
/// taskbar pins, and (conservatively) Start Menu Programs folders, only when
/// the app is opened, never on the dock's thread.
///
/// Requires COM to be initialized on the calling thread.
#[must_use]
pub fn launch_target(id: &str) -> Option<String> {
    if crate::tracker::is_shortcut(id)
        || id.starts_with("shell:")
        || crate::browser_profiles::is_profile(id)
        || crate::browser_profiles::is_browser_executable(id)
    {
        return None;
    }
    let norm_id = normalize_id(id);
    let mut user_links = Vec::new();
    for folder in [kept_folder(), taskbar_folder()].into_iter().flatten() {
        collect_shortcuts(&folder, 0, &mut user_links);
    }
    if let Some(found) = user_links.into_iter().find(|link| {
        read_link_full(link).is_some_and(|info| {
            !is_web_app_shortcut(link, &info)
                && !is_utility_or_reset_shortcut(link, &info.arguments)
                && link_needs_shortcut(&info)
                && info.target.as_deref().is_some_and(|target| {
                    normalize_id(target) == norm_id
                        && link_app_id(link)
                            .as_deref()
                            .is_none_or(|aumid| !is_separate_app(aumid, target))
                })
        })
    }) {
        return Some(found.to_string_lossy().into_owned());
    }
    if is_shared_host_executable(&norm_id) {
        return None;
    }
    let mut menu_links = Vec::new();
    for folder in start_menu_folders() {
        collect_shortcuts(&folder, 4, &mut menu_links);
    }
    let candidates: Vec<(PathBuf, LinkInfo)> = menu_links
        .into_iter()
        .filter_map(|link| {
            let info = read_link_full(&link)?;
            if is_web_app_shortcut(&link, &info) {
                return None;
            }
            let target = info.target.as_deref()?;
            if normalize_id(target) != norm_id {
                return None;
            }
            if link_app_id(&link)
                .as_deref()
                .is_some_and(|aumid| is_separate_app(aumid, target))
            {
                return None;
            }
            Some((link, info))
        })
        .collect();
    pick_start_menu_launch_shortcut(&candidates)
}

/// Any shortcut, kept by Muelle or pinned to the Windows taskbar, that opens
/// the program `id`, with or without arguments. It carries the identity
/// Windows gives the program's jump list (`AppUserModelID`).
///
/// Requires COM to be initialized on the calling thread.
#[must_use]
pub fn shortcut_for_program(id: &str) -> Option<String> {
    if crate::tracker::is_shortcut(id)
        || id.starts_with("shell:")
        || crate::browser_profiles::is_profile(id)
    {
        return None;
    }
    [kept_folder(), taskbar_folder()]
        .into_iter()
        .flatten()
        .filter_map(|folder| fs::read_dir(folder).ok())
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|link| crate::tracker::is_shortcut(&link.to_string_lossy()))
        .find(|link| {
            read_link_full(link).is_some_and(|info| {
                !is_web_app_shortcut(link, &info)
                    && info
                        .target
                        .as_deref()
                        .is_some_and(|target| normalize_id(target) == id)
            })
        })
        .map(|link| link.to_string_lossy().into_owned())
}

/// The shortcut Muelle keeps for the program `id` (see [`keep_shortcut`]),
/// which gives its pin its name and icon. Only Muelle's own folder, which
/// is usually empty: cheap enough for every icon lookup. A web app pinned by
/// its identity also takes its shortcut on the taskbar (or Start Menu when
/// installed as a browser PWA), which holds the name and icon the user gave it.
///
/// Requires COM to be initialized on the calling thread.
#[must_use]
pub fn kept_shortcut_for(id: &str) -> Option<String> {
    if crate::tracker::is_shortcut(id) || crate::browser_profiles::is_profile(id) {
        return None;
    }
    let folders = if id.starts_with(APPS_FOLDER) {
        [kept_folder(), taskbar_folder()]
    } else if id.starts_with("shell:") {
        return None;
    } else {
        [kept_folder(), None]
    };
    if let Some(found) = folders
        .into_iter()
        .flatten()
        .filter_map(|folder| fs::read_dir(folder).ok())
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|link| crate::tracker::is_shortcut(&link.to_string_lossy()))
        .find(|link| opens(link, id))
    {
        return Some(found.to_string_lossy().into_owned());
    }
    if let Some(aumid) = strip_apps_folder(id)
        && crate::browser_profiles::is_web_app_aumid(aumid)
    {
        let mut links = Vec::new();
        for folder in start_menu_folders() {
            collect_shortcuts(&folder, 3, &mut links);
        }
        if let Some(found) = links.into_iter().find(|link| opens(link, id)) {
            return Some(found.to_string_lossy().into_owned());
        }
    }
    None
}

/// The folder where Muelle keeps its own copy of shortcuts pinned from
/// elsewhere (the desktop, Downloads), as the taskbar keeps `User Pinned`:
/// the pin keeps working if the original is moved or deleted.
fn kept_folder() -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os("APPDATA")?).join("Kirlo\\Pins"))
}

fn taskbar_folder() -> Option<PathBuf> {
    Some(
        PathBuf::from(env::var_os("APPDATA")?)
            .join("Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar"),
    )
}

/// Pins the shortcut `link`, dropped on the dock, and returns the pin id
/// ([`shortcut_id`]). When the shortcut is needed to open it (it is the pin
/// itself, or it carries arguments), Muelle keeps a copy: the pin keeps
/// working if the original is moved or deleted. One kept shortcut per
/// program, as on the taskbar: the newest replaces the older one.
#[must_use]
pub fn keep_shortcut(link: &Path) -> Option<String> {
    let id = shortcut_id(link)?;
    if crate::browser_profiles::is_profile(&id) {
        return Some(id);
    }
    let info = read_link_full(link)?;
    let is_link = crate::tracker::is_shortcut(&id);
    if !is_link && !link_needs_shortcut(&info) {
        return Some(id);
    }
    let folder = kept_folder()?;
    let parent = link.parent()?;
    if [Some(&folder), taskbar_folder().as_ref()]
        .into_iter()
        .flatten()
        .any(|managed| same_path(parent, managed))
    {
        return Some(id);
    }
    let contents = fs::read(link).ok()?;
    fs::create_dir_all(&folder).ok()?;
    if !is_link {
        forget_shortcut(&id);
    }
    let stem = link.file_stem()?.to_string_lossy().into_owned();
    for attempt in 1..100 {
        let name = if attempt == 1 {
            format!("{stem}.lnk")
        } else {
            format!("{stem} ({attempt}).lnk")
        };
        let kept = folder.join(name);
        match fs::read(&kept) {
            Ok(existing) if existing == contents => {}
            Ok(_) => continue,
            Err(_) => fs::write(&kept, &contents).ok()?,
        }
        return Some(if is_link {
            normalize_id(&kept.to_string_lossy())
        } else {
            id
        });
    }
    None
}

/// Deletes what Muelle kept to open `id` once it is no longer pinned: the
/// kept shortcut itself, or the kept shortcuts that open that program. The
/// taskbar's and the user's own shortcuts are never touched.
///
/// Requires COM to be initialized on the calling thread.
pub fn forget_shortcut(id: &str) {
    let Some(folder) = kept_folder() else {
        return;
    };
    if crate::tracker::is_shortcut(id) {
        let path = Path::new(id);
        if path
            .parent()
            .is_some_and(|parent| same_path(parent, &folder))
        {
            let _ = fs::remove_file(path);
        }
        return;
    }
    for link in fs::read_dir(&folder)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
    {
        if opens(&link, id) {
            let _ = fs::remove_file(link);
        }
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

/// Full metadata read from a Windows `.lnk` shortcut via `IShellLinkW`.
pub(crate) struct LinkInfo {
    pub target: Option<String>,
    pub arguments: String,
    pub working_dir: Option<String>,
    pub icon_location: Option<(String, i32)>,
}

/// Reads target, arguments, working directory, and custom icon location from a `.lnk`.
pub(crate) fn read_link_full(link: &Path) -> Option<LinkInfo> {
    // SAFETY: COM calls use buffers and strings that remain alive for the duration of each call.
    unsafe {
        let shell_link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        shell_link
            .cast::<IPersistFile>()
            .ok()?
            .Load(&HSTRING::from(link.as_os_str()), STGM_READ)
            .ok()?;
        let text = |buffer: &[u16]| {
            let len = buffer.iter().position(|&unit| unit == 0).unwrap_or(0);
            String::from_utf16_lossy(&buffer[..len])
        };
        let mut path = [0u16; 1024];
        let target = shell_link
            .GetPath(&mut path, std::ptr::null_mut(), 0)
            .ok()
            .map(|()| text(&path))
            .filter(|target| !target.is_empty());
        // Up to 32 767 characters, the longest command line Windows takes.
        let mut arguments = vec![0u16; 32_768];
        let arguments = shell_link
            .GetArguments(&mut arguments)
            .map_or_else(|_| String::new(), |()| text(&arguments));
        let mut dir_buf = [0u16; 1024];
        let working_dir = shell_link
            .GetWorkingDirectory(&mut dir_buf)
            .ok()
            .map(|()| text(&dir_buf).trim().to_owned())
            .filter(|dir| !dir.is_empty());
        let mut icon_buf = [0u16; 1024];
        let mut icon_index = 0i32;
        let icon_location = shell_link
            .GetIconLocation(&mut icon_buf, &mut icon_index)
            .ok()
            .map(|()| text(&icon_buf).trim().to_owned())
            .filter(|loc| !loc.is_empty())
            .map(|loc| (expand_env_vars(&loc), icon_index));
        Some(LinkInfo {
            target,
            arguments: arguments.trim().to_owned(),
            working_dir,
            icon_location,
        })
    }
}

/// Returns the expanded `WorkingDirectory` of a `.lnk` shortcut if it points
/// to an existing directory on disk.
pub(crate) fn link_working_dir(link: &Path) -> Option<String> {
    let dir = read_link_full(link)?.working_dir?;
    let expanded = expand_env_vars(&dir);
    Path::new(&expanded).is_dir().then_some(expanded)
}

/// The program a shortcut opens (`None` when it points at no file, such as
/// a Control Panel item) and its arguments.
fn read_link(link: &Path) -> Option<(Option<String>, String)> {
    let info = read_link_full(link)?;
    Some((info.target, info.arguments))
}

pub(crate) fn strip_apps_folder(id: &str) -> Option<&str> {
    id.strip_prefix("shell:AppsFolder\\")
        .or_else(|| id.strip_prefix("shell:appsfolder\\"))
        .or_else(|| {
            let prefix = "shell:appsfolder\\";
            id.get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
                .then(|| id.get(prefix.len()..))
                .flatten()
        })
}

fn split_known_folder_token(id: &str) -> Option<(&str, &str)> {
    let (guid, rest) = id.split_once('\\')?;
    (guid.starts_with('{') && guid.ends_with('}') && guid.len() == 38 && !rest.is_empty())
        .then_some((guid, rest))
}

/// Expands a Windows KnownFolder relative parsing path (e.g.
/// `{6D809377-6AF0-444B-8957-A3773F02200E}\Notepad++\notepad++.exe`)
/// into its real filesystem path (`C:\Program Files\Notepad++\notepad++.exe`).
#[must_use]
pub fn expand_known_folder_path(id: &str) -> Option<String> {
    let clean = strip_apps_folder(id).unwrap_or(id);
    let (guid_str, rest) = split_known_folder_token(clean)?;
    // SAFETY: Valid COM KnownFolder lookup; returned PWSTR freed with CoTaskMemFree.
    unsafe {
        let folder_id = CLSIDFromString(&HSTRING::from(guid_str)).ok()?;
        let raw = SHGetKnownFolderPath(&folder_id, KF_FLAG_DEFAULT, None).ok()?;
        let base = raw.to_string().ok();
        CoTaskMemFree(Some(raw.as_ptr().cast()));
        let base = base?;
        Some(
            PathBuf::from(base)
                .join(rest)
                .to_string_lossy()
                .into_owned(),
        )
    }
}

/// Resolves an `AppsFolder` item (e.g. `shell:AppsFolder\Microsoft.AutoGenerated.{...}`
/// or `shell:AppsFolder\{GUID}\...`) to its underlying target path and optional arguments.
///
/// Requires COM to be initialized on the calling thread (or falls back when STA initializes cleanly).
#[must_use]
pub fn apps_folder_target(id: &str) -> Option<(String, Option<String>)> {
    let aumid = strip_apps_folder(id)?;
    // SAFETY: Read-only property lookup on an existing shell item inside FOLDERID_AppsFolder.
    unsafe {
        let item: IShellItem2 =
            SHCreateItemInKnownFolder(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, &HSTRING::from(aumid))
                .ok()?;
        let raw_target = item
            .GetString(&PKEY_Link_TargetParsingPath)
            .ok()
            .and_then(|s| take_string(s))?;
        let target = if raw_target.starts_with('{') {
            expand_known_folder_path(&raw_target).unwrap_or(raw_target)
        } else {
            raw_target
        };
        if target.trim().is_empty() {
            return None;
        }
        let args = item
            .GetString(&PKEY_Link_Arguments)
            .ok()
            .and_then(|s| take_string(s))
            .map(|a| a.trim().to_owned())
            .filter(|a| !a.is_empty());
        Some((target, args))
    }
}

/// Sanitizes an app display name into a valid Windows shortcut file stem.
fn shortcut_file_stem(name: &str, id: &str) -> String {
    let source = if name.trim().is_empty() { id } else { name };
    let stem: String = source
        .trim()
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = stem.trim_matches([' ', '.']);
    if trimmed.is_empty() {
        "Application".to_owned()
    } else {
        trimmed.chars().take(80).collect()
    }
}

/// Creates a desktop `.lnk` shortcut for a desktop executable or Store/AppsFolder ID.
pub fn create_desktop_shortcut(id: &str, name: &str) -> Result<PathBuf, String> {
    use windows::Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
        },
        UI::Shell::{FOLDERID_Desktop, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
    };

    // SAFETY: Known desktop folder path resolved via Windows Shell allocator.
    let desktop = unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None)
            .map_err(|e| e.to_string())?;
        let text = raw.to_string().map_err(|e| e.to_string());
        CoTaskMemFree(Some(raw.as_ptr().cast()));
        PathBuf::from(text?)
    };
    let stem = shortcut_file_stem(name, id);
    let mut shortcut_path = desktop.join(format!("{stem}.lnk"));
    let mut suffix = 2u32;
    while shortcut_path.exists() && suffix < 100 {
        shortcut_path = desktop.join(format!("{stem} ({suffix}).lnk"));
        suffix += 1;
    }

    let resolved_id = if id.starts_with('{') {
        expand_known_folder_path(id).unwrap_or_else(|| format!("shell:AppsFolder\\{id}"))
    } else {
        id.to_owned()
    };
    let lower_id = resolved_id.to_ascii_lowercase();
    if lower_id.starts_with("http://")
        || lower_id.starts_with("https://")
        || lower_id.starts_with("steam://")
    {
        let mut url_path = desktop.join(format!("{stem}.url"));
        let mut suffix = 2u32;
        while url_path.exists() && suffix < 100 {
            url_path = desktop.join(format!("{stem} ({suffix}).url"));
            suffix += 1;
        }
        let body = format!("[InternetShortcut]\r\nURL={resolved_id}\r\n");
        fs::write(&url_path, body.as_bytes()).map_err(|e| e.to_string())?;
        return Ok(url_path);
    }

    // SAFETY: Initialize STA COM if not yet active on the caller thread.
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    let uninit = hr.is_ok();
    if hr.is_err() && hr != RPC_E_CHANGED_MODE {
        return Err(hr.message());
    }

    let result = (|| -> Result<PathBuf, String> {
        // SAFETY: Valid COM ShellLink creation and persistence onto desktop.
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| e.to_string())?;
            if let Some(aumid) = strip_apps_folder(&resolved_id) {
                if let Ok(item) = SHCreateItemInKnownFolder::<_, IShellItem>(
                    &FOLDERID_AppsFolder,
                    KF_FLAG_DEFAULT,
                    &HSTRING::from(aumid),
                ) && let Ok(pidl) = SHGetIDListFromObject(&item)
                {
                    let set_ok = link.SetIDList(pidl).is_ok();
                    CoTaskMemFree(Some(pidl.cast()));
                    if !set_ok {
                        link.SetPath(w!("explorer.exe"))
                            .map_err(|e| e.to_string())?;
                        link.SetArguments(&HSTRING::from(format!("shell:AppsFolder\\{aumid}")))
                            .map_err(|e| e.to_string())?;
                    }
                } else if let Some((target, args)) = apps_folder_target(&resolved_id) {
                    link.SetPath(&HSTRING::from(target.as_str()))
                        .map_err(|e| e.to_string())?;
                    if let Some(args) = args {
                        link.SetArguments(&HSTRING::from(args))
                            .map_err(|e| e.to_string())?;
                    }
                    if let Some(parent) = Path::new(&target)
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                    {
                        let _ = link.SetWorkingDirectory(&HSTRING::from(parent.as_os_str()));
                    }
                } else {
                    link.SetPath(w!("explorer.exe"))
                        .map_err(|e| e.to_string())?;
                    link.SetArguments(&HSTRING::from(format!("shell:AppsFolder\\{aumid}")))
                        .map_err(|e| e.to_string())?;
                }
            } else if lower_id.ends_with(".lnk") && Path::new(&resolved_id).is_file() {
                let target = PathBuf::from(&resolved_id);
                if let Some((exe, args)) = read_link(&target) {
                    if let Some(exe) = exe {
                        link.SetPath(&HSTRING::from(exe.as_str()))
                            .map_err(|e| e.to_string())?;
                        if let Some(parent) = Path::new(&exe)
                            .parent()
                            .filter(|p| !p.as_os_str().is_empty())
                        {
                            let _ = link.SetWorkingDirectory(&HSTRING::from(parent.as_os_str()));
                        }
                    } else {
                        link.SetPath(&HSTRING::from(resolved_id.as_str()))
                            .map_err(|e| e.to_string())?;
                    }
                    if !args.is_empty() {
                        link.SetArguments(&HSTRING::from(args))
                            .map_err(|e| e.to_string())?;
                    }
                } else {
                    link.SetPath(&HSTRING::from(resolved_id.as_str()))
                        .map_err(|e| e.to_string())?;
                }
            } else {
                link.SetPath(&HSTRING::from(resolved_id.as_str()))
                    .map_err(|e| e.to_string())?;
                if let Some(parent) = Path::new(&resolved_id)
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                {
                    let _ = link.SetWorkingDirectory(&HSTRING::from(parent.as_os_str()));
                }
            }
            if !name.trim().is_empty() {
                let _ = link.SetDescription(&HSTRING::from(name.trim()));
            }
            let persist: IPersistFile = link.cast().map_err(|e| e.to_string())?;
            persist
                .Save(&HSTRING::from(shortcut_path.as_os_str()), true)
                .map_err(|e| e.to_string())?;
            Ok(shortcut_path)
        }
    })();

    if uninit {
        // SAFETY: Balances CoInitializeEx above.
        unsafe { CoUninitialize() };
    }
    result
}

#[cfg(test)]
#[path = "pins/web_app_tests.rs"]
mod web_app_tests;

#[cfg(test)]
#[path = "pins/firefox_web_app_tests.rs"]
mod firefox_web_app_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn favorites_should_give_store_apps_and_shortcuts_in_taskbar_order() {
        // Shaped like the real blob: binary noise around UTF-16 names, one of
        // them at an odd offset.
        let mut blob = vec![0x14, 0x00, 0x1f, 0x80];
        blob.extend(utf16("File Explorer.lnk"));
        blob.extend([0x00, 0x00, 0x07]);
        blob.extend(utf16(
            "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic",
        ));
        blob.extend([0x00, 0x00, 0x49]);
        blob.extend(utf16("Brave.lnk"));

        let explorer = find_utf16(&blob, "file explorer.lnk");
        let brave = find_utf16(&blob, "Brave.lnk");
        let store = app_user_model_ids(&blob);
        assert_eq!(store.len(), 1);
        assert_eq!(
            store[0].1,
            "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"
        );
        assert!(explorer < Some(store[0].0) && Some(store[0].0) < brave);
    }

    #[test]
    fn app_user_model_id_should_need_a_publisher_id_and_an_app() {
        assert!(is_app_user_model_id(
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
        ));
        assert!(!is_app_user_model_id("Microsoft.Windows.Explorer"));
        assert!(!is_app_user_model_id(
            "Microsoft.ZuneMusic_11.2312.8.0_x64__8wekyb3d8bbwe"
        ));
        assert!(!is_app_user_model_id("Name_8wekyb3d8bbwe!"));
    }

    #[test]
    fn split_known_folder_token_matches_only_guid_prefixed_subpaths() {
        assert_eq!(
            split_known_folder_token(
                r"{6D809377-6AF0-444B-8957-A3773F02200E}\Notepad++\notepad++.exe"
            ),
            Some((
                "{6D809377-6AF0-444B-8957-A3773F02200E}",
                r"Notepad++\notepad++.exe"
            ))
        );
        assert_eq!(
            split_known_folder_token(r"C:\Program Files\Notepad++\notepad++.exe"),
            None
        );
        assert_eq!(
            split_known_folder_token("{6D809377-6AF0-444B-8957-A3773F02200E}"),
            None
        );
    }

    #[test]
    fn expand_env_vars_expands_known_and_preserves_unknown() {
        let expanded = expand_env_vars(r"%WINDIR%\System32\%MUELLE_UNSET_TEST_VAR%");
        let windir = env::var("WINDIR").unwrap_or_default();
        assert!(expanded.starts_with(&windir));
        assert!(expanded.ends_with(r"\System32\%MUELLE_UNSET_TEST_VAR%"));
        assert_eq!(expand_env_vars(r"C:\plain\path"), r"C:\plain\path");
    }

    #[test]
    fn launch_target_never_hijacks_browser_executables_with_pwa_shortcuts() {
        for browser in [
            r"c:\program files\google\chrome\application\chrome.exe",
            r"c:\program files\bravesoftware\brave-browser\application\brave.exe",
            r"c:\program files (x86)\microsoft\edge\application\msedge.exe",
            r"c:\program files\mozilla firefox\firefox.exe",
        ] {
            assert_eq!(launch_target(browser), None);
        }
    }

    #[test]
    fn start_menu_launch_picker_ignores_vlc_reset_and_safe_mode_shortcuts() {
        let vlc = r"C:\Program Files\VideoLAN\VLC\vlc.exe";
        let vlc_candidates = vec![
            (
                PathBuf::from(
                    r"C:\ProgramData\VideoLAN\VLC media player - reset preferences and cache files.lnk",
                ),
                LinkInfo {
                    target: Some(vlc.into()),
                    arguments: "--reset-config --reset-plugins-cache vlc://quit".into(),
                    working_dir: Some(r"C:\Program Files\VideoLAN\VLC".into()),
                    icon_location: None,
                },
            ),
            (
                PathBuf::from(r"C:\ProgramData\VideoLAN\VLC media player skinned.lnk"),
                LinkInfo {
                    target: Some(vlc.into()),
                    arguments: "-Iskins".into(),
                    working_dir: Some(r"C:\Program Files\VideoLAN\VLC".into()),
                    icon_location: None,
                },
            ),
            (
                PathBuf::from(r"C:\ProgramData\VideoLAN\VLC media player.lnk"),
                LinkInfo {
                    target: Some(vlc.into()),
                    arguments: String::new(),
                    working_dir: Some(r"C:\Program Files\VideoLAN\VLC".into()),
                    icon_location: None,
                },
            ),
        ];
        assert_eq!(pick_start_menu_launch_shortcut(&vlc_candidates), None);

        // Even if only a reset/safe-mode shortcut existed, never auto-run it.
        assert_eq!(pick_start_menu_launch_shortcut(&vlc_candidates[..1]), None);

        // A single legitimate launcher shortcut (e.g. CapCut --src3) still works.
        let capcut = vec![(
            PathBuf::from(r"C:\Start\CapCut.lnk"),
            LinkInfo {
                target: Some(r"C:\Apps\CapCut\CapCut.exe".into()),
                arguments: "--src3".into(),
                working_dir: None,
                icon_location: None,
            },
        )];
        assert_eq!(
            pick_start_menu_launch_shortcut(&capcut),
            Some(r"C:\Start\CapCut.lnk".into())
        );

        // Shared host binaries never pick arbitrary Start Menu shortcuts.
        assert!(is_shared_host_executable(r"c:\windows\explorer.exe"));
        assert!(is_shared_host_executable(r"c:\windows\system32\cmd.exe"));
    }
}
