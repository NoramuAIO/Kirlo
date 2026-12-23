//! Installed applications catalog (`shell:AppsFolder`), categorization, user
//! profile display name, and system power actions for Muelle's Start menu.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    env,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

use windows::{
    Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        Storage::EnhancedStorage::{PKEY_Link_Arguments, PKEY_Link_TargetParsingPath},
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree,
                CoUninitialize,
            },
            Power::SetSuspendState,
            Shutdown::LockWorkStation,
        },
        UI::Shell::{
            BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItem2,
            KF_FLAG_DEFAULT, SHCreateItemInKnownFolder, SHGetKnownFolderItem,
            SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
        },
    },
    core::{HSTRING, Interface, PWSTR},
};

use crate::icons::{self, IconImage};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Broad Start-menu grouping aligned with the redesigned launcher view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AppCategory {
    Productivity,
    Developer,
    Creativity,
    Utilities,
    Other,
}

/// One launchable application discovered under `shell:AppsFolder`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub category: AppCategory,
}

/// Power commands offered by the Start menu footer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Lock,
    Sleep,
    Restart,
    Shutdown,
}

/// Background directory watcher for Windows Start Menu Programs folders
/// (`%APPDATA%` + `%PROGRAMDATA%`) so newly installed, upgraded, or uninstalled
/// apps refresh Kirlo's Start Menu & Dock automatically without a restart.
pub struct StartMenuWatch {
    stop: windows::Win32::Foundation::HANDLE,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl StartMenuWatch {
    #[must_use]
    pub fn start(window: windows::Win32::Foundation::HWND, message: u32) -> Option<Self> {
        use windows::Win32::{
            Foundation::{CloseHandle, INVALID_HANDLE_VALUE, LPARAM, WAIT_OBJECT_0, WPARAM},
            Storage::FileSystem::{
                FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
                FILE_NOTIFY_CHANGE_LAST_WRITE, FindCloseChangeNotification,
                FindFirstChangeNotificationW, FindNextChangeNotification,
            },
            System::Threading::{CreateEventW, INFINITE, WaitForMultipleObjects},
            UI::WindowsAndMessaging::PostMessageW,
        };

        let dirs = crate::pins::start_menu_folders();
        if dirs.is_empty() {
            return None;
        }
        // SAFETY: Manual-reset stop event owned by this watch until Drop.
        let stop = unsafe { CreateEventW(None, true, false, None) }.ok()?;
        let stop_raw = stop.0 as isize;
        let hwnd_raw = window.0 as isize;
        let worker = std::thread::Builder::new()
            .name("kirlo-start-menu-watch".into())
            .spawn(move || {
                crate::power::set_thread_efficiency(true);
                let flags = FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_DIR_NAME
                    | FILE_NOTIFY_CHANGE_LAST_WRITE;
                let mut watches = Vec::new();
                for dir in dirs {
                    let wide = HSTRING::from(dir.as_os_str());
                    // SAFETY: Read-only directory change notification handle closed below.
                    if let Ok(h) = unsafe { FindFirstChangeNotificationW(&wide, true, flags) }
                        && h != INVALID_HANDLE_VALUE
                    {
                        watches.push(h);
                    }
                }
                if watches.is_empty() {
                    return;
                }
                let stop_handle = windows::Win32::Foundation::HANDLE(stop_raw as *mut _);
                let mut wait_handles = Vec::with_capacity(watches.len() + 1);
                wait_handles.push(stop_handle);
                wait_handles.extend_from_slice(&watches);

                loop {
                    // SAFETY: All handles remain valid for the duration of the wait.
                    let signaled =
                        unsafe { WaitForMultipleObjects(&wait_handles, false, INFINITE) };
                    if signaled == WAIT_OBJECT_0 {
                        break;
                    }
                    let idx = signaled.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
                    if idx >= 1 && idx < wait_handles.len() {
                        // SAFETY: Re-arm directory watch and notify UI thread asynchronously.
                        unsafe {
                            let _ = FindNextChangeNotification(wait_handles[idx]);
                            let _ = PostMessageW(
                                Some(windows::Win32::Foundation::HWND(hwnd_raw as *mut _)),
                                message,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    } else {
                        break;
                    }
                }
                for h in watches {
                    // SAFETY: Matches FindFirstChangeNotificationW above.
                    unsafe {
                        let _ = FindCloseChangeNotification(h);
                    }
                }
            })
            .ok();
        match worker {
            Some(worker) => Some(Self {
                stop,
                worker: Some(worker),
            }),
            None => {
                // SAFETY: Matches CreateEventW above.
                unsafe {
                    let _ = CloseHandle(stop);
                }
                None
            }
        }
    }
}

impl Drop for StartMenuWatch {
    fn drop(&mut self) {
        use windows::Win32::{Foundation::CloseHandle, System::Threading::SetEvent};
        // SAFETY: Signals worker thread to exit, joins it, then closes event handle.
        unsafe {
            let _ = SetEvent(self.stop);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        unsafe {
            let _ = CloseHandle(self.stop);
        }
    }
}

/// Classifies an installed app deterministically by ID and display name.
#[must_use]
pub fn categorize_app(id: &str, name: &str) -> AppCategory {
    let hay = format!("{} {}", id.to_ascii_lowercase(), name.to_ascii_lowercase());
    let has_any = |needles: &[&str]| needles.iter().any(|needle| hay.contains(needle));

    if has_any(&[
        "visual studio",
        "vscode",
        "code.exe",
        "intellij",
        "pycharm",
        "clion",
        "rustrover",
        "webstorm",
        "android studio",
        "windowsterminal",
        "windows terminal",
        "powershell",
        "pwsh",
        "cmd.exe",
        "command prompt",
        "git",
        "github",
        "docker",
        "postman",
        "cursor",
        "antigravity",
        "neovim",
        "sublime",
    ]) {
        return AppCategory::Developer;
    }

    if has_any(&[
        "spotify",
        "apple music",
        "applemusic",
        "youtube music",
        "youtubemusic",
        "vlc",
        "photoshop",
        "premiere",
        "illustrator",
        "after effects",
        "audition",
        "canva",
        "gimp",
        "blender",
        "capcut",
        "paint",
        "photos",
        "obs",
        "cider",
        "tidal",
        "deezer",
        "clipchamp",
        "camera",
        "sound recorder",
        "media player",
    ]) {
        return AppCategory::Creativity;
    }

    if has_any(&[
        "chrome",
        "msedge",
        "edge",
        "firefox",
        "brave",
        "opera",
        "vivaldi",
        "arc",
        "discord",
        "whatsapp",
        "telegram",
        "unigram",
        "slack",
        "teams",
        "zoom",
        "outlook",
        "mail",
        "calendar",
        "onenote",
        "notion",
        "obsidian",
        "word",
        "excel",
        "powerpoint",
        "office",
        "libreoffice",
        "explorer",
        "notepad++",
    ]) {
        return AppCategory::Productivity;
    }

    if has_any(&[
        "settings",
        "calculator",
        "calc.exe",
        "notepad",
        "taskmgr",
        "task manager",
        "control panel",
        "snipping",
        "screen sketch",
        "magnifier",
        "narrator",
        "osk.exe",
        "regedit",
        "device manager",
        "disk cleanup",
        "resource monitor",
        "muelle settings",
        "muelle",
        "kirlo settings",
        "kirlo",
    ]) {
        return AppCategory::Utilities;
    }

    AppCategory::Other
}

/// Returns `true` when `s` is already a filesystem path, URI scheme, or `shell:` target.
#[must_use]
pub fn is_filesystem_or_uri(s: &str) -> bool {
    let bytes = s.as_bytes();
    let is_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    let is_unc = s.starts_with("\\\\");
    let lower = s.to_ascii_lowercase();
    let is_scheme =
        s.contains("://") || lower.starts_with("shell:") || lower.starts_with("ms-settings:");
    is_drive || is_unc || is_scheme
}

fn id_search_stem(id: &str) -> Option<String> {
    if !is_filesystem_or_uri(id) || crate::pins::strip_apps_folder(id).is_some() {
        return None;
    }
    Path::new(id)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(fold_search_text)
}

/// Lowercases text cleanly for Turkish (`İ` -> `i`, `I` -> `ı`, stripping combining dot U+0307
/// so Rust's `to_lowercase()` never splits `"İnternet"` into `["i", "nternet"]`).
#[must_use]
pub fn lower_turkish(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            'İ' => out.push('i'),
            'I' => out.push('ı'),
            '\u{0307}' => {}
            other => {
                for lc in other.to_lowercase() {
                    if lc != '\u{0307}' {
                        out.push(lc);
                    }
                }
            }
        }
    }
    out
}

/// Folds Turkish & diacritic letters into ASCII equivalents so both Turkish queries
/// (`fotoğraflar`, `görüntü`, `İstanbul`, `ışık`) and ASCII queries (`fotograflar`, `goruntu`,
/// `istanbul`, `isik`) match cleanly.
#[must_use]
pub fn fold_search_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            'İ' | 'I' | 'ı' | 'i' => out.push('i'),
            'ğ' | 'Ğ' => out.push('g'),
            'ş' | 'Ş' => out.push('s'),
            'ü' | 'Ü' => out.push('u'),
            'ö' | 'Ö' => out.push('o'),
            'ç' | 'Ç' => out.push('c'),
            '\u{0307}' => {}
            other => {
                for lc in other.to_lowercase() {
                    if lc != '\u{0307}' {
                        out.push(lc);
                    }
                }
            }
        }
    }
    out
}

fn word_prefix_match(name: &str, q: &str) -> bool {
    name.split(|c: char| !c.is_alphanumeric())
        .any(|word| !word.is_empty() && word.starts_with(q))
}

/// Curated Windows Settings (`ms-settings:`) search entries with bilingual EN + TR keywords.
struct WinSettingDef {
    uri: &'static str,
    en: &'static str,
    tr: &'static str,
    glyph: char,
    keywords: &'static str,
}

const WIN_SETTINGS: &[WinSettingDef] = &[
    WinSettingDef {
        uri: "ms-settings:display",
        en: "Display Settings",
        tr: "Ekran Ayarları",
        glyph: '\u{E7F4}',
        keywords: "display screen monitor resolution scale hdr brightness night light ekran goruntu cozunurluk parlaklik",
    },
    WinSettingDef {
        uri: "ms-settings:sound",
        en: "Sound Settings",
        tr: "Ses Ayarları",
        glyph: '\u{E767}',
        keywords: "sound audio volume speaker microphone output input ses hoparlor mikrofon",
    },
    WinSettingDef {
        uri: "ms-settings:apps-volume",
        en: "Volume Mixer",
        tr: "Ses Karıştırıcısı",
        glyph: '\u{E9E9}',
        keywords: "volume mixer app sound ses karistirici",
    },
    WinSettingDef {
        uri: "ms-settings:notifications",
        en: "Notifications",
        tr: "Bildirimler",
        glyph: '\u{EA8F}',
        keywords: "notifications alerts focus dnd bildirimler odak",
    },
    WinSettingDef {
        uri: "ms-settings:powersleep",
        en: "Power & Battery",
        tr: "Güç ve Pil",
        glyph: '\u{E83F}',
        keywords: "power battery sleep energy saver guc pil uyku enerji",
    },
    WinSettingDef {
        uri: "ms-settings:storagesense",
        en: "Storage",
        tr: "Depolama",
        glyph: '\u{EDA2}',
        keywords: "storage disk space cleanup depolama alan temizlik",
    },
    WinSettingDef {
        uri: "ms-settings:bluetooth",
        en: "Bluetooth & Devices",
        tr: "Bluetooth ve Cihazlar",
        glyph: '\u{E702}',
        keywords: "bluetooth devices mouse keyboard printer cihazlar kulaklik",
    },
    WinSettingDef {
        uri: "ms-settings:network",
        en: "Network & Internet",
        tr: "Ağ ve İnternet",
        glyph: '\u{E774}',
        keywords: "network internet wifi ethernet vpn proxy ag",
    },
    WinSettingDef {
        uri: "ms-settings:network-wifi",
        en: "Wi-Fi Settings",
        tr: "Wi-Fi Ayarları",
        glyph: '\u{E701}',
        keywords: "wifi wireless kablosuz",
    },
    WinSettingDef {
        uri: "ms-settings:network-ethernet",
        en: "Ethernet Settings",
        tr: "Ethernet Ayarları",
        glyph: '\u{E839}',
        keywords: "ethernet lan cable kablolu ag",
    },
    WinSettingDef {
        uri: "ms-settings:network-vpn",
        en: "VPN Settings",
        tr: "VPN Ayarları",
        glyph: '\u{E705}',
        keywords: "vpn network tunnel",
    },
    WinSettingDef {
        uri: "ms-settings:personalization",
        en: "Personalization",
        tr: "Kişiselleştirme",
        glyph: '\u{E771}',
        keywords: "personalization wallpaper background theme colors dark mode kisisellestirme duvar kagidi tema renk",
    },
    WinSettingDef {
        uri: "ms-settings:taskbar",
        en: "Taskbar Settings",
        tr: "Görev Çubuğu Ayarları",
        glyph: '\u{E75C}',
        keywords: "taskbar tray icons gorev cubugu",
    },
    WinSettingDef {
        uri: "ms-settings:appsfeatures",
        en: "Installed Apps",
        tr: "Yüklü Uygulamalar",
        glyph: '\u{E71D}',
        keywords: "apps programs uninstall features uygulamalar kaldir programlar",
    },
    WinSettingDef {
        uri: "ms-settings:defaultapps",
        en: "Default Apps",
        tr: "Varsayılan Uygulamalar",
        glyph: '\u{E8D2}',
        keywords: "default apps browser file association varsayilan uygulamalar",
    },
    WinSettingDef {
        uri: "ms-settings:startupapps",
        en: "Startup Apps",
        tr: "Başlangıç Uygulamaları",
        glyph: '\u{E7B5}',
        keywords: "startup autostart boot baslangic",
    },
    WinSettingDef {
        uri: "ms-settings:yourinfo",
        en: "Your Account",
        tr: "Hesabınız",
        glyph: '\u{E77B}',
        keywords: "account profile user photo microsoft hesap profil kullanici",
    },
    WinSettingDef {
        uri: "ms-settings:signinoptions",
        en: "Sign-in Options",
        tr: "Oturum Açma Seçenekleri",
        glyph: '\u{E8D7}',
        keywords: "password pin hello fingerprint sifre parola oturum",
    },
    WinSettingDef {
        uri: "ms-settings:dateandtime",
        en: "Date & Time",
        tr: "Tarih ve Saat",
        glyph: '\u{E823}',
        keywords: "date time clock timezone tarih saat",
    },
    WinSettingDef {
        uri: "ms-settings:regionlanguage",
        en: "Language & Region",
        tr: "Dil ve Bölge",
        glyph: '\u{F2B7}',
        keywords: "language region keyboard layout turkish dil bolge klavye",
    },
    WinSettingDef {
        uri: "ms-settings:mousetouchpad",
        en: "Mouse Settings",
        tr: "Fare Ayarları",
        glyph: '\u{E962}',
        keywords: "mouse pointer cursor speed sensitivity fare imlec",
    },
    WinSettingDef {
        uri: "ms-settings:typing",
        en: "Typing & Keyboard",
        tr: "Yazma ve Klavye",
        glyph: '\u{E765}',
        keywords: "keyboard typing klavye yazma",
    },
    WinSettingDef {
        uri: "ms-settings:gaming-gamemode",
        en: "Game Mode",
        tr: "Oyun Modu",
        glyph: '\u{E7FC}',
        keywords: "game mode gaming oyun modu",
    },
    WinSettingDef {
        uri: "ms-settings:privacy",
        en: "Privacy & Security",
        tr: "Gizlilik ve Güvenlik",
        glyph: '\u{E72E}',
        keywords: "privacy security permissions camera mic location gizlilik guvenlik izinler",
    },
    WinSettingDef {
        uri: "ms-settings:windowsdefender",
        en: "Windows Security",
        tr: "Windows Güvenliği",
        glyph: '\u{E83D}',
        keywords: "defender antivirus firewall security guvenlik virus",
    },
    WinSettingDef {
        uri: "ms-settings:windowsupdate",
        en: "Windows Update",
        tr: "Windows Update",
        glyph: '\u{E895}',
        keywords: "update upgrade patch guncelleme guncellestirme",
    },
    WinSettingDef {
        uri: "ms-settings:recovery",
        en: "Recovery",
        tr: "Kurtarma",
        glyph: '\u{E777}',
        keywords: "recovery reset restore kurtarma sifirla",
    },
    WinSettingDef {
        uri: "ms-settings:about",
        en: "System About",
        tr: "Sistem Hakkında",
        glyph: '\u{E946}',
        keywords: "about system specs cpu ram device info hakkinda sistem bilgi",
    },
    WinSettingDef {
        uri: "ms-settings:easeofaccess",
        en: "Accessibility",
        tr: "Erişilebilirlik",
        glyph: '\u{E776}',
        keywords: "accessibility narrator magnifier erisilebilirlik",
    },
    WinSettingDef {
        uri: "ms-settings:clipboard",
        en: "Clipboard Settings",
        tr: "Pano Ayarları",
        glyph: '\u{E77F}',
        keywords: "clipboard copy paste history pano gecmisi",
    },
    WinSettingDef {
        uri: "ms-settings:printers",
        en: "Printers & Scanners",
        tr: "Yazıcılar ve Tarayıcılar",
        glyph: '\u{E749}',
        keywords: "printer scanner yazici tarayici",
    },
    WinSettingDef {
        uri: "ms-settings:home",
        en: "Windows Settings",
        tr: "Windows Ayarları",
        glyph: '\u{E713}',
        keywords: "windows settings ayarlar denetim",
    },
];

/// Returns matching Windows Settings (`ms-settings:`) search entries for non-empty queries.
#[must_use]
pub fn search_windows_settings(query: &str, prefer_turkish: bool) -> Vec<AppEntry> {
    let q_fold = fold_search_text(query.trim());
    if q_fold.chars().count() < 2 {
        return Vec::new();
    }
    let mut scored: Vec<(u8, AppEntry)> = Vec::new();
    for def in WIN_SETTINGS {
        let title = if prefer_turkish { def.tr } else { def.en };
        let title_fold = fold_search_text(title);
        let alt_fold = fold_search_text(if prefer_turkish { def.en } else { def.tr });
        let kw_fold = fold_search_text(def.keywords);
        let tier = if title_fold == q_fold || alt_fold == q_fold {
            3
        } else if title_fold.starts_with(&q_fold)
            || word_prefix_match(&title_fold, &q_fold)
            || alt_fold.starts_with(&q_fold)
        {
            2
        } else if title_fold.contains(&q_fold)
            || alt_fold.contains(&q_fold)
            || word_prefix_match(&kw_fold, &q_fold)
        {
            1
        } else if kw_fold.contains(&q_fold) {
            0
        } else {
            continue;
        };
        scored.push((
            tier,
            AppEntry {
                id: def.uri.to_owned(),
                name: title.to_owned(),
                category: AppCategory::Utilities,
            },
        ));
    }
    scored.sort_by(|a, b| {
        Reverse(a.0)
            .cmp(&Reverse(b.0))
            .then_with(|| a.1.name.cmp(&b.1.name))
    });
    scored.into_iter().take(6).map(|(_, entry)| entry).collect()
}

/// Returns the Fluent/MDL2 icon glyph for a curated `ms-settings:` search result.
#[must_use]
pub fn windows_setting_glyph(id: &str) -> Option<char> {
    if !id.to_ascii_lowercase().starts_with("ms-settings:") {
        return None;
    }
    Some(
        WIN_SETTINGS
            .iter()
            .find(|def| def.uri.eq_ignore_ascii_case(id))
            .map_or('\u{E713}', |def| def.glyph),
    )
}

/// Scans Start Menu Programs and Desktop `.url` Internet Shortcuts (e.g. Steam games)
/// and returns `(display_name_from_filename, optional_icon_file)` for a matching `URL=`.
#[must_use]
pub fn resolve_url_shortcut_info(uri: &str) -> Option<(String, Option<String>)> {
    let key = uri.trim().to_ascii_lowercase();
    if !key.contains("://") {
        return None;
    }
    let mut roots = Vec::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        roots.push(
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Some(progdata) = std::env::var_os("PROGRAMDATA") {
        roots.push(
            PathBuf::from(progdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        roots.push(PathBuf::from(profile).join("Desktop"));
    }
    for root in roots {
        if let Some(found) = find_url_shortcut_in(&root, &key, 0) {
            return Some(found);
        }
    }
    None
}

fn find_url_shortcut_in(
    dir: &Path,
    uri_lower: &str,
    depth: usize,
) -> Option<(String, Option<String>)> {
    if depth > 4 {
        return None;
    }
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_url_shortcut_in(&path, uri_lower, depth + 1) {
                return Some(found);
            }
            continue;
        }
        let is_url = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("url"));
        if !is_url {
            continue;
        }
        if let Some((url, icon_file)) = parse_url_shortcut_file(&path)
            && url.eq_ignore_ascii_case(uri_lower)
        {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())?;
            return Some((stem, icon_file));
        }
    }
    None
}

/// Parses `[InternetShortcut]` fields (`URL=` and `IconFile=`) from a `.url` file.
#[must_use]
pub fn parse_url_shortcut_file(path: &Path) -> Option<(String, Option<String>)> {
    let raw = std::fs::read_to_string(path).ok()?;
    let mut url: Option<String> = None;
    let mut icon_file: Option<String> = None;
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            let val = v.trim().trim_matches('"');
            if k.trim().eq_ignore_ascii_case("URL") && !val.is_empty() {
                url = Some(val.to_owned());
            } else if k.trim().eq_ignore_ascii_case("IconFile") && !val.is_empty() {
                icon_file = Some(val.to_owned());
            }
        }
    }
    url.map(|u| (u, icon_file))
}

type RankedMatch<'a> = (&'a AppEntry, u8, bool, (u64, u64, u8), String);

fn usage_score_for(
    app: &AppEntry,
    usage: &HashMap<String, (u64, u64)>,
    pinned_boost: &HashSet<String>,
) -> (u64, u64, u8) {
    let lower = app.id.trim().to_ascii_lowercase();
    let best = usage.get(&lower).copied().unwrap_or((0, 0));
    let is_pinned = u8::from(pinned_boost.contains(&lower));
    (best.0, best.1, is_pinned)
}

/// Filters `apps` and ranks exact/prefix/word matches together with optional
/// launch-frequency prioritization (`prioritize_frequent`).
#[must_use]
pub fn filter_and_rank_apps<'a>(
    apps: &'a [AppEntry],
    query: &str,
    usage: &HashMap<String, (u64, u64)>,
    pinned_boost: &HashSet<String>,
    prioritize_frequent: bool,
) -> Vec<&'a AppEntry> {
    let q_exact = lower_turkish(query.trim());
    let q = fold_search_text(query.trim());
    if q.is_empty() {
        let mut all: Vec<(&'a AppEntry, (u64, u64, u8), String)> = apps
            .iter()
            .map(|app| {
                let score = if prioritize_frequent {
                    usage_score_for(app, usage, pinned_boost)
                } else {
                    (0, 0, 0)
                };
                (app, score, fold_search_text(&app.name))
            })
            .collect();
        if prioritize_frequent {
            all.sort_by(|a, b| {
                Reverse(a.1.0)
                    .cmp(&Reverse(b.1.0))
                    .then_with(|| Reverse(a.1.1).cmp(&Reverse(b.1.1)))
                    .then_with(|| Reverse(a.1.2).cmp(&Reverse(b.1.2)))
                    .then_with(|| a.2.cmp(&b.2))
            });
        }
        return all.into_iter().map(|(app, _, _)| app).collect();
    }

    let q_chars = q.chars().count();
    let mut matches: Vec<RankedMatch<'a>> = Vec::new();
    for app in apps {
        let name_exact = lower_turkish(&app.name);
        let name = fold_search_text(&app.name);
        let starts = name_exact.starts_with(&q_exact) || name.starts_with(&q);
        let tier = if name_exact == q_exact || name == q {
            3
        } else if starts || word_prefix_match(&name_exact, &q_exact) || word_prefix_match(&name, &q)
        {
            2
        } else if name_exact.contains(&q_exact) || name.contains(&q) {
            1
        } else if q_chars >= 2 && id_search_stem(&app.id).is_some_and(|stem| stem.contains(&q)) {
            0
        } else {
            continue;
        };
        let score = if prioritize_frequent {
            usage_score_for(app, usage, pinned_boost)
        } else {
            (0, 0, 0)
        };
        matches.push((app, tier, starts, score, name));
    }

    matches.sort_by(|a, b| {
        Reverse(a.1)
            .cmp(&Reverse(b.1))
            .then_with(|| Reverse(a.3.0).cmp(&Reverse(b.3.0)))
            .then_with(|| Reverse(a.3.1).cmp(&Reverse(b.3.1)))
            .then_with(|| Reverse(a.2).cmp(&Reverse(b.2)))
            .then_with(|| Reverse(a.3.2).cmp(&Reverse(b.3.2)))
            .then_with(|| a.4.cmp(&b.4))
    });
    matches.into_iter().map(|(app, _, _, _, _)| app).collect()
}

/// Filters `apps` by case-insensitive prefix and substring match against `query`.
#[must_use]
pub fn filter_apps<'a>(apps: &'a [AppEntry], query: &str) -> Vec<&'a AppEntry> {
    let empty_usage = HashMap::new();
    let empty_pins = HashSet::new();
    filter_and_rank_apps(apps, query, &empty_usage, &empty_pins, false)
}

/// Returns the signed-in Windows account name (or `User` fallback).
#[must_use]
pub fn current_user_name() -> String {
    env::var("USERNAME")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "User".to_owned())
}

/// Executes a Windows Lock, Sleep, Restart, or Shut down action.
pub fn execute_power_action(action: PowerAction) {
    match action {
        PowerAction::Lock => {
            // SAFETY: Parameterless Win32 session lock call.
            unsafe {
                let _ = LockWorkStation();
            }
        }
        PowerAction::Sleep => {
            // SAFETY: Requests system suspend without forcing wake or hibernate.
            unsafe {
                let _ = SetSuspendState(false, false, false);
            }
        }
        PowerAction::Restart => {
            let _ = Command::new("shutdown.exe")
                .args(["/r", "/t", "0"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }
        PowerAction::Shutdown => {
            let _ = Command::new("shutdown.exe")
                .args(["/s", "/t", "0"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }
    }
}

/// Enumerates installed launchable applications from `shell:AppsFolder` off the UI thread.
#[must_use]
pub fn enumerate_installed_apps() -> Vec<AppEntry> {
    let mut entries = Vec::new();
    let mut seen_names = HashSet::new();
    // SAFETY: Balanced COM initialization for enumeration on this thread.
    let com_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    let uninit = com_hr.is_ok();
    if com_hr.is_err() && com_hr != RPC_E_CHANGED_MODE {
        return entries;
    }
    // SAFETY: Queries the virtual Apps folder and steps an IEnumShellItems cursor.
    let items_result: windows::core::Result<IEnumShellItems> = unsafe {
        SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)
            .and_then(|folder: IShellItem| folder.BindToHandler(None, &BHID_EnumItems))
    };
    if let Ok(enumerator) = items_result {
        let mut batch = [const { None::<IShellItem> }; 32];
        loop {
            let mut fetched = 0u32;
            // SAFETY: Valid output array matching `batch.len()`.
            let hr = unsafe { enumerator.Next(&mut batch, Some(&mut fetched)) };
            if fetched == 0 {
                break;
            }
            for item in batch.iter_mut().take(fetched as usize) {
                let Some(shell_item) = item.take() else {
                    continue;
                };
                if let Some((name, id)) = read_shell_app(&shell_item) {
                    let key = name.to_lowercase();
                    if seen_names.insert(key) {
                        let category = categorize_app(&id, &name);
                        entries.push(AppEntry { id, name, category });
                    }
                }
            }
            if hr.is_err() || (fetched as usize) < batch.len() {
                break;
            }
        }
    }
    if uninit {
        // SAFETY: Matches successful CoInitializeEx on this thread.
        unsafe { CoUninitialize() };
    }
    entries.sort_by_key(|a| a.name.to_lowercase());
    entries
}

/// Reads an already-cached icon image for `id` on disk (< 1 ms), or `None` if not yet cached.
#[must_use]
pub fn cached_app_icon(id: &str, size: u32) -> Option<IconImage> {
    crate::icon_cache::IconCache::default().get_cached(id, size)
}

/// Resolves an icon image for an `AppEntry.id` via disk cache and Windows Shell on an initialized STA thread.
#[must_use]
pub fn load_app_icon_cached(id: &str, size: u32) -> Option<IconImage> {
    if let Ok(visual) = crate::icon_cache::IconCache::default().get(id, size) {
        return Some(visual.icon);
    }
    load_app_icon(id, size)
}

/// Resolves an icon image for an `AppEntry.id` on a background thread.
#[must_use]
pub fn load_app_icon(id: &str, size: u32) -> Option<IconImage> {
    if let Ok(icon) = icons::load_icon(id, size) {
        return Some(icon);
    }
    let clean = id
        .strip_prefix("shell:AppsFolder\\")
        .or_else(|| id.strip_prefix("shell:appsfolder\\"))
        .unwrap_or(id);
    let com_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    let uninit = com_hr.is_ok();
    let icon = if com_hr.is_ok() || com_hr == RPC_E_CHANGED_MODE {
        // SAFETY: Resolves child item inside AppsFolder for icon extraction.
        let item = unsafe {
            SHCreateItemInKnownFolder::<_, IShellItem>(
                &FOLDERID_AppsFolder,
                KF_FLAG_DEFAULT,
                &HSTRING::from(clean),
            )
        }
        .ok();
        item.and_then(|item| icons::item_icon(&item, size))
    } else {
        None
    };
    if uninit {
        // SAFETY: Matches successful CoInitializeEx on this thread.
        unsafe { CoUninitialize() };
    }
    icon
}

fn read_shell_app(item: &IShellItem) -> Option<(String, String)> {
    let name = display_name(item, SIGDN_NORMALDISPLAY)?;
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.starts_with("ms-resource:") || trimmed.starts_with("@{") {
        return None;
    }
    let parsing = display_name(item, SIGDN_DESKTOPABSOLUTEPARSING)
        .or_else(|| display_name(item, SIGDN_PARENTRELATIVEPARSING))?;

    let (prop_target, prop_args) =
        item.cast::<IShellItem2>()
            .ok()
            .map_or((None, String::new()), |i2| {
                // SAFETY: Read-only shell property lookups freed via CoTaskMemFree.
                unsafe {
                    let t = i2
                        .GetString(&PKEY_Link_TargetParsingPath)
                        .ok()
                        .and_then(|p| take_pwstr(p));
                    let a = i2
                        .GetString(&PKEY_Link_Arguments)
                        .ok()
                        .and_then(|p| take_pwstr(p))
                        .map_or_else(String::new, |s| s.trim().to_owned());
                    (t, a)
                }
            });

    let launch_id = if parsing.starts_with('{') {
        if let Some(tgt) = prop_target.as_deref()
            && is_filesystem_or_uri(tgt)
            && !tgt.contains("://")
        {
            if !crate::pins::app_exists(tgt) {
                // Dead AppsFolder shortcut pointing at an uninstalled/upgraded binary:
                // skip it so it cannot linger or shadow the live replacement entry.
                return None;
            }
            if prop_args.is_empty() && !crate::pins::is_separate_app(&parsing, tgt) {
                crate::tracker::normalize_id(tgt)
            } else {
                format!("shell:AppsFolder\\{parsing}")
            }
        } else if let Some(expanded) = crate::pins::expand_known_folder_path(&parsing) {
            if !crate::pins::app_exists(&expanded) {
                return None;
            }
            if prop_args.is_empty() {
                crate::tracker::normalize_id(&expanded)
            } else {
                format!("shell:AppsFolder\\{parsing}")
            }
        } else {
            format!("shell:AppsFolder\\{parsing}")
        }
    } else if is_filesystem_or_uri(&parsing) {
        if !parsing.contains("://") && !crate::pins::app_exists(&parsing) {
            return None;
        }
        if parsing.contains("://") {
            parsing
        } else {
            crate::tracker::normalize_id(&parsing)
        }
    } else {
        if let Some(tgt) = prop_target.as_deref()
            && is_filesystem_or_uri(tgt)
            && !tgt.contains("://")
            && !crate::pins::app_exists(tgt)
        {
            return None;
        }
        format!("shell:AppsFolder\\{parsing}")
    };
    let trimmed = if trimmed.contains("://") {
        resolve_url_shortcut_info(trimmed)
            .map(|(n, _)| n)
            .unwrap_or_else(|| trimmed.to_owned())
    } else {
        trimmed.to_owned()
    };
    Some((trimmed, launch_id))
}

unsafe fn take_pwstr(ptr: PWSTR) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Caller passes COM-allocated PWSTR.
    unsafe {
        let s = ptr.to_string().ok();
        CoTaskMemFree(Some(ptr.0.cast()));
        s.filter(|v| !v.is_empty())
    }
}

/// Opens Windows Installed Apps settings navigated to the app (default), or attempts
/// direct app uninstallation first without opening Settings when `direct` is enabled.
pub fn uninstall_app(id: &str, name: &str, direct: bool) -> Result<(), String> {
    let resolved = crate::pins::expand_known_folder_path(id)
        .or_else(|| crate::pins::apps_folder_target(id).map(|(t, _)| t))
        .unwrap_or_else(|| id.to_owned());

    if direct {
        if let Some((cmd, args)) = lookup_uninstall_command(&resolved, name, true) {
            if let Err(err) = crate::launcher::open_with_args(&cmd, args.as_deref()) {
                return Err(err.to_string());
            }
            return Ok(());
        }
        if let Some(pkg_family) = id
            .strip_prefix("shell:AppsFolder\\")
            .and_then(|s| s.split('!').next())
            .filter(|p| {
                p.contains('_')
                    && p.len() <= 160
                    && p.chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            })
        {
            let pkg_prefix = pkg_family.rsplit_once('_').map_or(pkg_family, |(p, _)| p);
            if !pkg_prefix.is_empty()
                && Command::new("powershell.exe")
                    .args([
                        "-NoProfile",
                        "-WindowStyle",
                        "Hidden",
                        "-Command",
                        &format!(
                            "Get-AppxPackage -Name '{pkg_prefix}' | Remove-AppxPackage -ErrorAction Stop"
                        ),
                    ])
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn()
                    .is_ok()
            {
                return Ok(());
            }
        }
    }

    let search_term = if !name.trim().is_empty() {
        name.trim().to_owned()
    } else {
        Path::new(&resolved)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_owned()
    };
    crate::launcher::open("ms-settings:appsfeatures").map_err(|e| e.to_string())?;
    if !search_term.is_empty() {
        std::thread::Builder::new()
            .name("muelle-settings-search".into())
            .spawn(move || {
                focus_installed_apps_search(&search_term);
            })
            .ok();
    }
    Ok(())
}

fn split_command_and_args(raw: &str) -> Option<(String, Option<String>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        let exe = rest[..end].trim().to_owned();
        let args = rest[end + 1..].trim();
        return (!exe.is_empty()).then(|| (exe, (!args.is_empty()).then(|| args.to_owned())));
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(pos) = lower.find(".exe") {
        let split_at = pos + 4;
        let exe = trimmed[..split_at].trim().to_owned();
        let args = trimmed[split_at..].trim();
        return (!exe.is_empty()).then(|| (exe, (!args.is_empty()).then(|| args.to_owned())));
    }
    None
}

fn lookup_uninstall_command(
    id: &str,
    app_name: &str,
    quiet: bool,
) -> Option<(String, Option<String>)> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey,
        RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
    };

    let exe_name = Path::new(id)
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|s| s.ends_with(".exe"));
    let exe_stem = exe_name
        .as_deref()
        .map(|s| s.trim_end_matches(".exe").to_owned())
        .unwrap_or_default();
    let app_name_lc = app_name.trim().to_ascii_lowercase();
    if exe_name.is_none() && app_name_lc.is_empty() {
        return None;
    }

    let roots: [(HKEY, windows::core::PCWSTR); 3] = [
        (
            HKEY_CURRENT_USER,
            windows::core::w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall"),
        ),
        (
            HKEY_LOCAL_MACHINE,
            windows::core::w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall"),
        ),
        (
            HKEY_LOCAL_MACHINE,
            windows::core::w!(r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"),
        ),
    ];

    for (root, subkey) in roots {
        let mut parent = HKEY::default();
        // SAFETY: Read-only registry enumeration; key handles always closed.
        if unsafe { RegOpenKeyExW(root, subkey, Some(0), KEY_READ, &mut parent) }.is_err() {
            continue;
        }
        let mut idx = 0u32;
        loop {
            let mut name_buf = [0u16; 260];
            let mut len = name_buf.len() as u32;
            let hr = unsafe {
                RegEnumKeyExW(
                    parent,
                    idx,
                    Some(PWSTR(name_buf.as_mut_ptr())),
                    &mut len,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if hr.is_err() {
                break;
            }
            idx += 1;
            let entry_name = String::from_utf16_lossy(&name_buf[..len as usize]);
            let mut child = HKEY::default();
            if unsafe {
                RegOpenKeyExW(
                    parent,
                    &HSTRING::from(entry_name.as_str()),
                    Some(0),
                    KEY_READ,
                    &mut child,
                )
            }
            .is_err()
            {
                continue;
            }
            let read_sz = |val: windows::core::PCWSTR| -> Option<String> {
                let mut bytes = 0u32;
                unsafe {
                    RegGetValueW(
                        child,
                        None,
                        val,
                        RRF_RT_REG_SZ,
                        None,
                        None,
                        Some(&mut bytes),
                    )
                    .ok()
                    .ok()?;
                }
                if bytes < 2 {
                    return None;
                }
                let mut buf = vec![0u16; (bytes as usize) / 2 + 1];
                unsafe {
                    RegGetValueW(
                        child,
                        None,
                        val,
                        RRF_RT_REG_SZ,
                        None,
                        Some(buf.as_mut_ptr().cast()),
                        Some(&mut bytes),
                    )
                    .ok()
                    .ok()?;
                }
                let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                Some(String::from_utf16_lossy(&buf[..n]))
            };
            let display_icon = read_sz(windows::core::w!("DisplayIcon"))
                .unwrap_or_default()
                .to_ascii_lowercase();
            let display_name = read_sz(windows::core::w!("DisplayName"))
                .unwrap_or_default()
                .to_ascii_lowercase();
            let matched = exe_name
                .as_deref()
                .is_some_and(|exe| display_icon.contains(exe))
                || (!exe_stem.is_empty() && display_name == exe_stem)
                || (!app_name_lc.is_empty()
                    && (display_name == app_name_lc
                        || (app_name_lc.len() >= 4 && display_name.starts_with(&app_name_lc))));
            let cmd_raw = if matched {
                quiet
                    .then(|| read_sz(windows::core::w!("QuietUninstallString")))
                    .flatten()
                    .or_else(|| read_sz(windows::core::w!("UninstallString")))
            } else {
                None
            };
            unsafe {
                let _ = RegCloseKey(child);
            }
            if let Some(raw) = cmd_raw
                && let Some((exe, args)) = split_command_and_args(&raw)
            {
                let fixed_args = if exe.to_ascii_lowercase().ends_with("msiexec.exe") {
                    args.map(|a| a.replace("/I{", "/X{").replace("/i{", "/X{"))
                } else {
                    args
                };
                unsafe {
                    let _ = RegCloseKey(parent);
                }
                return Some((exe, fixed_args));
            }
        }
        unsafe {
            let _ = RegCloseKey(parent);
        }
    }
    None
}

fn focus_installed_apps_search(query: &str) {
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationValuePattern, TreeScope_Descendants,
        UIA_ControlTypePropertyId, UIA_EditControlTypeId, UIA_ValuePatternId,
    };
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowTextW};
    use windows::core::w;

    // SAFETY: Balanced STA COM init on this one-shot worker thread for UIA navigation.
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    if hr.is_err() && hr != RPC_E_CHANGED_MODE {
        return;
    }
    for _ in 0..24 {
        std::thread::sleep(std::time::Duration::from_millis(160));
        // SAFETY: Read-only window enumeration matching Windows Settings frame.
        let settings_hwnd = unsafe {
            let mut title = [0u16; 128];
            let hwnd = FindWindowW(w!("ApplicationFrameWindow"), None).ok();
            hwnd.filter(|&w| {
                let len = GetWindowTextW(w, &mut title);
                let text = String::from_utf16_lossy(&title[..len as usize]);
                text.contains("Settings") || text.contains("Ayarlar") || !text.is_empty()
            })
        };
        let Some(hwnd) = settings_hwnd else {
            continue;
        };
        let filled = (|| -> windows::core::Result<bool> {
            // SAFETY: UIA queries on the Settings window we just located.
            unsafe {
                let uia: IUIAutomation = windows::Win32::System::Com::CoCreateInstance(
                    &CUIAutomation,
                    None,
                    windows::Win32::System::Com::CLSCTX_INPROC_SERVER,
                )?;
                let root = uia.ElementFromHandle(hwnd)?;
                let edit_cond = uia.CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &UIA_EditControlTypeId.0.into(),
                )?;
                let edits = root.FindAll(TreeScope_Descendants, &edit_cond)?;
                let count = edits.Length()?;
                for idx in 0..count {
                    let el = edits.GetElement(idx)?;
                    if let Ok(vp) =
                        el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    {
                        let _ = el.SetFocus();
                        vp.SetValue(&windows::core::BSTR::from(query))?;
                        return Ok(true);
                    }
                }
                Ok(false)
            }
        })();
        if matches!(filled, Ok(true)) {
            break;
        }
    }
    if hr.is_ok() {
        // SAFETY: Balances successful CoInitializeEx above.
        unsafe { CoUninitialize() };
    }
}

fn display_name(item: &IShellItem, sigdn: windows::Win32::UI::Shell::SIGDN) -> Option<String> {
    // SAFETY: Transfers and frees COM-allocated PWSTR cleanly.
    unsafe {
        let ptr: PWSTR = item.GetDisplayName(sigdn).ok()?;
        let s = ptr.to_string().ok();
        CoTaskMemFree(Some(ptr.0.cast()));
        s
    }
}
