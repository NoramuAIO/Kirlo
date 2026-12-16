//! Lifecycle, fallback telemetry watches, click/wheel/menu handling, and anchoring
//! for Dock-resident status capsules (`MuelleDockStatus`).

use anyhow::Result;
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
    control_center::{ControlPage, MediaCardInfo},
    dock_status::{
        EVENT_ENTER, EVENT_LEFT_CLICK, EVENT_RIGHT_CLICK, EVENT_WHEEL, Key, StatusCapsule,
        StatusItemKind, StatusSnapshot, items_for_slot, unpack_signal,
    },
    dock_widgets,
    menu::Placement,
    menubar::PopupTriggerKind,
    popup_anchor::PopupAnchor,
};

pub(super) const EVENT: u32 = WM_APP + 151;
pub(super) const STATUS_CHANGED: u32 = WM_APP + 152;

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

    fn dock_status_needs_telemetry(&self) -> bool {
        let cfg = self.config.dock_status_items;
        let has_any_dock = StatusItemKind::ALL
            .into_iter()
            .any(|kind| kind.placement(cfg).dock_position().is_some());
        has_any_dock
            || (self.config.menu_bar_control_center
                && self.detailed.control_center.enabled
                && self.detailed.menubar.replace_quick_settings)
    }

    pub(super) fn sync_fallback_status_watches(&mut self) {
        if self.menubar.is_some() || !self.dock_status_needs_telemetry() {
            self.dock_status.fallback_audio = None;
            self.dock_status.fallback_network = None;
            self.dock_status.fallback_bluetooth = None;
            return;
        }
        let hwnd = self.input.0 as isize;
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

    pub(super) fn dock_status_snapshot(&mut self) -> StatusSnapshot {
        if let Some(bar) = &self.menubar {
            let snap = bar.status_snapshot();
            self.dock_status.last_snap = snap;
            return snap;
        }
        self.sync_fallback_status_watches();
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
        };
        self.dock_status.last_snap = snap;
        snap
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
            self.dock_status.hovering[slot] =
                card_opt.as_ref().is_some_and(|card| card.hwnd() == pointer);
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
        let status_items = self.config.dock_status_items;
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
            let current = kind
                .placement(self.config.dock_status_items)
                .dock_position()
                .unwrap_or(DockWidgetPosition::DockRight);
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
        let next = if let Some(pos) = dock_widgets::position_from_command(command) {
            Some(StatusItemPlacement::from_dock_position(pos))
        } else {
            match command {
                CMD_STATUS_MENU_BAR => Some(StatusItemPlacement::MenuBar),
                CMD_STATUS_HIDE => Some(StatusItemPlacement::Hidden),
                CMD_STATUS_SETTINGS => return Ok(Some(Outside::OpenSettings)),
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
