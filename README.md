<div align="center">

<img width="128" height="128" alt="Kirlo Logo" src="assets/brand/kirlo-preview.png" />

# Kirlo

### A modern, macOS-inspired Windows 10 & 11 desktop shell — Dock, Menu Bar, Start Menu, Control Center, Notification Center, and Window Switchers

[![Platform](https://img.shields.io/badge/Windows-10%20%2F%2011%20(x64)-0078D6?style=flat-square&logo=windows)](https://github.com/NoramuAIO/Kirlo/releases)
[![Built With](https://img.shields.io/badge/Built%20with-Rust%20%2B%20Tauri-dea584?style=flat-square&logo=rust)](Cargo.toml)
[![Fork of Muelle](https://img.shields.io/badge/Fork%20of-crafter--station%2FMuelle-6e5494?style=flat-square&logo=github)](https://github.com/crafter-station/Muelle)
[![License: MIT](https://img.shields.io/badge/License-MIT-2ea44f?style=flat-square)](LICENSE)

**English** · [Español](README.es.md) · [Français](README.fr.md)

[Features](#-whats-new-in-kirlo) · [Core Dock & Menu Bar](#-core-dock--menu-bar-features) · [Install](#-install) · [Build from Source](#-build-from-source) · [Live Configs](#-live-per-surface-configuration) · [Privacy](#-privacy) · [Credits](#-credits--license)

</div>

> **Independent Fork Notice:** **Kirlo** is an independent fork of **[Muelle](https://github.com/crafter-station/Muelle)** by **[crafter-station](https://github.com/crafter-station)** (MIT License). It is maintained independently with its own roadmap, branding, and releases, and is not affiliated with or endorsed by upstream Muelle.
> Kirlo preserves Muelle's native DirectComposition/Direct2D architecture and lightweight footprint (while selectively porting upstream fixes through `v0.1.48`–`v0.1.49`), and expands it into a complete custom Windows shell with its own Start Menu, Control Center, Notification & Focus Center, custom Alt+Tab / Win+Tab switchers, flexible Dock widgets, and an interactive AI Usage dashboard.

---

## ✨ What's New in Kirlo

Beyond upstream Muelle's dock and menu bar, Kirlo replaces and unifies the surrounding Windows shell surfaces in native GPU-composited Rust:

| Surface | Highlights |
| :--- | :--- |
| **Custom Start Menu** | Dedicated high-priority `Win`-key hook thread (works reliably around fullscreen apps and games), frequent-app ranking, Windows Settings search, Turkish keyboard/IME & `Ctrl+A` editing support, category cards & popup widget, custom & hideable built-in categories, scrollable/capped Pinned bar, direct uninstall mode, Steam `.url` game titles & artwork, live Start Menu folder watcher, and automatic versioned-upgrade migration. |
| **Control Center & Volume Mixer** | Frosted-glass Quick Settings (`Win+A`, `Ctrl+Win+V`) with hardware-aware Wi-Fi & Bluetooth toggles, smooth GPU-interpolated volume sliders, audio output picker, and a **per-app Volume Mixer**. |
| **Notification, Calendar & Focus Center** | Custom frosted toast banners (`notificationsCustomToasts`) with interactive `<action>` buttons (e.g., Windows Clock Timer/Alarm **Dismiss** & **Snooze** via UI Automation), native banner suppression, full Calendar with month/year view switching, and a built-in Focus timer. |
| **Custom Alt+Tab & Win+Tab** | GPU-composited Alt+Tab switcher that preserves maximized window states without shrinking windows, plus a custom Win+Tab Task View supporting virtual desktop switching and moving windows across desktops. |
| **Flexible Dock Widgets & Status Placement** | Weather card (Bas Milius Meteocons SVGs, animated forecast hero, 24-hour rolling timeline), Dock Clock, and right-side Menu Bar status items (Control Center, Sound, Network, Bluetooth, Battery, Search, Task View, Widgets, Notifications) can be toggled individually or placed across the Menu Bar and 4 Dock positions (`farLeft`, `dockLeft`, `dockRight`, `farRight`). |
| **AI Usage Dashboard** | Track quotas for **Claude Code**, **Codex**, **OpenCode Go**, **Z.ai GLM Coding Plan**, **Gemini CLI**, and **Antigravity** independently in the Menu Bar and/or Dock, in compact pill mode or detailed Direct2D charted history mode. |
| **Smart Shell Ergonomics** | Screen-edge flush anchoring when widgets open while the Dock or Menu Bar is hidden, optional Always-Visible work-area reservation (`dockReserveSpace`), system-host/installer Dock filtering (`dockHideSystemHosts`), compact hover-preview media capsule, custom frosted Hidden Icons overflow with native tray left/right-click support, and optional `runAsAdmin` elevation for elevated fullscreen games. |
| **Categorized & Searchable Settings** | Reorganized Tauri Settings app with instant search across all options, live auto-saving, and **10 languages** (English, Turkish, Spanish, French, Simplified Chinese, Hindi, Arabic, Bengali, Portuguese, and Russian). |

---

## 🧩 Core Dock & Menu Bar Features

Inherited and refined from **[Muelle](https://github.com/crafter-station/Muelle)**:

- **Glass-style Dock** with smooth cursor-based magnification and **Bottom, Left, or Right** screen placement.
- **App Management**: Launch, pin, reorder, group pinned apps into folders (drop one onto another, click to fan out), drag & drop files onto apps, Downloads, or Recycle Bin, and open native Windows Jump Lists on right-click.
- **Live Window Previews & Genie Effect**: Hover multi-window apps for live titled previews (scroll to browse, hover to peek, click to switch); minimized windows fold into their Dock icon with the Genie animation or appear as live thumbnails on the Dock.
- **Visibility Modes**: **Always visible** (with optional maximized-window work-area reservation), **Automatic** (smooth slide/fade auto-hide with configurable speed), or **Intelligent** (hides only when an active window overlaps the Dock/Menu Bar).
- **Appearance & Wallpapers**: Follow Windows theme or choose Light, Dark, Frosted Glass, Clear, or Liquid Glass, plus custom hiding background colors/opacity and a bundled wallpaper gallery with rotation.
- **Top Menu Bar**: Active app name, clock, network (Ethernet opens `ms-settings:network-ethernet`), mouse-wheel volume & media controls, system monitor (CPU, memory, network speed), microphone/camera indicators, hidden tray icons, accessory battery levels for compatible wireless mice & headsets, and multi-monitor mirroring.
- **Animated Pixel-Art Mascots**: Santa, Claude's crab, cat, fox, capybara, mochi, and girl companions reacting to system events, AI usage, battery, and optional break reminders.
- **Reliable App Launching & Fresh Icons**: Preserves `.lnk` working directories (`Start in`), command-line arguments, and on-disk casing (fixing apps like OBS Studio and Epic Games Launcher), while fingerprinting file sizes, timestamps, shortcuts, and MSIX package paths (`WDI5` cache) so updated app icons never get stuck.

> The Genie effect is **on by default** and can be disabled in **Settings → Windows**. While enabled, Kirlo temporarily disables Windows' built-in minimize transitions for tracked windows and restores them cleanly on exit.

---

## 📦 Install

### Direct Installer (Recommended)

1. Download the latest **`Kirlo_1.0.0_x64-setup.exe`** (or **`Kirlo-Setup.exe`**) from [Releases](https://github.com/NoramuAIO/Kirlo/releases) (or build it locally with `.\scripts\build-installer.ps1`).
2. Run the installer on **Windows 10 (version 1903 or later)** or **Windows 11 (64-bit)**. It installs per-user without requiring administrator privileges.
3. Because community builds are unsigned, Windows SmartScreen may show a warning — choose **More info → Run anyway**.
4. Launch **Kirlo** from the Start menu and right-click the Dock or Menu Bar to open **Settings**.

### WinGet Manifests

Validated WinGet manifests for `NoramuAIO.Kirlo` are included under `packaging/winget/manifests/n/NoramuAIO/Kirlo/`:

```powershell
# Install directly from the local manifest directory (requires winget local manifest setting enabled)
winget install --manifest packaging/winget/manifests/n/NoramuAIO/Kirlo/1.0.0
```

Once submitted and indexed in `microsoft/winget-pkgs`, Kirlo can also be installed directly with:

```powershell
winget install NoramuAIO.Kirlo
```

> **Tip for elevated fullscreen games:** If you play games that run as Administrator (such as anti-cheat titles) and want the `Win` key to always open Kirlo's Start Menu over them, enable **Settings → System → Run as administrator**.

---

## 🛠️ Build from Source

### Prerequisites

- **Windows 10 (1903+)** or **Windows 11 (x64)** *(Windows 11 enables native glass backdrop blur; Windows 10 renders solid surfaces)*
- **Rust** (MSVC toolchain) + **Visual Studio C++ Build Tools**
- **Node.js** and **pnpm**
- *(Optional, for building the installer)* **NSIS** (`makensis`)

### Run Kirlo Dock in development

```powershell
cargo run -p muelle
```

Kirlo hides the native Windows taskbar while running. Press **Ctrl+C** to exit cleanly and restore the taskbar. If you ever need to restore the taskbar manually:

```powershell
cargo run -p muelle -- --restore
```

### Run Settings in development

With the dock running, open a second terminal:

```powershell
cd apps\settings
pnpm install
pnpm tauri dev
```

Frontend changes hot-reload automatically and apply live to the running dock.

### Build the Windows Installer (NSIS)

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\build-installer.ps1
```

Outputs `target\release\bundle\nsis\Kirlo_<version>_x64-setup.exe`.

### Verification & Tests

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
pnpm --dir apps/settings test
pnpm --dir apps/settings build
```

---

## ⚙️ Live Per-Surface Configuration

In addition to the visual Settings app, Kirlo writes human-readable JSON config files under `%APPDATA%\Muelle\configs\` that hot-reload automatically when edited:

- `dock.json` — Dock layout, placement, hiding colors, and widget positions
- `menubar.json` — Menu Bar dimensions, typography, right-side status items, and wheel step
- `start.json` — Start Menu layout, pinned limits, categories, and context menu options
- `calendar.json` — Notification & Calendar Center sections, week start, and theme
- `control_center.json` — Control Center layout and tiles
- `alt_tab.json` / `win_tab.json` — Custom switcher appearance and behavior
- `accessories.json` — Wireless accessory battery popup preferences

---

## 🗂️ Project Layout

| Path | Purpose |
| :--- | :--- |
| `apps/dock` | Native Windows shell binary (Dock, Menu Bar, Start Menu, Control Center, Notifications, Switchers, Popups) |
| `apps/settings` | Tauri + React desktop Settings application |
| `crates/muelle-core` | Platform-independent layout, magnification, roster, and spring animation logic |
| `crates/muelle-shell` | Windows Win32/COM/DWM/UIA shell integration (hooks, launcher, pins, icon cache, notifications, audio mixer) |
| `crates/muelle-config` | Shared configuration schema, live per-surface configs, app usage & AI usage history persistence |
| `assets/brand` | Kirlo logos and icons |
| `scripts` | Build and NSIS installer packaging scripts |

---

## 🔒 Privacy

Kirlo collects **no telemetry** and sends nothing to any Kirlo or Muelle servers. All network features are optional and can be disabled in Settings:

- **AI Provider Usage:** Queries only the local sign-in/session of AI tools you already run (Claude Code, Codex, OpenCode Go, Z.ai GLM Coding Plan, Gemini CLI, Antigravity) while enabled. Credentials remain in memory and are never stored by Kirlo.
- **Weather:** When enabled, sends approximate coordinates or a manually searched city to [Open-Meteo](https://open-meteo.com/) (location search via [GeoNames](https://www.geonames.org/), CC BY 4.0) and uses [BigDataCloud](https://www.bigdatacloud.com/docs/free-api/free-reverse-geocode-to-city-api) only when Windows location consent is granted for automatic city naming. Turning weather off stops all requests.
- **Updates:** Automatic update checks can be toggled off in **Settings → System**.

---

## 🙏 Credits & License

- **Upstream Foundation:** Forked from **[Muelle](https://github.com/crafter-station/Muelle)** by **[crafter-station](https://github.com/crafter-station)** and all Muelle contributors. Huge thanks to the Muelle team for creating the original native Windows dock architecture, Genie effect, mascot system, and core shell crates.
- **Weather Icons:** Vector weather glyphs by **[Bas Milius — Meteocons](https://github.com/basmilius/weather-icons)** (MIT License).
- **License:** Distributed under the **[MIT License](LICENSE)**, matching upstream Muelle.
