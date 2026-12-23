//! Dock integration for Muelle Notification, Calendar & Focus Center.

use anyhow::Result;
use chrono::Utc;
use muelle_core::calendar::FocusState;
use muelle_shell::{
    notifications::{self, NotificationState},
    system::monitor_at,
};
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    UI::WindowsAndMessaging::{KillTimer, SetTimer},
};

use crate::{
    notification_center::{
        CenterAction, CenterConfig, DecodedEvent, FOCUS_TIMER, NotificationCenter, decode_event,
    },
    popup_anchor::PopupAnchor,
};

use super::{App, Outside};

impl App {
    fn center_config(&self) -> CenterConfig {
        CenterConfig::from_configs(&self.config, &self.detailed.calendar)
    }

    pub(super) fn toggle_notification_center(
        &mut self,
        screen: RECT,
        bar_bounds: RECT,
    ) -> Result<()> {
        if self.notif_center.take().is_some() {
            return Ok(());
        }
        if !self.config.menu_bar_notification_center {
            return Ok(());
        }
        self.dismiss_floating_panels(false);
        self.focus_timer
            .set_default_minutes(self.detailed.calendar.focus_default_minutes);
        let scale = monitor_at(POINT {
            x: bar_bounds.left + 8,
            y: bar_bounds.top + 8,
        })
        .map_or(1.0, |monitor| monitor.scale);
        let anchor = PopupAnchor::from_menu_bar(screen, bar_bounds, true);
        let center = NotificationCenter::open(
            &self.gfx,
            anchor,
            scale,
            crate::appearance::notification_center(),
            self.center_config(),
            &self.notif_state,
            &self.focus_timer,
        )?;
        self.notif_center = Some(center);
        Ok(())
    }

    pub(super) fn open_notification_center_from_dock(
        &mut self,
        anchor_rect: Option<RECT>,
    ) -> Result<Option<Outside>> {
        if self.config.menu_bar_notification_center {
            if self.notif_center.take().is_some() {
                return Ok(None);
            }
            let effective_rect = anchor_rect.or_else(|| {
                if !self.dock_is_shown() {
                    return None;
                }
                self.dock_clock
                    .card
                    .as_ref()
                    .map(|c| c.key.placement.bounds)
                    .or_else(|| {
                        self.dock_status_screen_rect(
                            crate::dock_status::StatusItemKind::Notifications,
                        )
                    })
            });
            let mon = effective_rect
                .and_then(|r| {
                    monitor_at(POINT {
                        x: (r.left + r.right) / 2,
                        y: (r.top + r.bottom) / 2,
                    })
                })
                .or_else(muelle_shell::system::primary_monitor);
            if let Some(mon) = mon {
                self.dismiss_floating_panels(false);
                self.focus_timer
                    .set_default_minutes(self.detailed.calendar.focus_default_minutes);
                let edge = self.stage.as_ref().map_or_else(
                    || match self.config.dock_position {
                        muelle_config::DockPosition::Left => muelle_core::frame::DockEdge::Left,
                        muelle_config::DockPosition::Right => muelle_core::frame::DockEdge::Right,
                        muelle_config::DockPosition::Bottom => muelle_core::frame::DockEdge::Bottom,
                    },
                    |stage| stage.frame.edge,
                );
                let anchor = if let Some(mut rect) = effective_rect {
                    // For in-dock Clock / Status widgets, expand the anchor outward to the
                    // outer Dock glass edge (and hover-expanded rim) so the Calendar card
                    // floats cleanly with a real gap above the Dock instead of touching it.
                    let pad_px = (9.0 * mon.scale).round() as i32;
                    if let Some(stage) = &self.stage {
                        let dock = stage.rest_zone;
                        match edge {
                            muelle_core::frame::DockEdge::Bottom => {
                                rect.top = rect.top.min(dock.top).min(rect.top - pad_px);
                            }
                            muelle_core::frame::DockEdge::Left => {
                                rect.right = rect.right.max(dock.right).max(rect.right + pad_px);
                            }
                            muelle_core::frame::DockEdge::Right => {
                                rect.left = rect.left.min(dock.left).min(rect.left - pad_px);
                            }
                        }
                    } else {
                        match edge {
                            muelle_core::frame::DockEdge::Bottom => rect.top -= pad_px,
                            muelle_core::frame::DockEdge::Left => rect.right += pad_px,
                            muelle_core::frame::DockEdge::Right => rect.left -= pad_px,
                        }
                    }
                    PopupAnchor::from_dock_rect(mon.screen, rect, edge)
                } else if let Some(bar_bounds) = self.menu_bar_shown_bounds(mon.screen) {
                    PopupAnchor::from_menu_bar(mon.screen, bar_bounds, true)
                } else {
                    let prefer_dock = self.config.dock_clock
                        || self
                            .config
                            .dock_status_items
                            .notifications
                            .dock_position()
                            .is_some();
                    self.screen_edge_popup_anchor(mon.screen, prefer_dock, true)
                };
                let center = NotificationCenter::open(
                    &self.gfx,
                    anchor,
                    mon.scale,
                    crate::appearance::notification_center(),
                    self.center_config(),
                    &self.notif_state,
                    &self.focus_timer,
                )?;
                self.notif_center = Some(center);
                return Ok(None);
            }
        }
        let target = self
            .config
            .menu_bar_clock_target
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("ms-settings:dateandtime")
            .to_owned();
        Ok(Some(Outside::Open(target)))
    }

    pub(super) fn sync_notification_center(&mut self) -> Result<()> {
        if !self.config.menu_bar_notification_center {
            self.notif_center = None;
            return Ok(());
        }
        self.focus_timer
            .set_default_minutes(self.detailed.calendar.focus_default_minutes);
        let cfg = self.center_config();
        let look = crate::appearance::notification_center();
        if let Some(center) = &mut self.notif_center {
            center.cfg = cfg;
            center.look = look;
            center.rebuild(&self.gfx, &self.notif_state, &self.focus_timer)?;
        }
        Ok(())
    }

    pub(super) fn notification_center_wheel(&mut self, delta: i16, client_pt: POINT) -> Result<()> {
        if let Some(center) = &mut self.notif_center {
            center.handle_wheel(
                &self.gfx,
                &self.notif_state,
                &self.focus_timer,
                delta,
                client_pt,
            )?;
        }
        Ok(())
    }

    pub(super) fn notification_center_loaded(&mut self, hwnd: HWND, ptr: isize) -> Result<()> {
        let items = crate::notification_center::take_loaded_items(ptr);
        if let Some(center) = &mut self.notif_center
            && center.hwnd() == hwnd
        {
            center.set_items(&self.gfx, items, &self.notif_state, &self.focus_timer)?;
        }
        Ok(())
    }

    pub(super) fn notification_center_event(
        &mut self,
        hwnd: HWND,
        raw: isize,
    ) -> Result<Option<Outside>> {
        if !self
            .notif_center
            .as_ref()
            .is_some_and(|center| center.hwnd() == hwnd)
        {
            return Ok(None);
        }
        match decode_event(raw) {
            DecodedEvent::Close => {
                self.notif_center = None;
            }
            DecodedEvent::CancelPress => {
                if let Some(center) = &mut self.notif_center {
                    center.cancel_press();
                }
            }
            DecodedEvent::Scroll(delta) => {
                if let Some(center) = &mut self.notif_center {
                    center.scroll(delta)?;
                }
            }
            DecodedEvent::Press(point) => {
                if let Some(center) = &mut self.notif_center {
                    center.handle_press(point, &self.notif_state);
                }
            }
            DecodedEvent::Release(point) => {
                let action = self
                    .notif_center
                    .as_mut()
                    .and_then(|center| center.handle_release(point, &self.notif_state));
                let Some(action) = action else {
                    return Ok(None);
                };
                match action {
                    CenterAction::OpenSettings => {
                        self.notif_center = None;
                        return Ok(Some(Outside::Open("ms-settings:notifications".into())));
                    }
                    CenterAction::ToggleDnd => {
                        self.notif_state.dnd = !self.notif_state.dnd;
                        self.persist_notif_state();
                        if let Some(center) = &mut self.notif_center {
                            center.rebuild(&self.gfx, &self.notif_state, &self.focus_timer)?;
                        }
                    }
                    CenterAction::ClearAll => {
                        if let Some(center) = &self.notif_center {
                            let visible = center.visible_items(&self.notif_state);
                            notifications::clear_all_notifications_async(visible);
                        }
                        let latest = self
                            .notif_center
                            .as_ref()
                            .map_or(0, NotificationCenter::latest_arrival)
                            .max(Utc::now().timestamp());
                        self.notif_state.clear_all(latest);
                        notifications::prune_non_alarm_history(&self.notif_state);
                        self.persist_notif_state();
                        self.toast_overlay = None;
                        crate::toast_notifications::arm_timer(self.input, false);
                        if let Some(center) = &mut self.notif_center {
                            center.rebuild(&self.gfx, &self.notif_state, &self.focus_timer)?;
                        }
                    }
                    CenterAction::DismissItem(id) => {
                        let dismissed_item = self
                            .notif_center
                            .as_ref()
                            .and_then(|center| center.find_item(id));
                        if let Some(item) = dismissed_item {
                            notifications::invoke_toast_action_async(item, None);
                        }
                        self.dismiss_notification_locally(id)?;
                    }
                    CenterAction::OpenItem(id) => {
                        let target_item = self
                            .notif_center
                            .as_ref()
                            .and_then(|center| center.find_item(id));
                        if let Some(item) = target_item {
                            self.notif_center = None;
                            let _ = self.hide_if_unused();
                            if let Some(hwnds) = self.find_windows_for_notification(&item) {
                                return Ok(Some(Outside::Activate(hwnds)));
                            }
                            notifications::open_notification_app_async(item);
                        }
                    }
                    CenterAction::InvokeAction(id, action_idx) => {
                        let target_item = self
                            .notif_center
                            .as_ref()
                            .and_then(|center| center.find_item(id));
                        if let Some(item) = target_item
                            && let Some(btn) = item.actions.get(action_idx).cloned()
                        {
                            let act_type = btn.activation_type.trim().to_ascii_lowercase();
                            let args_lower = btn.arguments.trim().to_ascii_lowercase();
                            let is_dismiss_like = args_lower.contains("dismiss")
                                || args_lower.contains("snooze")
                                || act_type == "background"
                                || act_type == "system"
                                || item.is_alarm_like();
                            if act_type == "protocol" && !btn.arguments.trim().is_empty() {
                                self.notif_center = None;
                                let _ = self.hide_if_unused();
                                return Ok(Some(Outside::Open(btn.arguments.trim().to_owned())));
                            }
                            if !is_dismiss_like {
                                // Foreground / "Open <App>" buttons: activate the running app
                                // or launch it directly without flashing Windows' native flyout.
                                self.notif_center = None;
                                let _ = self.hide_if_unused();
                                if let Some(hwnds) = self.find_windows_for_notification(&item) {
                                    return Ok(Some(Outside::Activate(hwnds)));
                                }
                                notifications::open_notification_app_async(item);
                            } else {
                                notifications::invoke_toast_action_async(item, Some(btn));
                                self.dismiss_notification_locally(id)?;
                            }
                        }
                    }
                    CenterAction::DismissEmpty => {
                        self.notif_center = None;
                    }
                    CenterAction::PrevMonth => {
                        if let Some(center) = &mut self.notif_center {
                            center.shift_month(
                                &self.gfx,
                                -1,
                                &self.notif_state,
                                &self.focus_timer,
                            )?;
                        }
                    }
                    CenterAction::NextMonth => {
                        if let Some(center) = &mut self.notif_center {
                            center.shift_month(
                                &self.gfx,
                                1,
                                &self.notif_state,
                                &self.focus_timer,
                            )?;
                        }
                    }
                    CenterAction::ZoomOutCalendar => {
                        if let Some(center) = &mut self.notif_center {
                            center.zoom_out_calendar(
                                &self.gfx,
                                &self.notif_state,
                                &self.focus_timer,
                            )?;
                        }
                    }
                    CenterAction::SelectMonth(month) => {
                        if let Some(center) = &mut self.notif_center {
                            center.select_month(
                                &self.gfx,
                                month,
                                &self.notif_state,
                                &self.focus_timer,
                            )?;
                        }
                    }
                    CenterAction::SelectYear(year) => {
                        if let Some(center) = &mut self.notif_center {
                            center.select_year(
                                &self.gfx,
                                year,
                                &self.notif_state,
                                &self.focus_timer,
                            )?;
                        }
                    }
                    CenterAction::FocusMinus => {
                        let step = self.detailed.calendar.focus_step_minutes.max(1) as i32;
                        self.focus_timer.adjust_minutes(-step);
                        if let Some(center) = &mut self.notif_center {
                            center.rebuild(&self.gfx, &self.notif_state, &self.focus_timer)?;
                        }
                    }
                    CenterAction::FocusPlus => {
                        let step = self.detailed.calendar.focus_step_minutes.max(1) as i32;
                        self.focus_timer.adjust_minutes(step);
                        if let Some(center) = &mut self.notif_center {
                            center.rebuild(&self.gfx, &self.notif_state, &self.focus_timer)?;
                        }
                    }
                    CenterAction::FocusToggle => {
                        self.focus_timer.toggle();
                        self.sync_focus_timer();
                        if let Some(center) = &mut self.notif_center {
                            center.rebuild(&self.gfx, &self.notif_state, &self.focus_timer)?;
                        }
                    }
                    CenterAction::FocusReset => {
                        self.focus_timer.reset();
                        self.sync_focus_timer();
                        if let Some(center) = &mut self.notif_center {
                            center.rebuild(&self.gfx, &self.notif_state, &self.focus_timer)?;
                        }
                    }
                }
            }
        }
        Ok(None)
    }

    pub(super) fn focus_timer_tick(&mut self) -> Result<()> {
        let finished = self.focus_timer.tick_second();
        if finished || self.focus_timer.state() != FocusState::Running {
            self.sync_focus_timer();
        }
        if let Some(center) = &mut self.notif_center {
            center.rebuild(&self.gfx, &self.notif_state, &self.focus_timer)?;
        }
        Ok(())
    }

    fn sync_focus_timer(&self) {
        // Active 1s timer only while Focus countdown runs; zero idle polling otherwise.
        unsafe {
            if self.focus_timer.state() == FocusState::Running {
                SetTimer(Some(self.input), FOCUS_TIMER, 1000, None);
            } else {
                let _ = KillTimer(Some(self.input), FOCUS_TIMER);
            }
        }
    }

    fn persist_notif_state(&self) {
        let state = self.notif_state.clone();
        std::thread::Builder::new()
            .name("muelle-notif-state".into())
            .spawn(move || {
                let _ = state.save(&NotificationState::default_path());
            })
            .ok();
    }

    fn dismiss_notification_locally(&mut self, id: i64) -> Result<()> {
        self.notif_state.dismiss(id);
        notifications::prune_non_alarm_history(&self.notif_state);
        self.persist_notif_state();
        if let Some(overlay) = &mut self.toast_overlay
            && !overlay.dismiss(&self.gfx, id)?
        {
            self.toast_overlay = None;
            crate::toast_notifications::arm_timer(self.input, false);
        }
        if let Some(center) = &mut self.notif_center {
            center.rebuild(&self.gfx, &self.notif_state, &self.focus_timer)?;
        }
        Ok(())
    }

    pub(super) fn sync_toast_watcher(&mut self) {
        if self.config.notifications_custom_toasts {
            if self.toast_watch.is_none() {
                self.toast_watch =
                    crate::toast_notifications::ToastWatch::start(self.input.0 as isize);
            }
        } else {
            self.toast_watch = None;
            self.toast_overlay = None;
            crate::toast_notifications::arm_timer(self.input, false);
        }
    }

    pub(super) fn toast_arrived(&mut self, ptr: isize) -> Result<()> {
        let update = crate::toast_notifications::take_arrived(ptr);
        if let Some(overlay) = &mut self.toast_overlay
            && !overlay.sync_live_ids(&self.gfx, &update.live_ids)?
        {
            self.toast_overlay = None;
            crate::toast_notifications::arm_timer(self.input, false);
        }
        if let Some(center) = &self.notif_center {
            center.reload_async();
        }
        if !self.config.notifications_custom_toasts || self.notif_state.dnd || self.fullscreen {
            return Ok(());
        }
        let filtered: Vec<_> = update
            .fresh
            .into_iter()
            .filter(|i| {
                i.arrival_unix > self.notif_state.cleared_before
                    && !self.notif_state.dismissed_ids.contains(&i.id)
            })
            .collect();
        if filtered.is_empty() {
            return Ok(());
        }
        let top_inset = muelle_shell::system::primary_monitor()
            .map_or(0, |mon| self.menu_bar_shown_inset(mon.screen));
        let look = crate::appearance::notification_center();
        let next = crate::toast_notifications::ToastOverlay::push(
            self.toast_overlay.take(),
            &self.gfx,
            filtered,
            look,
            top_inset,
        )?;
        self.toast_overlay = next;
        crate::toast_notifications::arm_timer(self.input, self.toast_overlay.is_some());
        Ok(())
    }

    pub(super) fn toast_tick(&mut self) -> Result<()> {
        let mut pt = POINT::default();
        // SAFETY: Read-only cursor query for toast hover pause.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt);
        }
        if let Some(overlay) = &mut self.toast_overlay
            && !overlay.prune_expired(&self.gfx, pt)?
        {
            self.toast_overlay = None;
            crate::toast_notifications::arm_timer(self.input, false);
        }
        Ok(())
    }

    pub(super) fn toast_event(&mut self, hwnd: HWND, raw: isize) -> Result<Option<Outside>> {
        if !self
            .toast_overlay
            .as_ref()
            .is_some_and(|o| o.hwnd() == hwnd)
        {
            return Ok(None);
        }
        match crate::toast_notifications::decode(raw) {
            crate::start_menu::DecodedEvent::Close | crate::start_menu::DecodedEvent::CloseAll => {
                self.toast_overlay = None;
                crate::toast_notifications::arm_timer(self.input, false);
            }
            crate::start_menu::DecodedEvent::Press(point) => {
                if let Some(overlay) = &mut self.toast_overlay {
                    overlay.handle_press(point);
                }
            }
            crate::start_menu::DecodedEvent::Release(point) => {
                let action = self
                    .toast_overlay
                    .as_mut()
                    .and_then(|o| o.handle_release(point));
                match action {
                    Some(crate::toast_notifications::ToastAction::DismissToast(id)) => {
                        let dismissed_item = self
                            .toast_overlay
                            .as_ref()
                            .and_then(|o| o.item(id))
                            .cloned();
                        if let Some(item) = dismissed_item {
                            notifications::invoke_toast_action_async(item, None);
                        }
                        self.dismiss_notification_locally(id)?;
                    }
                    Some(crate::toast_notifications::ToastAction::InvokeAction(id, btn)) => {
                        let target_item = self
                            .toast_overlay
                            .as_ref()
                            .and_then(|o| o.item(id))
                            .cloned();
                        if let Some(item) = target_item {
                            notifications::invoke_toast_action_async(item, Some(btn.clone()));
                        }
                        let closes_item = btn.arguments.to_ascii_lowercase().contains("dismiss")
                            || btn.arguments.to_ascii_lowercase().contains("snooze")
                            || btn.activation_type.eq_ignore_ascii_case("background")
                            || btn.activation_type.eq_ignore_ascii_case("system");
                        if closes_item {
                            self.dismiss_notification_locally(id)?;
                        } else if let Some(overlay) = &mut self.toast_overlay
                            && !overlay.dismiss(&self.gfx, id)?
                        {
                            self.toast_overlay = None;
                            crate::toast_notifications::arm_timer(self.input, false);
                        }
                    }
                    Some(crate::toast_notifications::ToastAction::DismissAll) => {
                        self.toast_overlay = None;
                        crate::toast_notifications::arm_timer(self.input, false);
                    }
                    Some(crate::toast_notifications::ToastAction::OpenCenter) => {
                        self.toast_overlay = None;
                        crate::toast_notifications::arm_timer(self.input, false);
                        if self.config.menu_bar_notification_center
                            && let Some(mon) = muelle_shell::system::primary_monitor()
                            && let Some(bar_bounds) = self.menu_bar_shown_bounds(mon.screen)
                        {
                            return Ok(Some(Outside::ToggleNotificationCenter {
                                screen: mon.screen,
                                bar: bar_bounds,
                            }));
                        }
                        return self.open_notification_center_from_dock(None);
                    }
                    None => {}
                }
            }
            _ => {}
        }
        Ok(None)
    }

    fn find_windows_for_notification(
        &self,
        item: &muelle_shell::notifications::NotificationItem,
    ) -> Option<Vec<isize>> {
        let id_lower = item.app_id.trim().to_ascii_lowercase();
        let name_fold = muelle_shell::apps::fold_search_text(item.app_name.trim());
        let mut matched: Vec<isize> = self
            .windows
            .iter()
            .filter(|w| {
                let wid = w.app_id.trim().to_ascii_lowercase();
                if !id_lower.is_empty()
                    && (wid == id_lower
                        || wid.ends_with(&format!("\\{id_lower}"))
                        || id_lower.ends_with(&format!("\\{wid}")))
                {
                    return true;
                }
                if name_fold.chars().count() >= 3 {
                    let display = self
                        .names
                        .get(&w.app_id)
                        .map(|s| muelle_shell::apps::fold_search_text(s))
                        .unwrap_or_default();
                    if !display.is_empty()
                        && (display == name_fold
                            || display.contains(&name_fold)
                            || name_fold.contains(&display))
                    {
                        return true;
                    }
                }
                false
            })
            .map(|w| w.hwnd)
            .collect();
        if matched.is_empty() {
            None
        } else {
            matched.dedup();
            Some(matched)
        }
    }
}
