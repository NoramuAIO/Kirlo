//! Persisted dock preferences, pinned apps and menu-bar coordination.

use std::{env, path::Path, sync::Arc};

use anyhow::{Context, Result};
use muelle_config::{Config, DockGroup};
use muelle_core::roster::{Group, Roster};
use muelle_shell::{
    pins::{app_exists, taskbar_pins, taskbar_pins_if_readable},
    system::{monitor_at, monitor_rects, primary_monitor},
    tracker::{self, normalize_id},
};

use crate::{
    assets::fallback_name,
    media,
    menubar::{MenuBar, MenuBarWidgets},
    strings,
};

use super::{App, Role};

pub(super) fn explorer_id() -> String {
    normalize_id(&format!(
        "{}\\explorer.exe",
        env::var("WINDIR").unwrap_or_default()
    ))
}

/// Saved settings or, on first launch, the defaults with the apps pinned to
/// the Windows taskbar.
pub(super) fn load_config() -> Config {
    let path = muelle_config::default_path();
    match muelle_config::load(&path) {
        Ok(Some(config)) => config,
        Ok(None) => {
            let pins = taskbar_pins();
            let config = Config {
                pinned: pins.clone(),
                taskbar_pins: Some(pins),
                ..Config::default()
            };
            match muelle_config::update(&path, |saved| Ok(saved.unwrap_or_else(|| config.clone())))
            {
                Ok(saved) => saved,
                Err(error) => {
                    eprintln!("muelle: {error}");
                    config
                }
            }
        }
        Err(error) => {
            // Do not overwrite it; the user may want to repair the file.
            eprintln!("muelle: {error}; se usan los valores por defecto");
            Config::default()
        }
    }
}

/// Apply only Explorer's built-in pin, preserving the order of all other apps.
pub(super) fn apply_explorer_pin(roster: &mut Roster, pinned: bool) {
    let explorer = explorer_id();
    if pinned {
        let before = roster.pinned().iter().find(|id| **id != explorer).cloned();
        roster.pin_before(&explorer, before.as_deref());
    } else {
        roster.unpin(&explorer);
        roster.forget_recent(&explorer);
    }
}

pub(super) fn roster_from(config: &Config) -> Roster {
    let explorer = explorer_id();
    let mut pinned = config.pinned.clone();
    pinned.retain(|id| *id != explorer);
    let groups = config
        .groups
        .iter()
        .map(|group| Group {
            id: group.id.clone(),
            apps: group
                .apps
                .iter()
                .filter(|id| **id != explorer)
                .cloned()
                .collect(),
        })
        .collect();
    let recent = if config.dock_hide_system_hosts {
        config
            .recent
            .iter()
            .filter(|id| !tracker::is_dock_ignored_app(id) || pinned.contains(id))
            .cloned()
            .collect()
    } else {
        config.recent.clone()
    };
    let mut roster = Roster::new(pinned, recent).with_groups(groups);
    apply_explorer_pin(&mut roster, config.pin_explorer);
    roster
}

pub(super) fn save_settings(roster: &Roster, config: &Config) {
    if let Err(error) = save_dock_config(&muelle_config::default_path(), roster, config, false) {
        eprintln!("muelle: {error}");
    }
}

pub(super) fn save_dock_config(
    path: &Path,
    roster: &Roster,
    config: &Config,
    toggle_hide: bool,
) -> Result<Config> {
    let saved = muelle_config::update(path, |saved| {
        let mut saved = saved.unwrap_or_else(|| config.clone());
        saved.pinned = roster.pinned().to_vec();
        saved.groups = roster
            .groups()
            .iter()
            .map(|group| DockGroup {
                id: group.id.clone(),
                apps: group.apps.clone(),
            })
            .collect();
        saved.recent = roster.recent().to_vec();
        saved.taskbar_pins.clone_from(&config.taskbar_pins);
        if toggle_hide {
            saved.auto_hide = !saved.hides_automatically();
            saved.smart_hide = false;
        }
        Ok(saved)
    })?;
    Ok(saved)
}

/// Takes the shortcuts folder out of the dock. Only that preference changes
/// on disk: Settings owns the others and may have changed them since.
pub(super) fn forget_shortcuts_folder(config: &Config) -> Result<()> {
    muelle_config::update(&muelle_config::default_path(), |saved| {
        let mut saved = saved.unwrap_or_else(|| config.clone());
        saved.shortcuts_folder = None;
        Ok(saved)
    })?;
    Ok(())
}

pub(super) fn fixed_item_preference(role: Role) -> Option<&'static str> {
    match role {
        Role::Start => Some("showStart"),
        Role::Folder => Some("showDownloads"),
        Role::Trash => Some("showTrash"),
        _ => None,
    }
}

/// Hides only the shortcut. No folder, file or Windows pin is removed.
pub(super) fn hide_fixed_item(path: &std::path::Path, role: Role) -> Result<Config> {
    let key = fixed_item_preference(role).context("el elemento no es un acceso fijo")?;
    let patch = serde_json::Map::from_iter([(key.to_owned(), serde_json::Value::Bool(false))]);
    Ok(muelle_config::update_preferences(path, patch)?)
}

impl App {
    /// The settings app saved a change: read it and apply what differs.
    pub(super) fn reload_config(&mut self) -> Result<()> {
        self.close_preview();
        self.close_group_view();
        let Ok(Some(saved)) = muelle_config::load(&muelle_config::default_path()) else {
            return Ok(());
        };
        self.apply_saved_config(saved)
    }

    pub(super) fn apply_saved_config(&mut self, saved: Config) -> Result<()> {
        // Pinned and recent apps belong to the dock; the settings app only
        // changes the rest.
        let config = Config {
            pinned: self.config.pinned.clone(),
            groups: self.config.groups.clone(),
            recent: self.config.recent.clone(),
            taskbar_pins: self.config.taskbar_pins.clone(),
            ..saved
        };
        if config == self.config {
            return self.detailed_configs_changed();
        }
        if config.weather_temperature_unit != self.config.weather_temperature_unit {
            let mut presentation = self.config.clone();
            presentation.weather_temperature_unit = config.weather_temperature_unit;
            if presentation == config {
                // Repaint cached weather only. Keep requests, deadlines, open
                // selections, other popups and the companion untouched.
                self.config = config;
                self.sync_weather();
                return Ok(());
            }
        }
        // Slider input affects the Dock alone. Reconfiguring and redrawing the
        // menu bar costs tens of milliseconds and queues stale preview steps.
        if dock_geometry_only(&self.config, &config) {
            self.stop_mascot();
            self.config = config;
            return self.refresh_dock();
        }
        self.stop_mascot();
        if config.language != self.config.language {
            strings::set_language(config.language);
            // Labels are drawn text: redraw them in the new language.
            self.assets_for = None;
        }
        // The dock and the menu bar key their looks on it: `refresh` redraws both.
        crate::appearance::set(config.appearance);
        crate::appearance::set_menu_bar(config.menu_bar_appearance);
        crate::appearance::set_notification_center(config.notification_center_appearance);
        crate::appearance::set_start_menu(config.start_menu_appearance);
        crate::appearance::set_control_center(config.control_center_appearance);
        crate::appearance::set_alt_tab(config.alt_tab_appearance);
        crate::appearance::set_win_tab(config.win_tab_appearance);
        crate::appearance::set_accessories(config.accessory_widget_appearance);
        if !config.genie {
            self.restore_transitions();
            self.snapshots.clear();
        }
        let hiding_changed = config.auto_hide != self.config.auto_hide
            || config.smart_hide != self.config.smart_hide;
        let workspaces_changed = config.show_other_workspaces != self.config.show_other_workspaces;
        let hide_hosts_changed =
            config.dock_hide_system_hosts != self.config.dock_hide_system_hosts;
        let run_as_admin_changed = config.run_as_admin != self.config.run_as_admin;
        let want_run_as_admin = config.run_as_admin;
        if config.dock_hide_system_hosts {
            let ignored: Vec<String> = self
                .roster
                .recent()
                .iter()
                .filter(|id| tracker::is_dock_ignored_app(id))
                .cloned()
                .collect();
            for id in ignored {
                self.roster.forget_recent(&id);
            }
        }
        let moved = config.dock_position != self.config.dock_position
            || config.dock_monitor != self.config.dock_monitor;
        apply_explorer_pin(&mut self.roster, config.pin_explorer);
        self.slide.omega = config.dock_auto_hide_speed.omega();
        // Turned always visible (or the mascot turned on with it): hello.
        let greet = config.mascot
            && config.mascot_always_visible
            && !(self.config.mascot && self.config.mascot_always_visible);
        self.config = config;
        self.detailed.sync_from_config(&self.config);
        if greet {
            self.greet_companion();
        }
        if moved || hiding_changed {
            // A hidden dock comes out of its edge on the active display policy.
            self.apply_edge_settings();
        }
        // Updates may have been turned on or off, and the break reminder.
        self.schedule_update();
        self.sync_break_timer();
        self.sync_taskband();
        if workspaces_changed || hide_hosts_changed {
            self.sync()?;
        }
        self.sync_thumbnails();
        self.apply_menu_bar_setting();
        self.update_fullscreen()?;
        self.sync_notification_center()?;
        self.sync_toast_watcher();
        muelle_shell::winkey::set_enabled(self.config.start_menu_custom);
        muelle_shell::winkey::set_alt_tab_enabled(
            self.config.alt_tab_custom && self.detailed.alt_tab.custom_enabled,
        );
        muelle_shell::winkey::set_win_tab_enabled(self.win_tab_active());
        muelle_shell::winkey::set_shortcut_mask(self.win_shortcut_mask());
        self.sync_start_menu()?;
        self.sync_control_center()?;
        self.sync_accessory_widget()?;
        self.sync_ai_usage_popup()?;
        self.sync_alt_tab()?;
        self.sync_task_view()?;
        self.update_menu_bar_app()?;
        self.calm_windows();
        self.refresh()?;
        self.sync_preview()?;
        if hiding_changed {
            // refresh has recomputed overlap for the new policy and geometry.
            self.hide_if_unused()?;
        }
        if run_as_admin_changed {
            if let Ok(exe) = std::env::current_exe()
                && muelle_shell::autostart::is_enabled()
            {
                let exe_str = exe.to_string_lossy().into_owned();
                std::thread::Builder::new()
                    .name("muelle-autostart-elev".into())
                    .spawn(move || {
                        let _ = muelle_shell::autostart::set_with_elevation(
                            Some(&exe_str),
                            want_run_as_admin,
                        );
                    })
                    .ok();
            }
            if want_run_as_admin && !muelle_shell::elevation::is_current_process_elevated() {
                if muelle_shell::elevation::relaunch_elevated(&["--elevated-handoff"]).is_ok() {
                    super::lifecycle::request_quit();
                } else {
                    self.config.run_as_admin = false;
                    let _ = muelle_config::update_preferences(
                        &muelle_config::default_path(),
                        serde_json::Map::from_iter([(
                            "runAsAdmin".to_owned(),
                            serde_json::Value::Bool(false),
                        )]),
                    );
                }
            }
        }
        self.sync_badge_visuals()?;
        self.render()
    }

    /// Adds the apps pinned to the Windows taskbar that the dock does not
    /// have yet, in the taskbar's order, after the dock's own pins. Nothing is
    /// removed or reordered: the dock imports them by itself only the first
    /// time it runs, and pins the user removed since then stay removed until
    /// they ask for this.
    /// Brings pins and unpins made on the Windows taskbar to the dock, as if
    /// it were the taskbar: what was pinned there is pinned here, what was
    /// unpinned there is unpinned here. Apps pinned only in the dock stay.
    /// Windows offers no way to do the reverse (pin to the taskbar).
    pub(super) fn sync_taskbar_pins(&mut self) -> Result<()> {
        let pruned = self.prune_missing_apps();
        self.apply_taskbar_pins(pruned)
    }

    /// `sync_taskbar_pins` for a caller that has just run
    /// `prune_missing_apps` itself (startup), so each pinned app's existence
    /// is checked once. `pruned` says whether that prune changed anything
    /// still unsaved.
    pub(super) fn apply_taskbar_pins(&mut self, pruned: bool) -> Result<()> {
        let Some(current) = taskbar_pins_if_readable() else {
            if pruned {
                save_settings(&self.roster, &self.config);
                return self.refresh();
            }
            return Ok(());
        };
        if !self.config.dock_sync_taskbar_pins {
            // Track taskbar pins without mutating the user's Dock pins unless sync is enabled.
            if self.config.taskbar_pins.as_ref() != Some(&current) {
                self.config.taskbar_pins = Some(current);
                save_settings(&self.roster, &self.config);
                if pruned {
                    return self.refresh();
                }
                return Ok(());
            }
            if pruned {
                save_settings(&self.roster, &self.config);
                return self.refresh();
            }
            return Ok(());
        }
        let Some(previous) = self.config.taskbar_pins.replace(current.clone()) else {
            for id in current
                .iter()
                .filter(|id| id.starts_with("shell:AppsFolder\\"))
            {
                self.roster.pin(id);
            }
            save_settings(&self.roster, &self.config);
            return self.refresh();
        };
        if previous == current {
            if pruned {
                save_settings(&self.roster, &self.config);
                return self.refresh();
            }
            return Ok(());
        }
        for id in current.iter().filter(|id| !previous.contains(id)) {
            self.roster.pin(id);
        }
        for id in previous.iter().filter(|id| !current.contains(id)) {
            self.roster.unpin(id);
        }
        apply_explorer_pin(&mut self.roster, self.config.pin_explorer);
        save_settings(&self.roster, &self.config);
        self.refresh()
    }

    /// Removes apps that were uninstalled and auto-migrates versioned app
    /// upgrades (e.g. `CapCut\Apps\9.7.1\CapCut.exe` -> `9.8.0\CapCut.exe`,
    /// `Discord\app-1.0.x\Discord.exe`) across both Dock pins/recents and
    /// Start Menu pins. Returns whether anything changed.
    pub(super) fn prune_missing_apps(&mut self) -> bool {
        let catalog = self.start_apps.clone().unwrap_or_default();
        let mut changed = false;

        let pinned_snapshot = self.roster.pinned_apps();
        for id in pinned_snapshot {
            if app_exists(&id) {
                continue;
            }
            if let Some(upgraded) = find_upgraded_exe_in_catalog(&id, &catalog) {
                if self.roster.refine_pin(&id, &upgraded) {
                    self.icons.invalidate(&upgraded);
                    self.assets.remove(&id);
                    changed = true;
                } else {
                    self.roster.unpin(&id);
                    self.assets.remove(&id);
                    changed = true;
                }
            } else {
                self.roster.unpin(&id);
                self.assets.remove(&id);
                changed = true;
            }
        }

        let recent_snapshot = self.roster.recent().to_vec();
        for id in recent_snapshot {
            if !app_exists(&id) {
                self.roster.forget_recent(&id);
                self.assets.remove(&id);
                changed = true;
            }
        }

        // Also migrate or prune dead entries from Start Menu's explicit pin list.
        if let Some(start_pins) = self.config.start_menu_pinned.as_mut() {
            let mut updated = Vec::with_capacity(start_pins.len());
            let mut pins_changed = false;
            for id in start_pins.iter() {
                if app_exists(id) {
                    if !updated.iter().any(|x: &String| x.eq_ignore_ascii_case(id)) {
                        updated.push(id.clone());
                    }
                } else if let Some(upgraded) = find_upgraded_exe_in_catalog(id, &catalog) {
                    pins_changed = true;
                    if !updated
                        .iter()
                        .any(|x: &String| x.eq_ignore_ascii_case(&upgraded))
                    {
                        updated.push(upgraded);
                    }
                } else {
                    pins_changed = true;
                }
            }
            if pins_changed {
                *start_pins = updated.clone();
                self.detailed.start.pinned_apps = Some(updated);
                let _ = muelle_config::update_preferences(
                    &muelle_config::default_path(),
                    serde_json::Map::from_iter([(
                        "startMenuPinned".to_owned(),
                        serde_json::json!(self.config.start_menu_pinned),
                    )]),
                );
                changed = true;
            }
        }
        changed
    }

    pub(super) fn toggle_hiding(&mut self) -> Result<()> {
        let saved = save_dock_config(
            &muelle_config::default_path(),
            &self.roster,
            &self.config,
            true,
        )?;
        self.config.auto_hide = saved.auto_hide;
        self.config.smart_hide = saved.smart_hide;
        self.apply_edge_settings();
        self.refresh()?;
        self.hide_if_unused()?;
        self.update_fullscreen()
    }

    /// Hides the dock while the foreground window covers the entire screen and
    /// shows it again when it no longer does.
    pub(super) fn sync_media_watch(&mut self) {
        let needed =
            self.config.dock_media_controls || (self.config.menu_bar && self.config.menu_bar_music);
        if needed && self.media.is_none() {
            self.media = media::Watch::start(self.visual, super::DOCK_MEDIA_CHANGED).map(Arc::new);
        } else if !needed {
            self.media = None;
        }
    }

    /// Creates or removes the menu bar to match the settings.
    pub(super) fn apply_menu_bar_setting(&mut self) {
        self.sync_media_watch();
        let bar_hides = self.config.menu_bar_auto_hide || self.config.menu_bar_smart_hide;
        let mut right_items = self.detailed.menubar.right_items;
        let status_loc = self.config.dock_status_items;
        right_items.control_center &= status_loc.control_center.is_in_menu_bar();
        right_items.sound &= status_loc.sound.is_in_menu_bar();
        right_items.network &= status_loc.network.is_in_menu_bar();
        right_items.bluetooth &= status_loc.bluetooth.is_in_menu_bar();
        right_items.battery &= status_loc.battery.is_in_menu_bar();
        right_items.search &= status_loc.search.is_in_menu_bar();
        right_items.task_view &= status_loc.task_view.is_in_menu_bar();
        right_items.widgets &= status_loc.widgets.is_in_menu_bar();

        let widgets = MenuBarWidgets {
            island_style: self.config.menu_bar_island_style,
            island_hover_expand: self.config.menu_bar_island_hover_expand,
            notifications: self.config.menu_bar_notifications
                && status_loc.notifications.is_in_menu_bar(),
            system_monitor: self.config.menu_bar_system_monitor,
            height_px: self.detailed.menubar.height_px,
            font_size_px: self.detailed.menubar.font_size_px,
            item_gap_px: self.detailed.menubar.item_gap_px,
            volume_wheel_step_percent: self.detailed.menubar.volume_wheel_step_percent,
            clock_opens_notification_center: self.detailed.menubar.clock_opens_notification_center,
            hiding_bg: bar_hides
                .then(|| {
                    self.config
                        .menu_bar_hiding_background
                        .as_deref()
                        .and_then(muelle_config::Config::parse_hex_rgb)
                        .map(|(r, g, b)| [r, g, b])
                })
                .flatten(),
            hiding_opacity: bar_hides
                .then_some(self.config.menu_bar_hiding_opacity)
                .flatten(),
            right_items,
        };
        let show_ai_in_bar = self.config.ai_usage;
        if !self.config.menu_bar {
            self.menubar = None;
            if let Some(watch) = &self.media {
                watch.set_secondary(None);
            }
        } else if self.menubar.is_none() {
            self.menubar = MenuBar::create(
                &self.gfx,
                show_ai_in_bar,
                false,
                self.config.menu_bar_auto_hide,
                widgets,
            )
            .inspect_err(|error| eprintln!("muelle: barra superior: {error:#}"))
            .ok();
        }
        if let Some(bar) = &mut self.menubar {
            bar.set_clock_target(self.config.menu_bar_clock_target.as_deref());
            let applied = bar
                .set_auto_hide(self.config.menu_bar_auto_hide)
                .and_then(|()| bar.set_smart_hide(self.config.menu_bar_smart_hide))
                .and_then(|()| bar.set_keep_windows_below(self.config.menu_bar_keep_windows_below))
                .and_then(|()| bar.set_usage_enabled(&self.gfx, show_ai_in_bar))
                .and_then(|()| {
                    bar.attach_media_watch(
                        &self.gfx,
                        self.config.menu_bar_music,
                        self.media.clone(),
                    )
                })
                .and_then(|()| bar.set_widgets(&self.gfx, widgets))
                .and_then(|()| {
                    let covered = primary_monitor()
                        .is_some_and(|monitor| tracker::foreground_is_fullscreen(monitor.screen));
                    bar.set_visible(!covered)
                })
                .and_then(|()| {
                    bar.set_accessories_enabled(&self.gfx, self.config.accessory_battery)
                });
            if let Err(error) = applied {
                eprintln!("muelle: barra superior: {error:#}");
            }
        }
        self.sync_menu_bar_displays();
        self.apply_edge_settings();
        self.sync_fallback_status_watches();
        self.sync_dock_status();
    }

    /// Copies of the menu bar on the other displays, when chosen; run again
    /// when the displays change.
    pub(super) fn sync_menu_bar_displays(&mut self) {
        let Some(bar) = &mut self.menubar else {
            return;
        };
        let primary = primary_monitor().map(|monitor| monitor.screen);
        let displays: Vec<_> = if self.config.menu_bar_all_displays {
            monitor_rects()
                .into_iter()
                .filter(|screen| Some(*screen) != primary)
                .collect()
        } else {
            Vec::new()
        };
        if let Err(error) = bar.set_displays(&self.gfx, &displays) {
            muelle_shell::log::line(&format!("barra superior en otras pantallas: {error:#}"));
        }
    }

    /// Shows the name of the app in front, as the macOS menu bar does.
    pub(super) fn update_menu_bar_app(&mut self) -> Result<()> {
        if self.menubar.is_none() {
            return Ok(());
        }
        let front = tracker::foreground_window();
        let id = self
            .windows
            .iter()
            .find(|window| window.hwnd == front)
            .map_or_else(explorer_id, |window| window.app_id.clone());
        if !self.names.contains_key(&id) {
            let name = self
                .icons
                .get(&id, "")
                .map_or_else(|| fallback_name(&id), |visual| visual.name.clone());
            self.names.insert(id.clone(), name);
        }
        let name = self.names.get(&id).map_or("", String::as_str);
        // The display of the app in front: its name dims on the others.
        let display = self
            .windows
            .iter()
            .any(|window| window.hwnd == front)
            .then(|| tracker::visible_rect(front))
            .flatten()
            .and_then(|rect| {
                monitor_at(windows::Win32::Foundation::POINT {
                    x: rect.left + (rect.right - rect.left) / 2,
                    y: rect.top + (rect.bottom - rect.top) / 2,
                })
            })
            .map(|monitor| monitor.screen);
        match &mut self.menubar {
            Some(bar) => {
                bar.set_app_name(&self.gfx, name)?;
                bar.set_active_display(&self.gfx, display)
            }
            None => Ok(()),
        }
    }
}

fn find_upgraded_exe_in_catalog(
    old_id: &str,
    catalog: &[muelle_shell::apps::AppEntry],
) -> Option<String> {
    if old_id.starts_with("shell:") || old_id.contains("?profile=") {
        return None;
    }
    let old_path = Path::new(old_id);
    if !old_path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return None;
    }
    let file_name = old_path.file_name()?.to_str()?;
    let old_ancestors: Vec<String> = old_path
        .parent()
        .into_iter()
        .flat_map(Path::ancestors)
        .filter_map(|p| p.file_name().and_then(|s| s.to_str()))
        .map(str::to_ascii_lowercase)
        .collect();
    // Skip generic launchers that live in many unrelated apps.
    let lower_name = file_name.to_ascii_lowercase();
    if matches!(
        lower_name.as_str(),
        "update.exe" | "launcher.exe" | "setup.exe" | "uninstall.exe" | "unins000.exe"
    ) {
        return None;
    }

    let mut matches: Vec<&str> = catalog
        .iter()
        .filter_map(|entry| {
            let candidate = entry.id.as_str();
            if candidate.eq_ignore_ascii_case(old_id) || candidate.starts_with("shell:") {
                return None;
            }
            let cand_path = Path::new(candidate);
            let cand_name = cand_path.file_name()?.to_str()?;
            if !cand_name.eq_ignore_ascii_case(file_name) {
                return None;
            }
            // Require at least one non-generic parent directory in common
            // (e.g. "capcut", "discord", "obs-studio") so we never cross-migrate
            // two unrelated apps that share an exe name.
            let shared_root = cand_path
                .parent()
                .into_iter()
                .flat_map(Path::ancestors)
                .filter_map(|p| p.file_name().and_then(|s| s.to_str()))
                .map(str::to_ascii_lowercase)
                .any(|dir| {
                    !matches!(
                        dir.as_str(),
                        "program files"
                            | "program files (x86)"
                            | "users"
                            | "appdata"
                            | "local"
                            | "roaming"
                            | "programs"
                            | "apps"
                            | "bin"
                            | "64bit"
                            | "32bit"
                            | "x64"
                            | "x86"
                    ) && old_ancestors.contains(&dir)
                });
            shared_root.then_some(candidate)
        })
        .collect();
    matches.sort_unstable();
    matches.dedup();
    if matches.len() == 1 {
        Some(matches[0].to_owned())
    } else {
        None
    }
}

fn dock_geometry_only(previous: &Config, next: &Config) -> bool {
    *next
        == Config {
            icon_size: next.icon_size,
            magnified_size: next.magnified_size,
            magnification: next.magnification,
            dock_density: next.dock_density,
            dock_edge_gap: next.dock_edge_gap,
            ..previous.clone()
        }
}

#[cfg(test)]
mod dock_preferences_tests {
    use super::super::visibility::rects_overlap;
    use super::*;
    use muelle_config::DockDensity;
    use muelle_core::{
        layout::{ItemKind, Metrics, layout},
        spring::Spring,
    };
    use windows::Win32::Foundation::RECT;

    #[test]
    fn dock_slider_changes_skip_unrelated_menu_bar_work_but_combined_changes_do_not() {
        let previous = Config::default();
        let mut next = Config {
            icon_size: 64,
            magnified_size: 96,
            dock_edge_gap: 24,
            dock_density: DockDensity::Spacious,
            magnification: false,
            ..previous.clone()
        };
        assert!(dock_geometry_only(&previous, &next));
        next.weather = !previous.weather;
        assert!(!dock_geometry_only(&previous, &next));
        next.weather = previous.weather;
        next.menu_bar = !previous.menu_bar;
        assert!(!dock_geometry_only(&previous, &next));
        next.menu_bar = previous.menu_bar;
        next.appearance = muelle_config::Appearance::Dark;
        assert!(!dock_geometry_only(&previous, &next));
    }

    #[test]
    fn dock_menu_toggles_the_selected_mode_without_creating_combined_policies() -> Result<()> {
        for (auto_hide, smart_hide) in [(false, false), (true, false), (false, true), (true, true)]
        {
            let path = std::env::temp_dir().join(format!(
                "muelle-hide-menu-{}-{auto_hide}-{smart_hide}.json",
                std::process::id()
            ));
            let config = Config {
                auto_hide,
                smart_hide,
                icon_size: 64,
                ..Config::default()
            };
            muelle_config::save(&path, &config)?;
            let snapshot = Config::default(); // The latest saved choice wins over a stale view.
            let saved = save_dock_config(&path, &Roster::default(), &snapshot, true)?;
            assert_eq!(
                (saved.auto_hide, saved.smart_hide),
                (!(auto_hide || smart_hide), false)
            );
            assert_eq!(saved.icon_size, 64);
            let untouched = save_dock_config(&path, &Roster::default(), &snapshot, false)?;
            assert_eq!(
                (untouched.auto_hide, untouched.smart_hide),
                (saved.auto_hide, saved.smart_hide)
            );
            std::fs::remove_file(path)?;
        }
        Ok(())
    }

    #[test]
    fn intelligent_hiding_requires_real_overlap_on_every_dock_edge() {
        let screen = RECT {
            left: -1600,
            top: -200,
            right: 0,
            bottom: 800,
        };
        for dock in [
            RECT {
                left: -1200,
                top: 710,
                right: -400,
                bottom: 790,
            },
            RECT {
                left: -1590,
                top: 0,
                right: -1510,
                bottom: 600,
            },
            RECT {
                left: -90,
                top: 0,
                right: -10,
                bottom: 600,
            },
        ] {
            assert!(rects_overlap(dock, screen));
            assert!(!rects_overlap(
                dock,
                RECT {
                    left: 10,
                    top: 0,
                    right: 810,
                    bottom: 700
                }
            ));
            assert!(!rects_overlap(
                dock,
                RECT {
                    left: dock.right,
                    top: dock.top,
                    right: dock.right + 10,
                    bottom: dock.bottom
                }
            ));
            assert!(!rects_overlap(
                dock,
                RECT {
                    left: dock.left + 1,
                    right: dock.left + 1,
                    top: dock.top,
                    bottom: dock.bottom
                }
            ));
        }
    }

    #[test]
    fn removing_fixed_shortcuts_preserves_folders_pins_and_other_preferences() -> Result<()> {
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
                let _ = std::fs::remove_file(self.0.with_extension("json.lock"));
            }
        }
        let file = Fixture(env::temp_dir().join(format!(
            "muelle-fixed-shortcuts-{}.json",
            std::process::id()
        )));
        let initial = Config {
            pinned: vec!["editor".into()],
            shortcuts_folder: Some("C:\\Projects".into()),
            mascot: false,
            ..Config::default()
        };
        muelle_config::save(&file.0, &initial)?;
        let downloads = hide_fixed_item(&file.0, Role::Folder)?;
        assert!(!downloads.show_downloads);
        assert!(downloads.show_trash && downloads.show_start);
        hide_fixed_item(&file.0, Role::Trash)?;
        let saved = hide_fixed_item(&file.0, Role::Start)?;
        assert!(!saved.show_downloads && !saved.show_trash && !saved.show_start);
        assert_eq!(saved.pinned, initial.pinned);
        assert_eq!(saved.shortcuts_folder, initial.shortcuts_folder);
        assert!(!saved.mascot);
        let before = std::fs::read(&file.0)?;
        assert!(hide_fixed_item(&file.0, Role::App).is_err());
        assert_eq!(std::fs::read(&file.0)?, before);
        Ok(())
    }

    #[test]
    fn explorer_preference_preserves_other_pins_and_follows_open_windows() {
        let explorer = explorer_id();
        let config = Config {
            pinned: vec!["editor".into(), explorer.clone(), "browser".into()],
            pin_explorer: false,
            ..Config::default()
        };
        let mut roster = roster_from(&config);
        assert_eq!(roster.pinned(), ["editor", "browser"]);
        assert!(!roster.apps().iter().any(|app| app.id == explorer));
        roster.sync(["editor", explorer.as_str()]);
        assert!(roster.is_running(&explorer) && !roster.is_pinned(&explorer));
        apply_explorer_pin(&mut roster, true);
        assert_eq!(roster.pinned(), [explorer.as_str(), "editor", "browser"]);
        apply_explorer_pin(&mut roster, false);
        assert!(roster.is_running(&explorer) && !roster.is_pinned(&explorer));
        roster.sync(["editor"]);
        apply_explorer_pin(&mut roster, false);
        assert!(!roster.apps().iter().any(|app| app.id == explorer));
        assert!(!roster.recent().contains(&explorer));
    }

    #[test]
    fn density_changes_dimensions_without_changing_icon_size() {
        let mut widths = Vec::new();
        for density in [
            DockDensity::Compact,
            DockDensity::Normal,
            DockDensity::Spacious,
        ] {
            let (gap, padding) = density.spacing();
            let metrics = Metrics {
                icon: 64.0,
                gap,
                padding,
                ..Metrics::DEFAULT
            };
            let result = layout(&[ItemKind::Icon; 3], &metrics);
            assert!(result.slots.iter().all(|slot| slot.rect.width == 64.0));
            widths.push(result.width);
        }
        assert!(widths.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn auto_hide_presets_are_ordered_and_new_docks_start_fast() {
        use muelle_config::DockAutoHideSpeed;
        let progress = |speed: DockAutoHideSpeed| {
            let mut spring = Spring::at(1.0, speed.omega());
            spring.target = 0.0;
            for _ in 0..12 {
                spring.step(1.0 / 120.0);
            }
            spring.value
        };
        assert!(progress(DockAutoHideSpeed::Smooth) > progress(DockAutoHideSpeed::Normal));
        assert!(progress(DockAutoHideSpeed::Normal) > progress(DockAutoHideSpeed::Fast));
        // Normal keeps the original slide; new installs start with Fast.
        assert_eq!(DockAutoHideSpeed::Normal.omega(), 24.0);
        assert_eq!(DockAutoHideSpeed::default(), DockAutoHideSpeed::Fast);
    }

    #[test]
    fn finds_versioned_upgrade_with_shared_app_root_and_rejects_unrelated() {
        let catalog = vec![
            muelle_shell::apps::AppEntry {
                id: r"c:\users\alice\appdata\local\capcut\apps\9.8.0\capcut.exe".into(),
                name: "CapCut".into(),
                category: muelle_shell::apps::AppCategory::Creativity,
            },
            muelle_shell::apps::AppEntry {
                id: r"c:\program files\othervendor\foo\app.exe".into(),
                name: "Other App".into(),
                category: muelle_shell::apps::AppCategory::Utilities,
            },
        ];
        assert_eq!(
            find_upgraded_exe_in_catalog(
                r"c:\users\alice\appdata\local\capcut\apps\9.7.1\capcut.exe",
                &catalog
            ),
            Some(r"c:\users\alice\appdata\local\capcut\apps\9.8.0\capcut.exe".into())
        );
        // Unrelated vendor root with same generic filename must not migrate.
        assert_eq!(
            find_upgraded_exe_in_catalog(r"c:\program files\myvendor\bar\app.exe", &catalog),
            None
        );
    }
}
