//! Lifecycle, fallback telemetry watches, click/wheel/menu handling, and anchoring
//! for Dock-resident status capsules (`MuelleDockStatus`).

use anyhow::Result;
use chrono::{Datelike, Local, Timelike, Utc};
use muelle_config::{DockStatusItemsConfig, DockWidgetPosition, StatusItemPlacement};
use muelle_shell::{
    launcher,
    status::{self, AudioWatch, Network, NetworkWatch},
    system,
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
    Graphics::Gdi::ScreenToClient,
    UI::WindowsAndMessaging::{KillTimer, PostMessageW, SetTimer, WM_APP},
};

use super::{
    App, HIDE_DELAY_MS, HIDE_TIMER, MAIN_WINDOW, MenuItem, MenuRequest, MenuTarget, Outside,
};
use crate::{
    ai_usage_popup::{AiUsagePopup, UsagePopupAction},
    control_center::{ControlPage, MediaCardInfo},
    dock_status::{
        EVENT_ENTER, EVENT_LEFT_CLICK, EVENT_RIGHT_CLICK, EVENT_WHEEL, Key, StatusCapsule,
        StatusItemKind, StatusSnapshot, items_for_slot, unpack_signal,
    },
    dock_widgets,
    menu::Placement,
    menubar::PopupTriggerKind,
    popup_anchor::PopupAnchor,
    usage::{ActiveProviders, Monitor as UsageMonitor, Provider, Snapshot as UsageSnapshot},
};

pub(super) const EVENT: u32 = WM_APP + 151;
pub(super) const STATUS_CHANGED: u32 = WM_APP + 152;
pub(super) const AI_USAGE_CHANGED: u32 = WM_APP + 153;

const CMD_STATUS_MENU_BAR: u32 = 105;
const CMD_STATUS_HIDE: u32 = 106;
const CMD_STATUS_SETTINGS: u32 = 107;

#[derive(Default)]
pub(super) struct State {
    pub(super) cards: [Option<StatusCapsule>; 4],
    pub(super) hovering: [bool; 4],
    locked: bool,
    sleeping: bool,
    revision: u64,
    fallback_audio: Option<AudioWatch>,
    fallback_network: Option<NetworkWatch>,
    fallback_bluetooth: Option<crate::bluetooth::Monitor>,
    fallback_usage: Option<UsageMonitor>,
    pub(super) last_snap: StatusSnapshot,
}

pub(crate) fn signal(source: HWND, event: usize) {
    // SAFETY: Posts signal onto the main Dock thread without re-entering handlers.
    unsafe {
        let _ = PostMessageW(
            Some(HWND(
                MAIN_WINDOW.load(std::sync::atomic::Ordering::Relaxed) as *mut _
            )),
            EVENT,
            WPARAM(event),
            LPARAM(source.0 as isize),
        );
    }
}

fn persist_dock_status_items(items: DockStatusItemsConfig) -> Result<()> {
    let val = serde_json::to_value(items)?;
    muelle_config::update_preferences(
        &muelle_config::default_path(),
        serde_json::Map::from_iter([("dockStatusItems".to_owned(), val)]),
    )?;
    Ok(())
}

impl App {
    pub(super) fn dock_status_holds_open(&self) -> bool {
        self.dock_status.hovering.iter().any(|&h| h)
    }

    pub(super) fn dock_status_locked(&mut self, locked: bool) {
        self.dock_status.locked = locked;
        self.sync_dock_status();
    }

    pub(super) fn dock_status_suspended(&mut self, sleeping: bool) {
        self.dock_status.sleeping = sleeping;
        if sleeping {
            self.suspend_dock_status_views();
        } else {
            self.dock_status.revision = self.dock_status.revision.wrapping_add(1);
            self.sync_dock_status();
        }
    }

    pub(super) fn dock_status_resumed(&mut self) -> Result<()> {
        self.dock_status.revision = self.dock_status.revision.wrapping_add(1);
        self.sync_dock_status();
        Ok(())
    }

    pub(super) fn suspend_dock_status_views(&mut self) {
        self.dock_status.hovering = [false; 4];
        self.dock_status.cards = [None, None, None, None];
    }

    /// Returns the effective Dock status items config where AI Usage placement is
    /// independently controlled by `ai_usage_dock` + `ai_usage_dock_position`.
    pub(super) fn effective_dock_status_items(&self) -> DockStatusItemsConfig {
        let mut items = self.config.dock_status_items;
        items.ai_usage = if self.config.ai_usage_dock {
            StatusItemPlacement::from_dock_position(self.config.ai_usage_dock_position)
        } else {
            StatusItemPlacement::Hidden
        };
        items
    }

    fn dock_status_needs_telemetry(&self) -> bool {
        let cfg = self.effective_dock_status_items();
        let has_any_dock = StatusItemKind::ALL
            .into_iter()
            .any(|kind| kind.placement(cfg).dock_position().is_some());
        has_any_dock
            || (self.config.menu_bar_control_center
                && self.detailed.control_center.enabled
                && self.detailed.menubar.replace_quick_settings)
    }

    pub(super) fn sync_fallback_status_watches(&mut self) {
        let hwnd = self.input.0 as isize;
        let need_fallback_ai =
            self.config.ai_usage_dock && (self.menubar.is_none() || !self.config.ai_usage);
        if need_fallback_ai {
            if self.dock_status.fallback_usage.is_none() {
                let mut monitor = UsageMonitor::new(hwnd, AI_USAGE_CHANGED);
                monitor.refresh(false);
                self.dock_status.fallback_usage = Some(monitor);
            }
        } else {
            self.dock_status.fallback_usage = None;
        }

        if self.menubar.is_some() || !self.dock_status_needs_telemetry() {
            self.dock_status.fallback_audio = None;
            self.dock_status.fallback_network = None;
            self.dock_status.fallback_bluetooth = None;
            return;
        }
        if self.dock_status.fallback_audio.is_none() {
            self.dock_status.fallback_audio = AudioWatch::new(hwnd, STATUS_CHANGED);
        }
        if self.dock_status.fallback_network.is_none() {
            self.dock_status.fallback_network = NetworkWatch::new(hwnd, STATUS_CHANGED);
        }
        if self.dock_status.fallback_bluetooth.is_none() {
            self.dock_status.fallback_bluetooth =
                crate::bluetooth::Monitor::new(hwnd, STATUS_CHANGED).ok();
        }
    }

    pub(super) fn current_ai_usage(&mut self) -> (UsageSnapshot, ActiveProviders, bool) {
        if let Some(bar) = &self.menubar
            && let Some(state) = bar.ai_usage_state()
        {
            return state;
        }
        self.sync_fallback_status_watches();
        if let Some(monitor) = &mut self.dock_status.fallback_usage {
            let active = monitor.active_providers();
            if active.any() {
                monitor.refresh(false);
            }
            (monitor.snapshot(), active, monitor.is_refreshing())
        } else {
            (UsageSnapshot::default(), ActiveProviders::default(), false)
        }
    }

    fn record_ai_usage_history(&mut self, snap: &UsageSnapshot) {
        let now_utc = Utc::now();
        let now_local = Local::now();
        let hour = now_local.hour() as u8;
        let weekday = now_local.weekday().num_days_from_monday() as u8;
        let mut changed = false;
        for provider in Provider::ALL {
            if let Some(main) = snap.get(provider).main_window() {
                changed |= self.ai_usage_history.record_reading(
                    provider.id(),
                    main.used_percent,
                    main.minutes,
                    main.resets_at.map(|r| r.timestamp()),
                    now_utc.timestamp(),
                    hour,
                    weekday,
                );
            }
        }
        if changed {
            let _ = self
                .ai_usage_history
                .save(&muelle_config::default_ai_usage_history_path());
        }
    }

    pub(super) fn dock_status_snapshot(&mut self) -> StatusSnapshot {
        self.sync_fallback_status_watches();
        let (ai_snap, ai_active, _) = self.current_ai_usage();
        let visible_ai = ai_snap.visible_providers(ai_active);
        let top_ai = Provider::ALL
            .into_iter()
            .filter(|&p| visible_ai.has(p))
            .filter_map(|p| {
                ai_snap
                    .get(p)
                    .main_window()
                    .map(|w| (w.used_percent, p.accent_rgb()))
            })
            .max_by_key(|&(pct, _)| pct);

        if let Some(bar) = &self.menubar {
            let mut snap = bar.status_snapshot();
            snap.ai_usage_enabled = self.config.ai_usage_dock;
            snap.ai_usage_percent = top_ai.map(|(pct, _)| pct);
            snap.ai_usage_accent = top_ai.map(|(_, rgb)| rgb);
            self.dock_status.last_snap = snap;
            return snap;
        }
        let volume = self
            .dock_status
            .fallback_audio
            .as_mut()
            .and_then(AudioWatch::volume);
        let network = status::network();
        let bluetooth_on = self
            .dock_status
            .fallback_bluetooth
            .as_ref()
            .is_some_and(crate::bluetooth::Monitor::is_on);
        let battery = system::battery();
        let snap = StatusSnapshot {
            network,
            volume,
            bluetooth_on,
            battery,
            ai_usage_enabled: self.config.ai_usage_dock,
            ai_usage_percent: top_ai.map(|(pct, _)| pct),
            ai_usage_accent: top_ai.map(|(_, rgb)| rgb),
        };
        self.dock_status.last_snap = snap;
        snap
    }

    pub(super) fn ai_usage_changed(&mut self) -> Result<()> {
        let (snap, active, refreshing) = self.current_ai_usage();
        self.record_ai_usage_history(&snap);
        self.dock_status.revision = self.dock_status.revision.wrapping_add(1);
        self.sync_dock_status();
        if let Some(popup) = &mut self.ai_usage_popup {
            popup.update_data(
                &self.gfx,
                snap,
                active,
                refreshing,
                self.ai_usage_history.clone(),
            )?;
        }
        Ok(())
    }

    pub(super) fn sync_ai_usage_from_menu_bar(&mut self) -> Result<()> {
        if let Some(bar) = &self.menubar
            && let Some((snap, active, refreshing)) = bar.ai_usage_state()
        {
            self.record_ai_usage_history(&snap);
            if let Some(popup) = &mut self.ai_usage_popup {
                popup.update_data(
                    &self.gfx,
                    snap,
                    active,
                    refreshing,
                    self.ai_usage_history.clone(),
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn sync_ai_usage_popup(&mut self) -> Result<()> {
        if !self.config.ai_usage && !self.config.ai_usage_dock {
            self.ai_usage_popup = None;
            return Ok(());
        }
        if let Some(popup) = &mut self.ai_usage_popup {
            popup.set_look(&self.gfx, crate::appearance::menu_bar())?;
        }
        Ok(())
    }

    pub(super) fn toggle_ai_usage_from_menu_bar(
        &mut self,
        screen: RECT,
        anchor_x: i32,
        bar_bottom: i32,
    ) -> Result<()> {
        let scale = system::monitor_at(POINT {
            x: anchor_x,
            y: bar_bottom.saturating_sub(4),
        })
        .map_or(1.0, |m| m.scale);
        let eff_bottom = if self.menu_bar_shown_bounds(screen).is_some() {
            bar_bottom
        } else {
            screen.top
        };
        let anchor = PopupAnchor::from_menu_bar_point(screen, anchor_x, eff_bottom);
        self.toggle_ai_usage_popup(
            anchor,
            scale,
            self.config.ai_usage_menu_bar_style == muelle_config::AiUsageStyle::Detailed,
        )
    }

    pub(super) fn toggle_ai_usage_popup(
        &mut self,
        anchor: PopupAnchor,
        scale: f32,
        detailed: bool,
    ) -> Result<()> {
        if self.ai_usage_popup.take().is_some() {
            return Ok(());
        }
        if !self.config.ai_usage && !self.config.ai_usage_dock {
            return Ok(());
        }
        self.dismiss_floating_panels(false);
        let (snap, active, refreshing) = self.current_ai_usage();
        self.record_ai_usage_history(&snap);
        let popup = AiUsagePopup::open(
            &self.gfx,
            anchor,
            scale,
            crate::appearance::menu_bar(),
            detailed,
            snap,
            active,
            refreshing,
            self.ai_usage_history.clone(),
        )?;
        self.ai_usage_popup = Some(popup);
        Ok(())
    }

    pub(super) fn ai_usage_popup_event(&mut self, hwnd: HWND, local_pt: POINT) -> Result<()> {
        let action = if let Some(popup) = &mut self.ai_usage_popup
            && popup.hwnd() == hwnd
        {
            popup.handle_click(&self.gfx, local_pt)?
        } else {
            return Ok(());
        };
        if matches!(action, Some(UsagePopupAction::Refresh)) {
            if let Some(bar) = &mut self.menubar
                && self.config.dock_status_items.ai_usage.is_in_menu_bar()
            {
                bar.refresh_ai_usage(true);
            } else {
                self.sync_fallback_status_watches();
                if let Some(monitor) = &mut self.dock_status.fallback_usage {
                    monitor.refresh(true);
                }
            }
            let (snap, active, refreshing) = self.current_ai_usage();
            if let Some(popup) = &mut self.ai_usage_popup {
                popup.update_data(
                    &self.gfx,
                    snap,
                    active,
                    refreshing,
                    self.ai_usage_history.clone(),
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn ai_usage_popup_wheel(&mut self, hwnd: HWND, delta: i16) -> Result<()> {
        if let Some(popup) = &mut self.ai_usage_popup
            && popup.hwnd() == hwnd
        {
            popup.scroll(delta)?;
        }
        Ok(())
    }

    pub(super) fn control_center_fallback_state(
        &mut self,
    ) -> (bool, bool, u8, bool, Option<String>, Option<MediaCardInfo>) {
        let snap = self.dock_status_snapshot();
        (
            matches!(snap.network, Network::Wifi { .. }),
            snap.bluetooth_on,
            snap.volume.map_or(0, |v| v.percent),
            snap.volume.is_some_and(|v| v.muted),
            snap.battery.map(|b| format!("{}%", b.percent)),
            None,
        )
    }

    pub(super) fn dock_status_set_volume(&mut self, percent: u8) -> Result<()> {
        if let Some(bar) = &mut self.menubar {
            bar.set_control_center_volume(percent)?;
        } else {
            self.sync_fallback_status_watches();
            if let Some(audio) = &mut self.dock_status.fallback_audio {
                audio.set_percent(percent)?;
            }
            self.dock_status.revision = self.dock_status.revision.wrapping_add(1);
            self.sync_dock_status();
        }
        Ok(())
    }

    pub(super) fn dock_status_toggle_mute(&mut self) -> Result<()> {
        if let Some(bar) = &mut self.menubar {
            bar.toggle_control_center_mute(&self.gfx)?;
        } else {
            self.sync_fallback_status_watches();
            if let Some(audio) = &mut self.dock_status.fallback_audio {
                audio.toggle_mute()?;
            }
            self.dock_status.revision = self.dock_status.revision.wrapping_add(1);
            self.sync_dock_status();
        }
        Ok(())
    }

    pub(super) fn dock_status_after_menu(&mut self, pointer: HWND) {
        for (slot, card_opt) in self.dock_status.cards.iter().enumerate() {
            let inside = card_opt.as_ref().is_some_and(|card| card.hwnd() == pointer);
            self.dock_status.hovering[slot] = inside;
            if let Some(card) = card_opt {
                card.track_after_menu(inside);
            }
        }
    }

    pub(super) fn dock_status_screen_rect(&self, kind: StatusItemKind) -> Option<RECT> {
        for card in self.dock_status.cards.iter().flatten() {
            if let Some(idx) = card.items.iter().position(|&k| k == kind) {
                return card.item_screen_rect(idx);
            }
        }
        None
    }

    pub(super) fn dock_status_trigger_at(&self, pt: POINT) -> Option<PopupTriggerKind> {
        for card in self.dock_status.cards.iter().flatten() {
            let r = card.key.placement.bounds;
            if pt.x < r.left || pt.x >= r.right || pt.y < r.top || pt.y >= r.bottom {
                continue;
            }
            let mut local = pt;
            // SAFETY: Read-only ScreenToClient coordinate mapping on live HWND.
            unsafe {
                let _ = ScreenToClient(card.hwnd(), &mut local);
            }
            if let Some((_, kind)) = card.item_at(local) {
                return match kind {
                    StatusItemKind::Widgets => None,
                    StatusItemKind::Search => Some(PopupTriggerKind::Search),
                    StatusItemKind::TaskView => Some(PopupTriggerKind::TaskView),
                    StatusItemKind::Notifications => Some(PopupTriggerKind::NotificationCenter),
                    StatusItemKind::AiUsage => Some(PopupTriggerKind::AiUsage),
                    StatusItemKind::ControlCenter
                    | StatusItemKind::Sound
                    | StatusItemKind::Network
                    | StatusItemKind::Bluetooth
                    | StatusItemKind::Battery => Some(PopupTriggerKind::ControlCenter),
                };
            }
        }
        None
    }

    pub(super) fn dock_status_changed(&mut self) -> Result<()> {
        if self.menubar.is_none() {
            if let Some(bt) = &self.dock_status.fallback_bluetooth {
                let _ = bt.is_on();
            }
            self.dock_status.revision = self.dock_status.revision.wrapping_add(1);
            self.sync_dock_status();
            self.refresh_dock()?;
            self.place_windows()?;
            self.render()?;
            if self.control_center.is_some() {
                self.sync_control_center()?;
            }
        }
        Ok(())
    }

    pub(super) fn sync_dock_status(&mut self) {
        if self.dock_status.locked
            || self.dock_status.sleeping
            || self.fullscreen
            || self.moving_since.is_some()
            || self.slide.value >= 1.0
        {
            self.suspend_dock_status_views();
            return;
        }
        let snap = self.dock_status_snapshot();
        let Some(stage) = self.stage.as_ref() else {
            self.suspend_dock_status_views();
            return;
        };
        let status_items = self.effective_dock_status_items();
        let slots = [
            DockWidgetPosition::FarLeft,
            DockWidgetPosition::DockLeft,
            DockWidgetPosition::DockRight,
            DockWidgetPosition::FarRight,
        ];
        let style = stage.key.dock_style();
        let screen = stage.key.screen;
        let scale = stage.scale;
        let places = stage.status_places;
        let revision = self.dock_status.revision;

        for (slot, pos) in slots.into_iter().enumerate() {
            let items = items_for_slot(status_items, pos, snap);
            let Some(placement) = places[slot] else {
                self.dock_status.cards[slot] = None;
                self.dock_status.hovering[slot] = false;
                continue;
            };
            if items.is_empty() {
                self.dock_status.cards[slot] = None;
                self.dock_status.hovering[slot] = false;
                continue;
            }
            let key = Key {
                slot,
                placement,
                screen,
                style,
                scale,
                snap,
                revision,
            };
            if key.visible_bounds().is_none() {
                self.dock_status.cards[slot] = None;
                self.dock_status.hovering[slot] = false;
                continue;
            }
            if let Some(card) = &mut self.dock_status.cards[slot]
                && card.key.same_surface(key)
                && card.items == items
            {
                if let Err(error) = card.reposition(key) {
                    muelle_shell::log::line(&format!("cápsula de estado del dock: {error:#}"));
                    self.dock_status.cards[slot] = None;
                    self.dock_status.hovering[slot] = false;
                }
                continue;
            }
            let result = if let Some(card) = &mut self.dock_status.cards[slot] {
                card.update(&self.gfx, key, items)
            } else {
                StatusCapsule::new(&self.gfx, key, items)
                    .map(|view| self.dock_status.cards[slot] = Some(view))
            };
            if let Err(error) = result {
                muelle_shell::log::line(&format!("cápsula de estado del dock: {error:#}"));
                self.dock_status.cards[slot] = None;
                self.dock_status.hovering[slot] = false;
            }
        }
    }

    pub(super) fn dock_status_event(
        &mut self,
        source: HWND,
        packed: usize,
    ) -> Result<Option<Outside>> {
        let Some(slot) = self
            .dock_status
            .cards
            .iter()
            .position(|c| c.as_ref().is_some_and(|card| card.hwnd() == source))
        else {
            return Ok(None);
        };
        let (event, local_pt, extra) = unpack_signal(packed);
        if event == EVENT_ENTER || event == 0 {
            let enter = event == EVENT_ENTER;
            self.dock_status.hovering[slot] = enter;
            if enter {
                unsafe {
                    let _ = KillTimer(Some(self.input), HIDE_TIMER);
                }
                if self.hovering
                    || self.pointed
                    || self.amount.target != 0.0
                    || self.slide.target != 0.0
                    || self.preview.is_some()
                {
                    self.last_frame = std::time::Instant::now();
                    self.hovering = false;
                    self.pointed = false;
                    self.hovered = None;
                    self.amount.target = 0.0;
                    self.slide.target = 0.0;
                    self.close_preview();
                    self.place_windows()?;
                    self.render()?;
                }
            } else if self.config.hides_automatically() && !self.dock_status_holds_open() {
                unsafe {
                    SetTimer(Some(self.input), HIDE_TIMER, HIDE_DELAY_MS, None);
                }
            }
            return Ok(None);
        }
        if self.drag.is_some() || self.drag_over || self.switching {
            return Ok(None);
        }
        let Some((idx, kind)) = self.dock_status.cards[slot]
            .as_ref()
            .and_then(|c| c.item_at(local_pt))
        else {
            return Ok(None);
        };

        if event == EVENT_WHEEL {
            if kind == StatusItemKind::Sound {
                let current = self.dock_status_snapshot().volume.map_or(0, |v| v.percent);
                let steps = (i32::from(extra) / 120).clamp(-4, 4);
                let delta = if steps == 0 {
                    if extra > 0 { 2 } else { -2 }
                } else {
                    steps * 2
                };
                let next = (i32::from(current) + delta).clamp(0, 100) as u8;
                if let Some(bar) = &mut self.menubar {
                    let _ = bar.set_control_center_volume(next);
                } else if let Some(audio) = &mut self.dock_status.fallback_audio {
                    let _ = audio.set_percent(next);
                }
                self.dock_status.revision = self.dock_status.revision.wrapping_add(1);
                self.sync_dock_status();
                if self.control_center.is_some() {
                    self.sync_control_center()?;
                }
            }
            return Ok(None);
        }

        let Some(card) = &self.dock_status.cards[slot] else {
            return Ok(None);
        };
        let rect = card
            .item_screen_rect(idx)
            .unwrap_or(card.key.placement.bounds);
        let screen = card.key.screen;
        let edge = card.key.placement.edge;
        let look = card.key.style.look;

        if event == EVENT_LEFT_CLICK {
            let anchor = PopupAnchor::from_dock_rect(screen, rect, edge);
            let scale = system::monitor_at(POINT {
                x: (rect.left + rect.right) / 2,
                y: (rect.top + rect.bottom) / 2,
            })
            .map_or(1.0, |m| m.scale);
            let cc_enabled = self.config.menu_bar_control_center
                && self.detailed.control_center.enabled
                && self.detailed.menubar.replace_quick_settings;
            match kind {
                StatusItemKind::Widgets => {
                    launcher::open_widgets();
                    return Ok(None);
                }
                StatusItemKind::Search => {
                    if self.config.start_menu_custom {
                        self.toggle_start_menu()?;
                    } else {
                        launcher::open_search();
                    }
                    return Ok(None);
                }
                StatusItemKind::TaskView => {
                    self.toggle_task_view()?;
                    return Ok(None);
                }
                StatusItemKind::Notifications => {
                    return self.open_notification_center_from_dock(Some(rect));
                }
                StatusItemKind::ControlCenter => {
                    if cc_enabled {
                        self.toggle_control_center_anchored(ControlPage::Main, anchor, scale)?;
                    } else {
                        launcher::open_quick_settings();
                    }
                    return Ok(None);
                }
                StatusItemKind::Sound => {
                    if cc_enabled {
                        self.toggle_control_center_anchored(
                            ControlPage::SoundOutput,
                            anchor,
                            scale,
                        )?;
                    } else {
                        launcher::open_sound();
                    }
                    return Ok(None);
                }
                StatusItemKind::Network => {
                    let net = self.dock_status_snapshot().network;
                    if matches!(net, Network::Ethernet) {
                        launcher::open_ethernet_settings();
                    } else if cc_enabled {
                        self.toggle_control_center_anchored(ControlPage::Main, anchor, scale)?;
                    } else if matches!(net, Network::Airplane) {
                        let _ = launcher::open("ms-settings:network-airplanemode");
                    } else {
                        launcher::open_network_list();
                    }
                    return Ok(None);
                }
                StatusItemKind::Bluetooth => {
                    if cc_enabled {
                        self.toggle_control_center_anchored(ControlPage::Main, anchor, scale)?;
                    } else {
                        launcher::open_bluetooth();
                    }
                    return Ok(None);
                }
                StatusItemKind::Battery => {
                    if cc_enabled {
                        self.toggle_control_center_anchored(ControlPage::Main, anchor, scale)?;
                    } else {
                        launcher::open_power_settings();
                    }
                    return Ok(None);
                }
                StatusItemKind::AiUsage => {
                    self.toggle_ai_usage_popup(
                        anchor,
                        scale,
                        self.config.ai_usage_dock_style == muelle_config::AiUsageStyle::Detailed,
                    )?;
                    return Ok(None);
                }
            }
        }

        if event == EVENT_RIGHT_CLICK {
            let placement = self
                .stage
                .as_ref()
                .map_or(Placement::Above, super::Stage::menu_placement);
            let anchor = match placement {
                Placement::Left => POINT {
                    x: rect.left,
                    y: (rect.top + rect.bottom) / 2,
                },
                Placement::Right => POINT {
                    x: rect.right,
                    y: (rect.top + rect.bottom) / 2,
                },
                _ => POINT {
                    x: (rect.left + rect.right) / 2,
                    y: rect.top,
                },
            };
            let t = crate::strings::text();
            let mut items = vec![
                MenuItem::Header(kind.label(t).to_owned()),
                MenuItem::Separator,
            ];
            let current = if kind == StatusItemKind::AiUsage {
                self.config.ai_usage_dock_position
            } else {
                kind.placement(self.config.dock_status_items)
                    .dock_position()
                    .unwrap_or(DockWidgetPosition::DockRight)
            };
            dock_widgets::append_position_menu_items(&mut items, current);
            items.extend([
                MenuItem::Separator,
                MenuItem::action(CMD_STATUS_MENU_BAR, t.dock_pos_menu_bar),
                MenuItem::action(CMD_STATUS_HIDE, t.dock_pos_hide),
                MenuItem::Separator,
                MenuItem::action(CMD_STATUS_SETTINGS, t.dock_clock_settings),
            ]);
            return Ok(Some(Outside::Menu(MenuRequest {
                gfx: self.gfx.clone(),
                target: MenuTarget::DockStatus(kind),
                items,
                anchor,
                placement,
                look,
            })));
        }

        Ok(None)
    }

    pub(super) fn dock_status_command(
        &mut self,
        kind: StatusItemKind,
        command: u32,
    ) -> Result<Option<Outside>> {
        if command == CMD_STATUS_SETTINGS {
            return Ok(Some(Outside::OpenSettings));
        }
        if kind == StatusItemKind::AiUsage {
            if let Some(pos) = dock_widgets::position_from_command(command) {
                self.config.ai_usage_dock = true;
                self.config.ai_usage_dock_position = pos;
                let mut map = serde_json::Map::new();
                map.insert("aiUsageDock".to_owned(), serde_json::Value::Bool(true));
                map.insert("aiUsageDockPosition".to_owned(), serde_json::to_value(pos)?);
                let _ = muelle_config::update_preferences(&muelle_config::default_path(), map);
            } else if command == CMD_STATUS_MENU_BAR {
                self.config.ai_usage = true;
                self.config.ai_usage_dock = false;
                let mut map = serde_json::Map::new();
                map.insert("aiUsage".to_owned(), serde_json::Value::Bool(true));
                map.insert("aiUsageDock".to_owned(), serde_json::Value::Bool(false));
                let _ = muelle_config::update_preferences(&muelle_config::default_path(), map);
            } else if command == CMD_STATUS_HIDE {
                self.config.ai_usage_dock = false;
                let mut map = serde_json::Map::new();
                map.insert("aiUsageDock".to_owned(), serde_json::Value::Bool(false));
                let _ = muelle_config::update_preferences(&muelle_config::default_path(), map);
            }
            self.apply_menu_bar_setting();
            self.refresh_dock()?;
            self.place_windows()?;
            self.render()?;
            return Ok(None);
        }
        let next = if let Some(pos) = dock_widgets::position_from_command(command) {
            Some(StatusItemPlacement::from_dock_position(pos))
        } else {
            match command {
                CMD_STATUS_MENU_BAR => Some(StatusItemPlacement::MenuBar),
                CMD_STATUS_HIDE => Some(StatusItemPlacement::Hidden),
                _ => None,
            }
        };
        if let Some(placement) = next
            && kind.placement(self.config.dock_status_items) != placement
        {
            kind.set_placement(&mut self.config.dock_status_items, placement);
            self.detailed.dock.status_items = self.config.dock_status_items;
            persist_dock_status_items(self.config.dock_status_items)?;
            self.apply_menu_bar_setting();
            self.refresh_dock()?;
            self.place_windows()?;
            self.render()?;
        }
        Ok(None)
    }
}
