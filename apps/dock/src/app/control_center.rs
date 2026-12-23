//! Dock integration for Muelle Control Center (Quick Settings) and Wireless Accessory Battery Widget.

use std::thread;

use anyhow::Result;
use muelle_shell::{
    accessories::Device as AccessoryDevice, audio_mixer, control_center as shell_cc,
    system::monitor_at,
};
use windows::Win32::Foundation::{HWND, POINT, RECT};

use crate::{
    accessory_widget::AccessoryWidget,
    control_center::{
        ControlAction, ControlCenter, ControlPage, DecodedControlEvent, SliderChange,
        decode_cc_event, media_control_for, take_snapshot,
    },
    popup_anchor::PopupAnchor,
    start_menu::DecodedEvent,
};

use super::{App, Outside};

impl App {
    pub(super) fn toggle_control_center(&mut self, screen: RECT, bar_bounds: RECT) -> Result<()> {
        let scale = monitor_at(POINT {
            x: bar_bounds.left + 8,
            y: bar_bounds.top + 8,
        })
        .map_or(1.0, |m| m.scale);
        let anchor = PopupAnchor::from_menu_bar(screen, bar_bounds, true);
        self.toggle_control_center_anchored(ControlPage::Main, anchor, scale)
    }

    pub(super) fn toggle_control_center_anchored(
        &mut self,
        page: ControlPage,
        anchor: PopupAnchor,
        scale: f32,
    ) -> Result<()> {
        if let Some(cc) = &mut self.control_center {
            if cc.page() == page {
                self.control_center = None;
                return Ok(());
            }
            return cc.set_page(&self.gfx, page);
        }
        if !self.config.menu_bar_control_center
            || !self.detailed.control_center.enabled
            || !self.detailed.menubar.replace_quick_settings
        {
            return Ok(());
        }
        self.dismiss_floating_panels(false);
        let (wifi_on, bluetooth_on, vol_pct, vol_muted, battery_text, media) =
            if let Some(bar) = &self.menubar {
                bar.control_center_state()
            } else {
                self.control_center_fallback_state()
            };
        let cc = ControlCenter::open_on_page(
            &self.gfx,
            anchor,
            scale,
            crate::appearance::control_center(),
            self.detailed.control_center.clone(),
            page,
            media,
            wifi_on,
            bluetooth_on,
            vol_pct,
            vol_muted,
            battery_text,
        )?;
        self.control_center = Some(cc);
        Ok(())
    }

    pub(super) fn toggle_control_center_on_page(&mut self, page: ControlPage) -> Result<()> {
        if let Some(cc) = &mut self.control_center {
            if cc.page() == page {
                self.control_center = None;
                return Ok(());
            }
            return cc.set_page(&self.gfx, page);
        }
        let kind = match page {
            ControlPage::SoundOutput => crate::dock_status::StatusItemKind::Sound,
            ControlPage::Main | ControlPage::Project | ControlPage::Accessibility => {
                crate::dock_status::StatusItemKind::ControlCenter
            }
        };
        if self.dock_is_shown()
            && let Some(rect) = self.dock_status_screen_rect(kind)
            && let Some(mon) = monitor_at(POINT {
                x: (rect.left + rect.right) / 2,
                y: (rect.top + rect.bottom) / 2,
            })
        {
            let edge = self.stage.as_ref().map_or_else(
                || match self.config.dock_position {
                    muelle_config::DockPosition::Left => muelle_core::frame::DockEdge::Left,
                    muelle_config::DockPosition::Right => muelle_core::frame::DockEdge::Right,
                    muelle_config::DockPosition::Bottom => muelle_core::frame::DockEdge::Bottom,
                },
                |stage| stage.frame.edge,
            );
            let anchor = PopupAnchor::from_dock_rect(mon.screen, rect, edge);
            return self.toggle_control_center_anchored(page, anchor, mon.scale);
        }
        let Some(mon) = muelle_shell::system::primary_monitor() else {
            return Ok(());
        };
        let anchor = if let Some(bar_bounds) = self.menu_bar_shown_bounds(mon.screen) {
            PopupAnchor::from_menu_bar(mon.screen, bar_bounds, true)
        } else {
            let placement = match kind {
                crate::dock_status::StatusItemKind::Sound => self.config.dock_status_items.sound,
                _ => self.config.dock_status_items.control_center,
            };
            self.screen_edge_popup_anchor(mon.screen, placement.dock_position().is_some(), true)
        };
        self.toggle_control_center_anchored(page, anchor, mon.scale)
    }

    pub(super) fn sync_control_center(&mut self) -> Result<()> {
        if !self.config.menu_bar_control_center
            || !self.detailed.control_center.enabled
            || !self.detailed.menubar.replace_quick_settings
        {
            self.control_center = None;
            return Ok(());
        }
        let state = if let Some(bar) = &self.menubar {
            Some(bar.control_center_state())
        } else {
            Some(self.control_center_fallback_state())
        };
        let look = crate::appearance::control_center();
        let cfg = self.detailed.control_center.clone();
        if let Some(cc) = &mut self.control_center {
            cc.look = look;
            cc.cfg = cfg;
            if let Some((wifi_on, bluetooth_on, vol_pct, vol_muted, battery_text, media)) = state {
                cc.wifi_on = wifi_on;
                cc.bluetooth_on = bluetooth_on;
                cc.volume_percent = vol_pct;
                cc.volume_muted = vol_muted;
                cc.battery_text = battery_text;
                cc.media = media;
            }
            cc.rebuild(&self.gfx)?;
        }
        Ok(())
    }

    pub(super) fn control_center_wheel(&mut self, hwnd: HWND, delta: i16) -> Result<()> {
        if let Some(cc) = &mut self.control_center
            && cc.hwnd() == hwnd
        {
            cc.scroll_sound_output(delta)?;
        }
        Ok(())
    }

    fn apply_slider_change(&mut self, change: SliderChange) -> Result<()> {
        match change {
            SliderChange::Master(pct) => {
                let _ = self.dock_status_set_volume(pct);
                if let Some(cc) = &mut self.control_center {
                    cc.set_volume_state(&self.gfx, pct, false)?;
                }
            }
            SliderChange::App(session_id, pct) => {
                if let Some(cc) = &mut self.control_center {
                    cc.set_app_volume_state(&self.gfx, &session_id, pct)?;
                }
                thread::Builder::new()
                    .name("muelle-app-vol".into())
                    .spawn(move || {
                        let _ = audio_mixer::set_audio_session_volume(&session_id, pct);
                    })
                    .ok();
            }
        }
        Ok(())
    }

    pub(super) fn control_center_snapshot_ready(&mut self, hwnd: HWND, ptr: isize) -> Result<()> {
        let Some(payload) = take_snapshot(ptr) else {
            return Ok(());
        };
        if let Some(cc) = &mut self.control_center
            && cc.hwnd() == hwnd
        {
            cc.set_snapshot(&self.gfx, payload)?;
        }
        Ok(())
    }

    pub(super) fn control_center_event(
        &mut self,
        hwnd: HWND,
        raw: isize,
    ) -> Result<Option<Outside>> {
        if !self
            .control_center
            .as_ref()
            .is_some_and(|cc| cc.hwnd() == hwnd)
        {
            return Ok(None);
        }
        let Some(decoded) = decode_cc_event(raw) else {
            return Ok(None);
        };
        match decoded {
            DecodedControlEvent::Move(point) => {
                if let Some(change) = self
                    .control_center
                    .as_ref()
                    .and_then(|cc| cc.handle_move(point))
                {
                    self.apply_slider_change(change)?;
                }
            }
            DecodedControlEvent::Base(DecodedEvent::Close | DecodedEvent::CloseAll) => {
                self.control_center = None;
            }
            DecodedControlEvent::Base(DecodedEvent::Press(point)) => {
                if let Some(change) = self
                    .control_center
                    .as_mut()
                    .and_then(|cc| cc.handle_press(point))
                {
                    self.apply_slider_change(change)?;
                }
            }
            DecodedControlEvent::Base(DecodedEvent::Release(point)) => {
                let action = self
                    .control_center
                    .as_mut()
                    .and_then(|cc| cc.handle_release(point));
                let Some(action) = action else {
                    return Ok(None);
                };
                if let Some(mc) = media_control_for(&action) {
                    if let Some(bar) = &self.menubar {
                        bar.send_control_center_media(mc);
                    }
                    return Ok(None);
                }
                match action {
                    ControlAction::ToggleMute => {
                        self.dock_status_toggle_mute()?;
                        self.sync_control_center()?;
                    }
                    ControlAction::SetVolume(pct) => {
                        let _ = self.dock_status_set_volume(pct);
                        if let Some(cc) = &mut self.control_center {
                            cc.set_volume_state(&self.gfx, pct, false)?;
                        }
                    }
                    ControlAction::BackToMain => {
                        if let Some(cc) = &mut self.control_center {
                            cc.set_page(&self.gfx, ControlPage::Main)?;
                        }
                    }
                    ControlAction::OpenSoundOutputPage => {
                        if let Some(cc) = &mut self.control_center {
                            cc.set_page(&self.gfx, ControlPage::SoundOutput)?;
                        }
                    }
                    ControlAction::OpenProjectPage => {
                        if let Some(cc) = &mut self.control_center {
                            cc.set_page(&self.gfx, ControlPage::Project)?;
                        }
                    }
                    ControlAction::OpenAccessibilityPage => {
                        if let Some(cc) = &mut self.control_center {
                            cc.set_page(&self.gfx, ControlPage::Accessibility)?;
                        }
                    }
                    ControlAction::SelectAudioOutput(id) => {
                        let target_hwnd = hwnd.0 as isize;
                        thread::Builder::new()
                            .name("muelle-audio-out".into())
                            .spawn(move || {
                                let _ = shell_cc::set_default_audio_output(&id);
                                crate::control_center::spawn_snapshot_read(HWND(
                                    target_hwnd as *mut _,
                                ));
                            })
                            .ok();
                    }
                    ControlAction::SetAppVolume(id, pct) => {
                        self.apply_slider_change(SliderChange::App(id, pct))?;
                    }
                    ControlAction::ToggleAppMute(id) => {
                        if let Some(cc) = &mut self.control_center
                            && let Some(next_muted) = cc.toggle_app_mute_state(&self.gfx, &id)?
                        {
                            thread::Builder::new()
                                .name("muelle-app-mute".into())
                                .spawn(move || {
                                    let _ = audio_mixer::set_audio_session_mute(&id, next_muted);
                                })
                                .ok();
                        }
                    }
                    ControlAction::SelectProjectMode(mode) => {
                        if let Some(cc) = &mut self.control_center {
                            cc.project_mode = Some(mode);
                            cc.rebuild(&self.gfx)?;
                        }
                        thread::Builder::new()
                            .name("muelle-project".into())
                            .spawn(move || shell_cc::set_project_mode(mode))
                            .ok();
                    }
                    ControlAction::OpenWirelessDisplay => {
                        self.control_center = None;
                        thread::Builder::new()
                            .name("muelle-wireless-disp".into())
                            .spawn(shell_cc::open_wireless_display)
                            .ok();
                    }
                    ControlAction::ToggleWifi => {
                        self.control_center = None;
                        thread::Builder::new()
                            .name("muelle-wifi".into())
                            .spawn(shell_cc::toggle_wifi)
                            .ok();
                    }
                    ControlAction::ToggleBluetooth => {
                        self.control_center = None;
                        thread::Builder::new()
                            .name("muelle-bt".into())
                            .spawn(shell_cc::toggle_bluetooth)
                            .ok();
                    }
                    ControlAction::ToggleNightLight => {
                        self.control_center = None;
                        thread::Builder::new()
                            .name("muelle-night".into())
                            .spawn(shell_cc::toggle_night_light)
                            .ok();
                    }
                    ControlAction::ToggleEnergySaver => {
                        self.control_center = None;
                        thread::Builder::new()
                            .name("muelle-saver".into())
                            .spawn(shell_cc::open_energy_saver)
                            .ok();
                    }
                    ControlAction::ToggleNearbySharing => {
                        self.control_center = None;
                        thread::Builder::new()
                            .name("muelle-nearby".into())
                            .spawn(shell_cc::open_nearby_sharing)
                            .ok();
                    }
                    ControlAction::ToggleLiveCaptions => {
                        let target = hwnd.0 as isize;
                        thread::Builder::new()
                            .name("muelle-captions".into())
                            .spawn(move || {
                                shell_cc::toggle_live_captions();
                                crate::control_center::spawn_snapshot_read(HWND(target as *mut _));
                            })
                            .ok();
                    }
                    ControlAction::ToggleMagnifier => {
                        let target = hwnd.0 as isize;
                        thread::Builder::new()
                            .name("muelle-magnifier".into())
                            .spawn(move || {
                                shell_cc::toggle_magnifier();
                                crate::control_center::spawn_snapshot_read(HWND(target as *mut _));
                            })
                            .ok();
                    }
                    ControlAction::ToggleNarrator => {
                        let target = hwnd.0 as isize;
                        thread::Builder::new()
                            .name("muelle-narrator".into())
                            .spawn(move || {
                                shell_cc::toggle_narrator();
                                crate::control_center::spawn_snapshot_read(HWND(target as *mut _));
                            })
                            .ok();
                    }
                    ControlAction::ToggleColorFilters => {
                        shell_cc::toggle_color_filters();
                        if let Some(cc) = &self.control_center {
                            cc.refresh_async();
                        }
                    }
                    ControlAction::ToggleMonoAudio => {
                        shell_cc::toggle_mono_audio();
                        if let Some(cc) = &self.control_center {
                            cc.refresh_async();
                        }
                    }
                    ControlAction::OpenHighContrast => {
                        self.control_center = None;
                        thread::Builder::new()
                            .name("muelle-hc".into())
                            .spawn(shell_cc::open_high_contrast_settings)
                            .ok();
                    }
                    ControlAction::OpenMoreAccessibility => {
                        self.control_center = None;
                        thread::Builder::new()
                            .name("muelle-acc".into())
                            .spawn(shell_cc::open_accessibility_settings)
                            .ok();
                    }
                    ControlAction::OpenSettings => {
                        self.control_center = None;
                        return Ok(Some(Outside::OpenSettings));
                    }
                    ControlAction::MediaPrev
                    | ControlAction::MediaPlayPause
                    | ControlAction::MediaNext => {}
                }
            }
            _ => {}
        }
        Ok(None)
    }

    pub(super) fn toggle_accessory_widget(
        &mut self,
        screen: RECT,
        anchor_x: i32,
        bar_bottom: i32,
        devices: Vec<AccessoryDevice>,
    ) -> Result<()> {
        if self.accessory_widget.take().is_some() {
            return Ok(());
        }
        if !self.config.menu_bar
            || !self.config.accessory_battery
            || !self.config.accessory_widget_on_click
            || !self.detailed.accessories.open_widget_on_click
        {
            return Ok(());
        }
        self.dismiss_floating_panels(false);
        let scale = monitor_at(POINT {
            x: anchor_x,
            y: bar_bottom.saturating_sub(4),
        })
        .map_or(1.0, |m| m.scale);
        let eff_bottom = if self.menu_bar_shown_bounds(screen).is_some() {
            bar_bottom
        } else {
            screen.top
        };
        let widget = AccessoryWidget::open(
            &self.gfx,
            PopupAnchor::from_menu_bar_point(screen, anchor_x, eff_bottom),
            scale,
            crate::appearance::accessories(),
            self.detailed.accessories.clone(),
            devices,
        )?;
        self.accessory_widget = Some(widget);
        Ok(())
    }

    pub(super) fn sync_accessory_widget(&mut self) -> Result<()> {
        if !self.config.menu_bar
            || !self.config.accessory_battery
            || !self.config.accessory_widget_on_click
            || !self.detailed.accessories.open_widget_on_click
        {
            self.accessory_widget = None;
            return Ok(());
        }
        let devices = self
            .menubar
            .as_ref()
            .map_or_else(Vec::new, |bar| bar.all_accessory_devices());
        let look = crate::appearance::accessories();
        let cfg = self.detailed.accessories.clone();
        if let Some(widget) = &mut self.accessory_widget {
            widget.look = look;
            widget.cfg = cfg;
            widget.devices = devices;
            widget.rebuild(&self.gfx)?;
        }
        Ok(())
    }

    pub(super) fn accessory_widget_event(&mut self, hwnd: HWND, raw: isize) -> Result<()> {
        if !self
            .accessory_widget
            .as_ref()
            .is_some_and(|w| w.hwnd() == hwnd)
        {
            return Ok(());
        }
        if let DecodedEvent::Close | DecodedEvent::CloseAll = crate::start_menu::decode_event(raw) {
            self.accessory_widget = None;
        }
        Ok(())
    }

    pub(super) fn toggle_hidden_icons(
        &mut self,
        screen: RECT,
        anchor_x: i32,
        bar_bottom: i32,
        system_anchor: (i32, i32),
        promoted: crate::tray::Snapshot,
    ) -> Result<()> {
        if self.hidden_icons.take().is_some() {
            return Ok(());
        }
        if !self.config.menu_bar {
            return Ok(());
        }
        self.dismiss_floating_panels(false);
        let scale = monitor_at(POINT {
            x: anchor_x,
            y: bar_bottom.saturating_sub(4),
        })
        .map_or(1.0, |m| m.scale);
        let icons = crate::tray::hidden_icons_snapshot(&promoted);
        let eff_bottom = if self.menu_bar_shown_bounds(screen).is_some() {
            bar_bottom
        } else {
            screen.top
        };
        let widget = crate::hidden_icons::HiddenIconsWidget::open(
            &self.gfx,
            PopupAnchor::from_menu_bar_point(screen, anchor_x, eff_bottom),
            system_anchor,
            scale,
            crate::appearance::menu_bar(),
            icons,
        )?;
        self.hidden_icons = Some(widget);
        Ok(())
    }

    pub(super) fn hidden_icons_event(&mut self, hwnd: HWND, raw: isize) -> Result<Option<Outside>> {
        if !self.hidden_icons.as_ref().is_some_and(|w| w.hwnd() == hwnd) {
            return Ok(None);
        }
        match crate::hidden_icons::decode(raw) {
            DecodedEvent::Close | DecodedEvent::CloseAll => {
                self.hidden_icons = None;
            }
            DecodedEvent::Press(point) => {
                if let Some(widget) = &mut self.hidden_icons {
                    widget.handle_press(point);
                }
            }
            DecodedEvent::RightClick(point) => {
                let target = self.hidden_icons.as_ref().and_then(|w| {
                    let idx = w.icon_index_at(point)?;
                    let icon = w.icons.get(idx)?.clone();
                    let screen_pt = w.client_to_screen(point);
                    Some((icon, w.system_anchor, screen_pt))
                });
                if let Some((icon, sys_anchor, screen_pt)) = target {
                    self.hidden_icons = None;
                    let t = crate::strings::text();
                    let mut items = vec![
                        crate::menu::MenuItem::action(1, format!("{} {}", t.open, icon.name)),
                        crate::menu::MenuItem::action(2, t.hidden_icons_native.to_owned()),
                    ];
                    if icon.executable.is_some() {
                        items.push(crate::menu::MenuItem::action(
                            3,
                            t.show_in_explorer.to_owned(),
                        ));
                    }
                    if !icon.hwnds.is_empty() {
                        items.push(crate::menu::MenuItem::Separator);
                        items.push(crate::menu::MenuItem::action(4, t.quit_app.to_owned()));
                    }
                    let chosen = crate::menu::show_below(
                        &self.gfx,
                        self.input,
                        &items,
                        screen_pt,
                        crate::appearance::menu_bar(),
                    );
                    match chosen {
                        Some(1) => {
                            if let Some(hwnds) = self.visible_hidden_icon_windows(&icon) {
                                return Ok(Some(Outside::Activate(hwnds)));
                            }
                            if let Some(exe) = icon.executable {
                                return Ok(Some(Outside::Open(exe)));
                            }
                            muelle_shell::launcher::toggle_hidden_icons(sys_anchor);
                        }
                        Some(2) => {
                            muelle_shell::launcher::toggle_hidden_icons(sys_anchor);
                        }
                        Some(3) => {
                            if let Some(exe) = icon.executable {
                                let _ = muelle_shell::launcher::reveal(&exe);
                            }
                        }
                        Some(4) => {
                            for &raw in &icon.hwnds {
                                muelle_shell::tracker::request_close_window(raw);
                            }
                        }
                        _ => {}
                    }
                }
            }
            DecodedEvent::Release(point) => {
                let action = self
                    .hidden_icons
                    .as_mut()
                    .and_then(|w| w.handle_release(point));
                match action {
                    Some(crate::hidden_icons::HiddenIconAction::ActivateIcon(index)) => {
                        let icon = self
                            .hidden_icons
                            .as_ref()
                            .and_then(|w| w.icons.get(index).cloned());
                        let sys_anchor = self
                            .hidden_icons
                            .as_ref()
                            .map_or((0, 0), |w| w.system_anchor);
                        self.hidden_icons = None;
                        if let Some(icon) = icon {
                            if let Some(hwnds) = self.visible_hidden_icon_windows(&icon) {
                                return Ok(Some(Outside::Activate(hwnds)));
                            }
                            if let Some(exe) = icon.executable {
                                return Ok(Some(Outside::Open(exe)));
                            }
                        }
                        muelle_shell::launcher::toggle_hidden_icons(sys_anchor);
                    }
                    Some(crate::hidden_icons::HiddenIconAction::OpenSystemOverflow) => {
                        let sys_anchor = self
                            .hidden_icons
                            .as_ref()
                            .map_or((0, 0), |w| w.system_anchor);
                        self.hidden_icons = None;
                        muelle_shell::launcher::toggle_hidden_icons(sys_anchor);
                    }
                    Some(crate::hidden_icons::HiddenIconAction::OpenSettings) => {
                        self.hidden_icons = None;
                        return Ok(Some(Outside::Open("ms-settings:taskbar".into())));
                    }
                    Some(crate::hidden_icons::HiddenIconAction::DismissEmpty) => {
                        self.hidden_icons = None;
                    }
                    None => {}
                }
            }
            _ => {}
        }
        Ok(None)
    }

    fn visible_hidden_icon_windows(&self, icon: &crate::tray::HiddenIcon) -> Option<Vec<isize>> {
        use windows::Win32::UI::WindowsAndMessaging::{IsWindow, IsWindowVisible};
        let mut live: Vec<isize> = icon
            .hwnds
            .iter()
            .copied()
            .filter(|&raw| {
                let hwnd = HWND(raw as *mut _);
                // SAFETY: Read-only window validity/visibility queries.
                unsafe { IsWindow(Some(hwnd)).as_bool() && IsWindowVisible(hwnd).as_bool() }
            })
            .collect();
        if live.is_empty()
            && let Some(exe) = icon.executable.as_deref()
        {
            for w in &self.windows {
                if w.app_id.eq_ignore_ascii_case(exe) {
                    live.push(w.hwnd);
                }
            }
        }
        if live.is_empty() {
            None
        } else {
            live.dedup();
            Some(live)
        }
    }
}
