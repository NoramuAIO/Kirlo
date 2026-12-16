//! Redesigned Muelle Control Center (Quick Settings), replacing Windows' native
//! Quick Settings flyout with sleek frosted Bento glass surfaces, compact header
//! controls, integrated audio capsule with live volume feedback, separated Now Playing
//! media banner above, Sound Output switcher, Project mode selector, and Accessibility menu.

use std::{collections::HashMap, path::Path, sync::Arc, thread};

use anyhow::Result;
use muelle_config::ControlCenterDetailedConfig;
use muelle_shell::{
    control_center::{self as cc, ProjectMode, QuickSettingsSnapshot},
    icons::{self, IconImage},
    launcher,
    system::{self, accent_color},
};
use windows::{
    Foundation::TimeSpan,
    UI::{
        Color,
        Composition::{
            CompositionRoundedRectangleGeometry, ContainerVisual, Desktop::DesktopWindowTarget,
            SpriteVisual, VisualCollection,
        },
    },
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute},
        System::{LibraryLoader::GetModuleHandleW, WinRT::Composition::ICompositorDesktopInterop},
        UI::{
            Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE},
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetForegroundWindow,
                HWND_TOPMOST, MA_NOACTIVATE, RegisterClassW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
                SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos, ShowWindow, WA_INACTIVE,
                WM_ACTIVATE, WM_APP, WM_CAPTURECHANGED, WM_CLOSE, WM_KEYDOWN, WM_LBUTTONDOWN,
                WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL,
                WM_RBUTTONDOWN, WM_SETCURSOR, WNDCLASSW, WS_EX_NOACTIVATE,
                WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            },
        },
    },
    core::{BOOL, Interface, h, w},
};
use windows_numerics::{Vector2, Vector3};

use crate::{
    appearance::Look,
    cursor::{HoverCursor, handle_set_cursor, set_zones},
    gfx::{Gfx, Ink},
    media::Control as MediaControl,
    popup_anchor::PopupAnchor,
    scene::Theme,
    start_menu::{
        ACTION_CLOSE, ACTION_PRESS_FLAG, DecodedEvent, add_sprite, contains, decode_event,
        is_dark_rgb, post_window_event, rect_f,
    },
    strings,
};

pub(crate) const POPUP_EVENT: u32 = WM_APP + 135;
pub(crate) const SNAPSHOT_READY: u32 = WM_APP + 136;
pub(crate) const POPUP_WHEEL: u32 = WM_APP + 144;

pub(crate) struct SnapshotPayload {
    pub snap: QuickSettingsSnapshot,
    pub session_icons: HashMap<String, Arc<IconImage>>,
}

static LAST_WIFI_AVAILABLE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static LAST_BT_AVAILABLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const ACTION_MOVE_FLAG: isize = 0x5_0000_0000;
const SCREEN_MARGIN: f32 = 12.0;
const BAR_GAP: f32 = 8.0;
const CARD_GAP: f32 = 8.0;
const OPEN_ANIM_MS: i64 = 180;
const PAGE_ANIM_MS: i64 = 165;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingAnimation {
    Open,
    SlideForward,
    SlideBack,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaCardInfo {
    pub title: String,
    pub artist: String,
    pub source_name: String,
    pub playing: bool,
    pub art: Option<Arc<IconImage>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ControlPage {
    #[default]
    Main,
    SoundOutput,
    Project,
    Accessibility,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlAction {
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    ToggleWifi,
    ToggleBluetooth,
    ToggleNightLight,
    ToggleEnergySaver,
    ToggleLiveCaptions,
    ToggleNearbySharing,
    OpenProjectPage,
    OpenAccessibilityPage,
    OpenSoundOutputPage,
    BackToMain,
    ToggleMute,
    SetVolume(u8),
    SelectAudioOutput(String),
    SetAppVolume(String, u8),
    ToggleAppMute(String),
    SelectProjectMode(ProjectMode),
    OpenWirelessDisplay,
    ToggleMagnifier,
    ToggleNarrator,
    ToggleColorFilters,
    ToggleMonoAudio,
    OpenHighContrast,
    OpenMoreAccessibility,
    OpenSettings,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SliderChange {
    Master(u8),
    App(String, u8),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ActiveSliderDrag {
    Master,
    App(String),
}

#[derive(Clone, Debug)]
pub struct MixerRowLayout {
    pub session_id: String,
    pub card_rect: RECT,
    pub mute_btn: RECT,
    pub track_rect: RECT,
    pub pct_anchor: POINT,
}

#[derive(Clone, Debug)]
struct HitZone {
    rect: RECT,
    action: ControlAction,
}

#[derive(Clone, Debug)]
pub struct ControlLayout {
    pub bounds: RECT,
    pub width: f32,
    pub media_card: Option<RECT>,
    pub media_art: Option<RECT>,
    pub media_prev: Option<RECT>,
    pub media_play: Option<RECT>,
    pub media_next: Option<RECT>,
    pub main_card: RECT,
    pub header_rect: Option<RECT>,
    pub back_btn: Option<RECT>,
    pub tiles: Vec<(RECT, QuickTileKind)>,
    pub volume_card: Option<RECT>,
    pub volume_pct_anchor: Option<POINT>,
    pub volume_row: Option<VolumeWidgets>,
    pub sub_rows: Vec<(RECT, ControlAction)>,
    pub mixer_header_pos: Option<(f32, f32)>,
    pub mixer_empty_rect: Option<RECT>,
    pub mixer_rows: Vec<MixerRowLayout>,
    pub sound_viewport: Option<RECT>,
    pub sound_scroll_max: f32,
    pub settings_btn: Option<RECT>,
    hits: Vec<HitZone>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickTileKind {
    Wifi,
    Bluetooth,
    NightLight,
    EnergySaver,
    LiveCaptions,
    NearbySharing,
    Project,
    Accessibility,
}

#[derive(Clone, Copy, Debug)]
pub struct VolumeWidgets {
    pub mute_btn: RECT,
    pub track_rect: RECT,
    pub output_btn: Option<RECT>,
}

impl ControlLayout {
    #[cfg(test)]
    #[must_use]
    pub fn compute(
        anchor: PopupAnchor,
        scale: f32,
        cfg: &ControlCenterDetailedConfig,
        page: ControlPage,
        has_media: bool,
        audio_count: usize,
    ) -> Self {
        Self::compute_with_sessions(
            anchor,
            scale,
            cfg,
            page,
            has_media,
            audio_count,
            &[],
            true,
            true,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Hardware-aware Control Center layout filters Wi-Fi/Bluetooth tiles and sizes Volume Mixer rows"
    )]
    #[must_use]
    pub fn compute_with_sessions(
        anchor: PopupAnchor,
        scale: f32,
        cfg: &ControlCenterDetailedConfig,
        page: ControlPage,
        has_media: bool,
        audio_count: usize,
        session_ids: &[String],
        wifi_available: bool,
        bluetooth_available: bool,
    ) -> Self {
        let screen = anchor.screen;
        let px = |v: f32| (v * scale).round();
        let w = px(cfg.width_px).min((screen.right - screen.left - 24).max(264) as f32);
        let pad = px(12.0);
        let gap = px(7.0);
        let mut y = 0.0f32;
        let mut hits = Vec::new();

        // 1. Optional sleek frosted Now Playing banner right above the main card.
        let (media_card, media_art, media_prev, media_play, media_next) =
            if cfg.show_media_card && has_media {
                let mh = px(84.0);
                let card = rect_f(0.0, y, w, mh);
                let art_s = px(56.0);
                let art = rect_f(pad, y + (mh - art_s) * 0.5, art_s, art_s);
                let btn_s = px(26.0);
                let play_s = px(28.0);
                let btn_gap = px(5.0);
                let next_x = w - pad - btn_s;
                let play_x = next_x - btn_gap - play_s;
                let prev_x = play_x - btn_gap - btn_s;
                let btn_y = y + mh - pad - play_s + px(2.0);
                let side_btn_y = btn_y + (play_s - btn_s) * 0.5;
                let prev = rect_f(prev_x, side_btn_y, btn_s, btn_s);
                let play = rect_f(play_x, btn_y, play_s, play_s);
                let next = rect_f(next_x, side_btn_y, btn_s, btn_s);
                hits.push(HitZone {
                    rect: prev,
                    action: ControlAction::MediaPrev,
                });
                hits.push(HitZone {
                    rect: play,
                    action: ControlAction::MediaPlayPause,
                });
                hits.push(HitZone {
                    rect: next,
                    action: ControlAction::MediaNext,
                });
                y += mh + px(CARD_GAP);
                (Some(card), Some(art), Some(prev), Some(play), Some(next))
            } else {
                (None, None, None, None, None)
            };

        let main_top = y;
        let mut cy = main_top + pad;
        let mut header_rect = None;
        let mut back_btn = None;
        let mut tiles = Vec::new();
        let mut volume_card = None;
        let mut volume_pct_anchor = None;
        let mut volume_row = None;
        let mut sub_rows = Vec::new();
        let mut mixer_header_pos = None;
        let mut mixer_empty_rect = None;
        let mut mixer_rows = Vec::new();
        let mut sound_viewport = None;
        let mut sound_scroll_max = 0.0f32;
        let mut settings_btn = None;

        match page {
            ControlPage::Main => {
                // Compact status + settings header bar
                let hdr_h = px(26.0);
                header_rect = Some(rect_f(pad, cy, w - 2.0 * pad, hdr_h));
                let gear_s = px(26.0);
                let gear = rect_f(w - pad - gear_s, cy, gear_s, gear_s);
                hits.push(HitZone {
                    rect: gear,
                    action: ControlAction::OpenSettings,
                });
                settings_btn = Some(gear);
                cy += hdr_h + px(9.0);

                // Top connectivity hero strip (only when hardware radios exist)
                let mut radio_kinds = Vec::with_capacity(2);
                if cfg.show_wifi && wifi_available {
                    radio_kinds.push(QuickTileKind::Wifi);
                }
                if cfg.show_bluetooth && bluetooth_available {
                    radio_kinds.push(QuickTileKind::Bluetooth);
                }
                if !radio_kinds.is_empty() {
                    let cols = radio_kinds.len();
                    let tile_w = (w - 2.0 * pad - (cols as f32 - 1.0) * gap) / cols as f32;
                    let tile_h = px(46.0);
                    for (idx, kind) in radio_kinds.iter().enumerate() {
                        let tx = pad + idx as f32 * (tile_w + gap);
                        let rect = rect_f(tx, cy, tile_w, tile_h);
                        let action = match kind {
                            QuickTileKind::Wifi => ControlAction::ToggleWifi,
                            QuickTileKind::Bluetooth => ControlAction::ToggleBluetooth,
                            _ => unreachable!(),
                        };
                        tiles.push((rect, *kind));
                        hits.push(HitZone { rect, action });
                    }
                    cy += tile_h + px(8.0);
                }

                // Bento 2-column quick controls
                let mut quick_kinds = Vec::new();
                if cfg.show_night_light {
                    quick_kinds.push(QuickTileKind::NightLight);
                }
                if cfg.show_energy_saver {
                    quick_kinds.push(QuickTileKind::EnergySaver);
                }
                if cfg.show_live_captions {
                    quick_kinds.push(QuickTileKind::LiveCaptions);
                }
                if cfg.show_nearby_sharing {
                    quick_kinds.push(QuickTileKind::NearbySharing);
                }
                if cfg.show_project {
                    quick_kinds.push(QuickTileKind::Project);
                }
                if cfg.show_accessibility {
                    quick_kinds.push(QuickTileKind::Accessibility);
                }

                if !quick_kinds.is_empty() {
                    let cols = 2usize;
                    let tile_w = (w - 2.0 * pad - (cols as f32 - 1.0) * gap) / cols as f32;
                    let tile_h = px(42.0);
                    for (idx, kind) in quick_kinds.iter().enumerate() {
                        let col = idx % cols;
                        let row = idx / cols;
                        let span_full =
                            idx + 1 == quick_kinds.len() && quick_kinds.len() % cols == 1;
                        let tx = pad + col as f32 * (tile_w + gap);
                        let ty = cy + row as f32 * (tile_h + gap);
                        let tw = if span_full { w - 2.0 * pad } else { tile_w };
                        let rect = rect_f(tx, ty, tw, tile_h);
                        let action = match kind {
                            QuickTileKind::NightLight => ControlAction::ToggleNightLight,
                            QuickTileKind::EnergySaver => ControlAction::ToggleEnergySaver,
                            QuickTileKind::LiveCaptions => ControlAction::ToggleLiveCaptions,
                            QuickTileKind::NearbySharing => ControlAction::ToggleNearbySharing,
                            QuickTileKind::Project => ControlAction::OpenProjectPage,
                            QuickTileKind::Accessibility => ControlAction::OpenAccessibilityPage,
                            QuickTileKind::Wifi | QuickTileKind::Bluetooth => unreachable!(),
                        };
                        tiles.push((rect, *kind));
                        hits.push(HitZone { rect, action });
                    }
                    let rows = quick_kinds.len().div_ceil(cols);
                    cy += rows as f32 * tile_h + rows.saturating_sub(1) as f32 * gap + px(9.0);
                }

                // Integrated Bento sound capsule
                if cfg.show_volume_slider {
                    let card_h = px(58.0);
                    let card = rect_f(pad, cy, w - 2.0 * pad, card_h);
                    volume_card = Some(card);
                    volume_pct_anchor = Some(POINT {
                        x: card.right - px(12.0) as i32,
                        y: card.top + px(8.0) as i32,
                    });
                    let row_y = cy + px(24.0);
                    let row_h = px(28.0);
                    let btn_s = px(26.0);
                    let inner_pad = px(10.0);
                    let mute_btn =
                        rect_f(card.left as f32 + inner_pad, row_y + px(1.0), btn_s, btn_s);
                    let output_btn = cfg.show_sound_output.then(|| {
                        rect_f(
                            card.right as f32 - inner_pad - btn_s,
                            row_y + px(1.0),
                            btn_s,
                            btn_s,
                        )
                    });
                    let track_left = mute_btn.right as f32 + px(8.0);
                    let track_right = output_btn
                        .map_or(card.right as f32 - inner_pad, |r| r.left as f32 - px(8.0));
                    let track_rect = rect_f(
                        track_left,
                        row_y,
                        (track_right - track_left).max(60.0),
                        row_h,
                    );
                    hits.push(HitZone {
                        rect: mute_btn,
                        action: ControlAction::ToggleMute,
                    });
                    if let Some(btn) = output_btn {
                        hits.push(HitZone {
                            rect: btn,
                            action: ControlAction::OpenSoundOutputPage,
                        });
                    }
                    volume_row = Some(VolumeWidgets {
                        mute_btn,
                        track_rect,
                        output_btn,
                    });
                    cy += card_h + pad;
                } else {
                    cy += px(2.0);
                }
            }
            ControlPage::SoundOutput => {
                let hdr_h = px(32.0);
                let back = rect_f(pad, cy, px(28.0), px(28.0));
                hits.push(HitZone {
                    rect: back,
                    action: ControlAction::BackToMain,
                });
                back_btn = Some(back);
                cy += hdr_h + px(8.0);

                let list_top = cy;
                let mut ly = list_top;
                let rows = audio_count.max(1);
                let rh = px(38.0);
                for i in 0..rows {
                    let rect = rect_f(pad, ly, w - 2.0 * pad, rh);
                    sub_rows.push((rect, ControlAction::SelectAudioOutput(i.to_string())));
                    ly += rh + px(6.0);
                }
                ly += px(6.0);
                mixer_header_pos = Some((pad + px(2.0), ly));
                ly += px(24.0);

                if session_ids.is_empty() {
                    let empty_h = px(40.0);
                    mixer_empty_rect = Some(rect_f(pad, ly, w - 2.0 * pad, empty_h));
                    ly += empty_h + px(6.0);
                } else {
                    let card_h = px(58.0);
                    let row_gap = px(6.0);
                    let inner_pad = px(10.0);
                    let mute_s = px(24.0);
                    for sid in session_ids {
                        let card_rect = rect_f(pad, ly, w - 2.0 * pad, card_h);
                        let top_bar_y = ly + px(7.0);
                        let pct_anchor = POINT {
                            x: card_rect.right - inner_pad as i32,
                            y: top_bar_y.round() as i32,
                        };
                        let slider_y = ly + px(27.0);
                        let slider_h = px(24.0);
                        let mute_btn =
                            rect_f(card_rect.left as f32 + inner_pad, slider_y, mute_s, mute_s);
                        let track_left = mute_btn.right as f32 + px(8.0);
                        let track_right = card_rect.right as f32 - inner_pad;
                        let track_rect = rect_f(
                            track_left,
                            slider_y,
                            (track_right - track_left).max(60.0),
                            slider_h,
                        );
                        mixer_rows.push(MixerRowLayout {
                            session_id: sid.clone(),
                            card_rect,
                            mute_btn,
                            track_rect,
                            pct_anchor,
                        });
                        ly += card_h + row_gap;
                    }
                }
                ly += px(4.0);

                let content_h = (ly - list_top).max(px(64.0));
                let max_popup_h =
                    anchor.max_height(px(BAR_GAP) as i32, px(SCREEN_MARGIN) as i32) as f32;
                let avail_list = (max_popup_h - list_top - pad).max(px(140.0));
                let viewport_h = content_h.min(avail_list).round();
                sound_scroll_max = (content_h - viewport_h).max(0.0);
                sound_viewport = Some(rect_f(0.0, list_top, w, viewport_h));
                cy = list_top + viewport_h + px(6.0);
            }
            ControlPage::Project => {
                let hdr_h = px(32.0);
                let back = rect_f(pad, cy, px(28.0), px(28.0));
                hits.push(HitZone {
                    rect: back,
                    action: ControlAction::BackToMain,
                });
                back_btn = Some(back);
                cy += hdr_h + px(8.0);

                let modes = [
                    ControlAction::SelectProjectMode(ProjectMode::Internal),
                    ControlAction::SelectProjectMode(ProjectMode::Clone),
                    ControlAction::SelectProjectMode(ProjectMode::Extend),
                    ControlAction::SelectProjectMode(ProjectMode::External),
                    ControlAction::OpenWirelessDisplay,
                ];
                let rh = px(38.0);
                for action in modes {
                    let rect = rect_f(pad, cy, w - 2.0 * pad, rh);
                    hits.push(HitZone {
                        rect,
                        action: action.clone(),
                    });
                    sub_rows.push((rect, action));
                    cy += rh + px(6.0);
                }
                cy += px(6.0);
            }
            ControlPage::Accessibility => {
                let hdr_h = px(32.0);
                let back = rect_f(pad, cy, px(28.0), px(28.0));
                hits.push(HitZone {
                    rect: back,
                    action: ControlAction::BackToMain,
                });
                back_btn = Some(back);
                cy += hdr_h + px(8.0);

                let actions = [
                    ControlAction::ToggleMagnifier,
                    ControlAction::ToggleNarrator,
                    ControlAction::ToggleColorFilters,
                    ControlAction::ToggleMonoAudio,
                    ControlAction::OpenHighContrast,
                    ControlAction::OpenMoreAccessibility,
                ];
                let rh = px(36.0);
                for action in actions {
                    let rect = rect_f(pad, cy, w - 2.0 * pad, rh);
                    hits.push(HitZone {
                        rect,
                        action: action.clone(),
                    });
                    sub_rows.push((rect, action));
                    cy += rh + px(6.0);
                }
                cy += px(6.0);
            }
        }

        let main_h = (cy - main_top).max(px(120.0));
        let main_card = rect_f(0.0, main_top, w, main_h);
        let total_h = main_top + main_h;

        let width_i = w.round() as i32;
        let height_i = total_h.round() as i32;
        let bounds = anchor.place(
            width_i,
            height_i,
            px(BAR_GAP) as i32,
            px(SCREEN_MARGIN) as i32,
        );

        Self {
            bounds,
            width: w,
            media_card,
            media_art,
            media_prev,
            media_play,
            media_next,
            main_card,
            header_rect,
            back_btn,
            tiles,
            volume_card,
            volume_pct_anchor,
            volume_row,
            sub_rows,
            mixer_header_pos,
            mixer_empty_rect,
            mixer_rows,
            sound_viewport,
            sound_scroll_max,
            settings_btn,
            hits,
        }
    }

    fn slider_pct_from_x(track: RECT, x: i32) -> u8 {
        let span = (track.right - track.left).max(1) as f32;
        let frac = ((x - track.left) as f32 / span).clamp(0.0, 1.0);
        (frac * 100.0).round() as u8
    }

    #[must_use]
    pub fn hit_volume(&self, point: POINT) -> Option<u8> {
        let vr = self.volume_row?;
        let r = vr.track_rect;
        let expanded = RECT {
            left: r.left - 4,
            right: r.right + 4,
            ..r
        };
        if !contains(expanded, point) {
            return None;
        }
        Some(Self::slider_pct_from_x(r, point.x))
    }

    fn sound_point(&self, point: POINT, scroll_offset: f32) -> Option<POINT> {
        let vp = self.sound_viewport?;
        if !contains(vp, point) {
            return None;
        }
        Some(POINT {
            x: point.x,
            y: point.y + scroll_offset.round() as i32,
        })
    }

    #[must_use]
    pub fn hit_app_volume(&self, point: POINT, scroll_offset: f32) -> Option<(String, u8)> {
        let spt = self.sound_point(point, scroll_offset)?;
        for row in &self.mixer_rows {
            let expanded = RECT {
                left: row.track_rect.left - 4,
                right: row.track_rect.right + 4,
                ..row.track_rect
            };
            if contains(expanded, spt) {
                return Some((
                    row.session_id.clone(),
                    Self::slider_pct_from_x(row.track_rect, spt.x),
                ));
            }
        }
        None
    }

    fn hit_active_drag(&self, drag: &ActiveSliderDrag, point: POINT) -> Option<SliderChange> {
        match drag {
            ActiveSliderDrag::Master => {
                let vr = self.volume_row?;
                Some(SliderChange::Master(Self::slider_pct_from_x(
                    vr.track_rect,
                    point.x,
                )))
            }
            ActiveSliderDrag::App(id) => {
                let row = self.mixer_rows.iter().find(|r| r.session_id == *id)?;
                Some(SliderChange::App(
                    id.clone(),
                    Self::slider_pct_from_x(row.track_rect, point.x),
                ))
            }
        }
    }

    #[cfg(test)]
    #[must_use]
    pub fn hit(&self, point: POINT, devices: &[cc::AudioOutputDevice]) -> Option<ControlAction> {
        self.hit_with_scroll(point, devices, 0.0)
    }

    #[must_use]
    pub fn hit_with_scroll(
        &self,
        point: POINT,
        devices: &[cc::AudioOutputDevice],
        scroll_offset: f32,
    ) -> Option<ControlAction> {
        if let Some(pct) = self.hit_volume(point) {
            return Some(ControlAction::SetVolume(pct));
        }
        if let Some((sid, pct)) = self.hit_app_volume(point, scroll_offset) {
            return Some(ControlAction::SetAppVolume(sid, pct));
        }
        if let Some(spt) = self.sound_point(point, scroll_offset) {
            for row in &self.mixer_rows {
                if contains(row.mute_btn, spt) {
                    return Some(ControlAction::ToggleAppMute(row.session_id.clone()));
                }
            }
            for (idx, (rect, action)) in self.sub_rows.iter().enumerate() {
                if contains(*rect, spt) {
                    if let ControlAction::SelectAudioOutput(_) = action {
                        return devices
                            .get(idx)
                            .map(|d| ControlAction::SelectAudioOutput(d.id.clone()));
                    }
                    return Some(action.clone());
                }
            }
        } else if self.sound_viewport.is_none() {
            for (idx, (rect, action)) in self.sub_rows.iter().enumerate() {
                if contains(*rect, point) {
                    return Some(action.clone());
                }
                let _ = idx;
            }
        }
        for zone in &self.hits {
            if contains(zone.rect, point) {
                return Some(zone.action.clone());
            }
        }
        None
    }
}

struct BuiltControlVisuals {
    root: ContainerVisual,
    page_content: ContainerVisual,
    live_volume: Option<LiveSliderVisuals>,
    sound_scroll: Option<ContainerVisual>,
    live_mixer: HashMap<String, LiveSliderVisuals>,
}

struct LiveSliderVisuals {
    fill_geom: CompositionRoundedRectangleGeometry,
    knob: SpriteVisual,
    pct_holder: ContainerVisual,
    mute_holder: ContainerVisual,
    track_left: f32,
    track_w: f32,
    track_h: f32,
    knob_y: f32,
    knob_s: f32,
    pct_anchor: POINT,
    mute_rect: RECT,
    ink: Ink,
    last_muted: bool,
    mute_glyph_on: char,
    unmute_glyph: char,
    mute_font_px: f32,
}

impl LiveSliderVisuals {
    fn update(&mut self, gfx: &Gfx, scale: f32, percent: u8, muted: bool) -> Result<()> {
        let frac = if muted {
            0.0
        } else {
            f32::from(percent.min(100)) / 100.0
        };
        let min_fill = self.track_h.min(self.track_w);
        let fill_w = (self.track_w * frac).max(min_fill).min(self.track_w);
        self.fill_geom.SetSize(Vector2::new(fill_w, self.track_h))?;
        let kx = (self.track_left + self.track_w * frac - self.knob_s * 0.5).clamp(
            self.track_left,
            self.track_left + self.track_w - self.knob_s,
        );
        self.knob.SetOffset(Vector3::new(kx, self.knob_y, 0.0))?;

        let pct_children = self.pct_holder.Children()?;
        pct_children.RemoveAll()?;
        let pct_text = if muted {
            "0%".to_string()
        } else {
            format!("{}%", percent.min(100))
        };
        let pb = gfx.text_brush_sized(&pct_text, scale, self.mute_font_px, true, self.ink)?;
        add_sprite(
            &gfx.compositor,
            &pct_children,
            &pb.brush,
            (
                self.pct_anchor.x as f32 - pb.width,
                self.pct_anchor.y as f32,
            ),
            (pb.width, pb.height),
            0.84,
        )?;

        let is_muted = muted || percent == 0;
        if self.last_muted != is_muted {
            self.last_muted = is_muted;
            let mute_children = self.mute_holder.Children()?;
            mute_children.RemoveAll()?;
            let glyph = if is_muted {
                self.mute_glyph_on
            } else {
                self.unmute_glyph
            };
            let mg = gfx.glyph_brush(&[(glyph, 0.88)], scale, self.ink)?;
            let mw = (self.mute_rect.right - self.mute_rect.left) as f32;
            let mh = (self.mute_rect.bottom - self.mute_rect.top) as f32;
            add_sprite(
                &gfx.compositor,
                &mute_children,
                &mg.brush,
                (
                    self.mute_rect.left as f32 + (mw - mg.width) * 0.5,
                    self.mute_rect.top as f32 + (mh - mg.height) * 0.5,
                ),
                (mg.width, mg.height),
                0.92,
            )?;
        }
        Ok(())
    }
}

pub struct ControlCenter {
    hwnd: HWND,
    target: DesktopWindowTarget,
    pub anchor: PopupAnchor,
    pub scale: f32,
    pub look: Look,
    pub cfg: ControlCenterDetailedConfig,
    pub page: ControlPage,
    pub media: Option<MediaCardInfo>,
    pub wifi_on: bool,
    pub bluetooth_on: bool,
    pub volume_percent: u8,
    pub volume_muted: bool,
    pub battery_text: Option<String>,
    pub snapshot: QuickSettingsSnapshot,
    session_icons: HashMap<String, Arc<IconImage>>,
    pub project_mode: Option<ProjectMode>,
    pressed: Option<ControlAction>,
    active_slider_drag: Option<ActiveSliderDrag>,
    sound_scroll: f32,
    sound_scroll_visual: Option<ContainerVisual>,
    layout: ControlLayout,
    pending_anim: Option<PendingAnimation>,
    live_volume: Option<LiveSliderVisuals>,
    live_mixer: HashMap<String, LiveSliderVisuals>,
}

impl ControlCenter {
    #[expect(
        clippy::too_many_arguments,
        reason = "Opening Control Center on a target page preserves existing open() compatibility cleanly"
    )]
    pub fn open_on_page(
        gfx: &Gfx,
        anchor: PopupAnchor,
        scale: f32,
        look: Look,
        cfg: ControlCenterDetailedConfig,
        initial_page: ControlPage,
        media: Option<MediaCardInfo>,
        wifi_on: bool,
        bluetooth_on: bool,
        volume_percent: u8,
        volume_muted: bool,
        battery_text: Option<String>,
    ) -> Result<Self> {
        let initial_wifi = LAST_WIFI_AVAILABLE.load(std::sync::atomic::Ordering::Relaxed);
        let initial_bt = LAST_BT_AVAILABLE.load(std::sync::atomic::Ordering::Relaxed);
        let layout = ControlLayout::compute_with_sessions(
            anchor,
            scale,
            &cfg,
            initial_page,
            media.is_some(),
            0,
            &[],
            initial_wifi,
            initial_bt,
        );
        let hwnd = create_cc_window(layout.bounds)?;
        let target = unsafe {
            let enable = BOOL::from(true);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                (&raw const enable).cast(),
                size_of::<BOOL>() as u32,
            );
            gfx.compositor
                .cast::<ICompositorDesktopInterop>()?
                .CreateDesktopWindowTarget(hwnd, true)?
        };
        let mut center = Self {
            hwnd,
            target,
            anchor,
            scale,
            look,
            cfg,
            page: initial_page,
            media,
            wifi_on,
            bluetooth_on,
            volume_percent,
            volume_muted,
            battery_text,
            snapshot: QuickSettingsSnapshot {
                wifi_available: initial_wifi,
                bluetooth_available: initial_bt,
                ..QuickSettingsSnapshot::default()
            },
            session_icons: HashMap::new(),
            project_mode: None,
            pressed: None,
            active_slider_drag: None,
            sound_scroll: 0.0,
            sound_scroll_visual: None,
            layout,
            pending_anim: Some(PendingAnimation::Open),
            live_volume: None,
            live_mixer: HashMap::new(),
        };
        center.rebuild(gfx)?;
        center.show();
        spawn_snapshot_read(hwnd);
        Ok(center)
    }

    pub fn page(&self) -> ControlPage {
        self.page
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    fn show(&self) {
        launcher::allow_foreground();
        // SAFETY: Shows Control Center without idle SetCapture so Dock remains directly clickable.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetForegroundWindow(self.hwnd);
            if GetForegroundWindow() == self.hwnd {
                let _ = SetFocus(Some(self.hwnd));
            }
        }
    }

    pub fn refresh_backdrops(&self, gfx: &Gfx) -> Result<()> {
        gfx.refresh_backdrops(&self.target.Root()?.cast()?)?;
        Ok(())
    }

    pub(crate) fn set_snapshot(&mut self, gfx: &Gfx, payload: SnapshotPayload) -> Result<()> {
        LAST_WIFI_AVAILABLE.store(
            payload.snap.wifi_available,
            std::sync::atomic::Ordering::Relaxed,
        );
        LAST_BT_AVAILABLE.store(
            payload.snap.bluetooth_available,
            std::sync::atomic::Ordering::Relaxed,
        );
        self.snapshot = payload.snap;
        for (id, icon) in payload.session_icons {
            self.session_icons.insert(id, icon);
        }
        self.rebuild(gfx)
    }

    pub fn set_volume_state(&mut self, gfx: &Gfx, percent: u8, muted: bool) -> Result<()> {
        if self.volume_percent == percent && self.volume_muted == muted {
            return Ok(());
        }
        self.volume_percent = percent;
        self.volume_muted = muted;
        if let Some(live) = &mut self.live_volume {
            live.update(gfx, self.scale, percent, muted)?;
            return Ok(());
        }
        self.rebuild(gfx)
    }

    pub fn set_app_volume_state(&mut self, gfx: &Gfx, session_id: &str, percent: u8) -> Result<()> {
        let clamped = percent.min(100);
        let mut muted = false;
        if let Some(sess) = self
            .snapshot
            .audio_sessions
            .iter_mut()
            .find(|s| s.id == session_id)
        {
            if sess.volume_percent == clamped && !sess.muted {
                return Ok(());
            }
            sess.volume_percent = clamped;
            sess.muted = false;
            muted = false;
        }
        if let Some(live) = self.live_mixer.get_mut(session_id) {
            live.update(gfx, self.scale, clamped, muted)?;
            return Ok(());
        }
        self.rebuild(gfx)
    }

    pub fn toggle_app_mute_state(&mut self, gfx: &Gfx, session_id: &str) -> Result<Option<bool>> {
        let Some(sess) = self
            .snapshot
            .audio_sessions
            .iter_mut()
            .find(|s| s.id == session_id)
        else {
            return Ok(None);
        };
        sess.muted = !sess.muted;
        let next_muted = sess.muted;
        let pct = sess.volume_percent;
        if let Some(live) = self.live_mixer.get_mut(session_id) {
            live.update(gfx, self.scale, pct, next_muted)?;
            return Ok(Some(next_muted));
        }
        self.rebuild(gfx)?;
        Ok(Some(next_muted))
    }

    pub fn scroll_sound_output(&mut self, delta: i16) -> Result<()> {
        if self.page != ControlPage::SoundOutput
            || self.layout.sound_scroll_max <= 0.0
            || delta == 0
        {
            return Ok(());
        }
        let step = -f32::from(delta) / 120.0 * 38.0 * self.scale;
        let next = (self.sound_scroll + step).clamp(0.0, self.layout.sound_scroll_max);
        if (next - self.sound_scroll).abs() < 0.5 {
            return Ok(());
        }
        self.sound_scroll = next;
        if let Some(visual) = &self.sound_scroll_visual {
            visual.SetOffset(Vector3::new(0.0, -self.sound_scroll.round(), 0.0))?;
        }
        self.register_cursors();
        Ok(())
    }

    pub fn set_page(&mut self, gfx: &Gfx, page: ControlPage) -> Result<()> {
        if self.page != page {
            self.pending_anim = Some(if page == ControlPage::Main {
                PendingAnimation::SlideBack
            } else {
                PendingAnimation::SlideForward
            });
            self.page = page;
            self.sound_scroll = 0.0;
            self.active_slider_drag = None;
            self.rebuild(gfx)?;
            spawn_snapshot_read(self.hwnd);
        }
        Ok(())
    }

    pub fn rebuild(&mut self, gfx: &Gfx) -> Result<()> {
        let session_ids: Vec<String> = self
            .snapshot
            .audio_sessions
            .iter()
            .map(|s| s.id.clone())
            .collect();
        let next = ControlLayout::compute_with_sessions(
            self.anchor,
            self.scale,
            &self.cfg,
            self.page,
            self.media.is_some(),
            self.snapshot.audio_outputs.len(),
            &session_ids,
            self.snapshot.wifi_available,
            self.snapshot.bluetooth_available,
        );
        self.sound_scroll = self.sound_scroll.clamp(0.0, next.sound_scroll_max);
        if self.layout.bounds != next.bounds {
            let b = next.bounds;
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    b.left,
                    b.top,
                    b.right - b.left,
                    b.bottom - b.top,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
        self.layout = next;
        let built = self.build_visuals(gfx)?;
        self.live_volume = built.live_volume;
        self.sound_scroll_visual = built.sound_scroll;
        self.live_mixer = built.live_mixer;
        self.target.SetRoot(&built.root)?;
        self.register_cursors();
        if let Some(anim) = self.pending_anim.take()
            && system::animations_enabled()
        {
            let target = match anim {
                PendingAnimation::Open => &built.root,
                PendingAnimation::SlideForward | PendingAnimation::SlideBack => &built.page_content,
            };
            let _ = animate_surface(gfx, target, self.scale, self.anchor, anim);
        }
        Ok(())
    }

    fn register_cursors(&self) {
        let mut zones = Vec::new();
        for z in &self.layout.hits {
            zones.push((z.rect, HoverCursor::Hand));
        }
        if let Some(vr) = self.layout.volume_row {
            zones.push((vr.track_rect, HoverCursor::Hand));
            zones.push((vr.mute_btn, HoverCursor::Hand));
            if let Some(out) = vr.output_btn {
                zones.push((out, HoverCursor::Hand));
            }
        }
        if let Some(r) = self.layout.back_btn {
            zones.push((r, HoverCursor::Hand));
        }
        if let Some(r) = self.layout.settings_btn {
            zones.push((r, HoverCursor::Hand));
        }
        if let Some(r) = self.layout.media_prev {
            zones.push((r, HoverCursor::Hand));
        }
        if let Some(r) = self.layout.media_play {
            zones.push((r, HoverCursor::Hand));
        }
        if let Some(r) = self.layout.media_next {
            zones.push((r, HoverCursor::Hand));
        }
        for &(r, _) in &self.layout.tiles {
            zones.push((r, HoverCursor::Hand));
        }
        let dy = -(self.sound_scroll.round() as i32);
        if let Some(vp) = self.layout.sound_viewport {
            for &(r, _) in &self.layout.sub_rows {
                let shifted = RECT {
                    left: r.left,
                    top: r.top + dy,
                    right: r.right,
                    bottom: r.bottom + dy,
                };
                if let Some(clipped) = crate::cursor::clip_to(shifted, vp) {
                    zones.push((clipped, HoverCursor::Hand));
                }
            }
            for row in &self.layout.mixer_rows {
                for r in [row.mute_btn, row.track_rect] {
                    let shifted = RECT {
                        left: r.left,
                        top: r.top + dy,
                        right: r.right,
                        bottom: r.bottom + dy,
                    };
                    if let Some(clipped) = crate::cursor::clip_to(shifted, vp) {
                        zones.push((clipped, HoverCursor::Hand));
                    }
                }
            }
        } else {
            for &(r, _) in &self.layout.sub_rows {
                zones.push((r, HoverCursor::Hand));
            }
        }
        set_zones(self.hwnd, zones);
    }

    pub fn handle_press(&mut self, point: POINT) -> Option<SliderChange> {
        if let Some(pct) = self.layout.hit_volume(point) {
            self.active_slider_drag = Some(ActiveSliderDrag::Master);
            return Some(SliderChange::Master(pct));
        }
        if let Some((sid, pct)) = self.layout.hit_app_volume(point, self.sound_scroll) {
            self.active_slider_drag = Some(ActiveSliderDrag::App(sid.clone()));
            return Some(SliderChange::App(sid, pct));
        }
        self.active_slider_drag = None;
        self.pressed =
            self.layout
                .hit_with_scroll(point, &self.snapshot.audio_outputs, self.sound_scroll);
        None
    }

    pub fn handle_move(&self, point: POINT) -> Option<SliderChange> {
        let drag = self.active_slider_drag.as_ref()?;
        self.layout.hit_active_drag(drag, point)
    }

    pub fn handle_release(&mut self, point: POINT) -> Option<ControlAction> {
        if self.active_slider_drag.take().is_some() {
            return None;
        }
        let pressed = self.pressed.take()?;
        let current =
            self.layout
                .hit_with_scroll(point, &self.snapshot.audio_outputs, self.sound_scroll)?;
        (current == pressed).then_some(pressed)
    }

    pub fn refresh_async(&self) {
        spawn_snapshot_read(self.hwnd);
    }

    fn build_visuals(&self, gfx: &Gfx) -> Result<BuiltControlVisuals> {
        let c = &gfx.compositor;
        let root = c.CreateContainerVisual()?;
        let layers = root.Children()?;
        let theme = Theme::new(self.look);
        let ink = if theme.light { Ink::Dark } else { Ink::Light };
        let px = |v: f32| (v * self.scale).round();
        let t = strings::text();
        let accent = accent_color().unwrap_or(if theme.light {
            [0, 103, 192]
        } else {
            [96, 205, 255]
        });
        let accent_solid = rgba(accent[0], accent[1], accent[2], 242);
        let accent_soft = rgba(
            accent[0],
            accent[1],
            accent[2],
            if theme.light { 38 } else { 58 },
        );
        let accent_border = rgba(accent[0], accent[1], accent[2], 145);
        let accent_ink = if is_dark_rgb(accent) {
            Ink::Light
        } else {
            Ink::Dark
        };
        let bento_fill = if theme.light {
            rgba(255, 255, 255, 118)
        } else {
            rgba(255, 255, 255, 19)
        };
        let bento_pill = if theme.light {
            rgba(18, 22, 28, 16)
        } else {
            rgba(255, 255, 255, 26)
        };
        let border_subtle = if theme.light {
            rgba(0, 0, 0, 22)
        } else {
            rgba(255, 255, 255, 26)
        };
        let card_outline = if theme.light {
            rgba(0, 0, 0, 28)
        } else {
            rgba(255, 255, 255, 34)
        };
        let track_bg = if theme.light {
            rgba(0, 0, 0, 28)
        } else {
            rgba(255, 255, 255, 34)
        };
        let radius = px(self.cfg.corner_radius_px);
        let mut live_volume = None;
        let mut sound_scroll = None;
        let mut live_mixer = HashMap::new();

        // 1. Separated frosted Now Playing banner
        if let (Some(mc), Some(media)) = (self.layout.media_card, &self.media) {
            let mw = (mc.right - mc.left) as f32;
            let mh = (mc.bottom - mc.top) as f32;
            let panel = theme.panel(gfx, Vector2::new(mw, mh), radius, self.scale)?;
            panel.SetOffset(Vector3::new(mc.left as f32, mc.top as f32, 0.0))?;
            layers.InsertAtTop(&panel)?;
            draw_rounded_shape(c, &layers, mc, radius, rgba(0, 0, 0, 0), Some(card_outline))?;

            let pad = px(12.0);
            let art_rect = self.layout.media_art.unwrap_or_else(|| {
                rect_f(
                    mc.left as f32 + pad,
                    mc.top as f32 + pad,
                    px(56.0),
                    px(56.0),
                )
            });
            let art_x = art_rect.left as f32;
            let art_y = art_rect.top as f32;
            let art_s = (art_rect.right - art_rect.left) as f32;
            if let Some(art) = &media.art {
                let art_holder = c.CreateContainerVisual()?;
                art_holder.SetSize(Vector2::new(art_s, art_s))?;
                art_holder.SetOffset(Vector3::new(art_x, art_y, 0.0))?;
                let clip_geom = c.CreateRoundedRectangleGeometry()?;
                clip_geom.SetSize(Vector2::new(art_s, art_s))?;
                clip_geom.SetCornerRadius(Vector2::new(px(12.0), px(12.0)))?;
                art_holder.SetClip(&c.CreateGeometricClipWithGeometry(&clip_geom)?)?;
                let brush = gfx.icon_brush(art, art_s as u32)?;
                add_sprite(
                    c,
                    &art_holder.Children()?,
                    &brush,
                    (0.0, 0.0),
                    (art_s, art_s),
                    0.98,
                )?;
                layers.InsertAtTop(&art_holder)?;
                draw_rounded_shape(
                    c,
                    &layers,
                    art_rect,
                    px(12.0),
                    rgba(0, 0, 0, 0),
                    Some(border_subtle),
                )?;
            } else {
                draw_rounded_shape(
                    c,
                    &layers,
                    art_rect,
                    px(12.0),
                    accent_soft,
                    Some(accent_border),
                )?;
                let note = gfx.glyph_brush(&[('\u{E8D6}', 0.85)], self.scale, ink)?;
                add_sprite(
                    c,
                    &layers,
                    &note.brush,
                    (
                        art_x + (art_s - note.width) * 0.5,
                        art_y + (art_s - note.height) * 0.5,
                    ),
                    (note.width, note.height),
                    0.9,
                )?;
            }

            let text_left = art_x + art_s + px(11.0);
            let full_text_w = (mc.right as f32 - pad - text_left).max(72.0);
            let tb =
                gfx.text_brush_fitted(&media.title, self.scale, 12.6, true, ink, full_text_w)?;
            add_sprite(
                c,
                &layers,
                &tb.brush,
                (text_left, mc.top as f32 + px(12.0)),
                (tb.width, tb.height),
                0.98,
            )?;
            let ab =
                gfx.text_brush_fitted(&media.artist, self.scale, 11.0, false, ink, full_text_w)?;
            add_sprite(
                c,
                &layers,
                &ab.brush,
                (text_left, mc.top as f32 + px(29.0)),
                (ab.width, ab.height),
                0.70,
            )?;

            let source_right = self
                .layout
                .media_prev
                .map_or(mc.right as f32 - pad, |r| r.left as f32 - px(8.0));
            let source_w = (source_right - text_left).max(40.0);
            let sb =
                gfx.text_brush_fitted(&media.source_name, self.scale, 10.2, true, ink, source_w)?;
            let src_y = self
                .layout
                .media_play
                .map_or(mc.bottom as f32 - px(24.0), |r| {
                    r.top as f32 + ((r.bottom - r.top) as f32 - sb.height) * 0.5
                });
            add_sprite(
                c,
                &layers,
                &sb.brush,
                (text_left, src_y),
                (sb.width, sb.height),
                0.56,
            )?;

            let controls = [
                (self.layout.media_prev, '\u{E892}', false),
                (
                    self.layout.media_play,
                    if media.playing {
                        '\u{E769}'
                    } else {
                        '\u{E768}'
                    },
                    true,
                ),
                (self.layout.media_next, '\u{E893}', false),
            ];
            for (rect_opt, glyph, primary) in controls {
                if let Some(r) = rect_opt {
                    let rw = (r.right - r.left) as f32;
                    let rh = (r.bottom - r.top) as f32;
                    draw_rounded_shape(
                        c,
                        &layers,
                        r,
                        rw * 0.5,
                        if primary { accent_solid } else { bento_pill },
                        Some(if primary {
                            accent_border
                        } else {
                            border_subtle
                        }),
                    )?;
                    let gb = gfx.glyph_brush(
                        &[(glyph, if primary { 0.85 } else { 0.78 })],
                        self.scale,
                        if primary { accent_ink } else { ink },
                    )?;
                    add_sprite(
                        c,
                        &layers,
                        &gb.brush,
                        (
                            r.left as f32 + (rw - gb.width) * 0.5,
                            r.top as f32 + (rh - gb.height) * 0.5,
                        ),
                        (gb.width, gb.height),
                        0.96,
                    )?;
                }
            }
        }

        // 2. Main Control Center glass card + animated content layer
        let main = self.layout.main_card;
        let mw = (main.right - main.left) as f32;
        let mh = (main.bottom - main.top) as f32;
        let main_glass = theme.panel(gfx, Vector2::new(mw, mh), radius, self.scale)?;
        main_glass.SetOffset(Vector3::new(main.left as f32, main.top as f32, 0.0))?;
        layers.InsertAtTop(&main_glass)?;
        draw_rounded_shape(
            c,
            &layers,
            main,
            radius,
            rgba(0, 0, 0, 0),
            Some(card_outline),
        )?;

        let page_holder = c.CreateContainerVisual()?;
        page_holder.SetSize(Vector2::new(mw, mh))?;
        page_holder.SetOffset(Vector3::new(main.left as f32, main.top as f32, 0.0))?;
        let clip_geom = c.CreateRoundedRectangleGeometry()?;
        clip_geom.SetSize(Vector2::new(mw, mh))?;
        clip_geom.SetCornerRadius(Vector2::new(radius, radius))?;
        page_holder.SetClip(&c.CreateGeometricClipWithGeometry(&clip_geom)?)?;
        let page_layers = page_holder.Children()?;
        layers.InsertAtTop(&page_holder)?;

        let shift_x = -(main.left as f32);
        let shift_y = -(main.top as f32);
        let shift_rect = |r: RECT| RECT {
            left: r.left + shift_x as i32,
            top: r.top + shift_y as i32,
            right: r.right + shift_x as i32,
            bottom: r.bottom + shift_y as i32,
        };

        let pad = px(12.0);
        match self.page {
            ControlPage::Main => {
                // Header status strip + sleek circular Settings pill
                if let Some(hdr) = self.layout.header_rect {
                    let h = shift_rect(hdr);
                    let hh = (h.bottom - h.top) as f32;
                    let mut label_x = h.left as f32 + px(2.0);
                    if self.battery_text.is_some() {
                        let bat_g = gfx.glyph_brush(&[('\u{E83F}', 0.80)], self.scale, ink)?;
                        add_sprite(
                            c,
                            &page_layers,
                            &bat_g.brush,
                            (label_x, h.top as f32 + (hh - bat_g.height) * 0.5),
                            (bat_g.width, bat_g.height),
                            0.74,
                        )?;
                        label_x += bat_g.width + px(6.0);
                    }
                    let info = self.battery_text.as_deref().unwrap_or(t.cc_title);
                    let gear_left = self
                        .layout
                        .settings_btn
                        .map_or(h.right as f32, |g| shift_rect(g).left as f32 - px(8.0));
                    let ib = gfx.text_brush_fitted(
                        info,
                        self.scale,
                        11.6,
                        true,
                        ink,
                        (gear_left - label_x).max(48.0),
                    )?;
                    add_sprite(
                        c,
                        &page_layers,
                        &ib.brush,
                        (label_x, h.top as f32 + (hh - ib.height) * 0.5),
                        (ib.width, ib.height),
                        0.84,
                    )?;
                }
                if let Some(gear) = self.layout.settings_btn {
                    let g = shift_rect(gear);
                    let gw = (g.right - g.left) as f32;
                    let gh = (g.bottom - g.top) as f32;
                    draw_rounded_shape(
                        c,
                        &page_layers,
                        g,
                        gw * 0.5,
                        bento_fill,
                        Some(border_subtle),
                    )?;
                    let gg = gfx.glyph_brush(&[('\u{E713}', 0.80)], self.scale, ink)?;
                    add_sprite(
                        c,
                        &page_layers,
                        &gg.brush,
                        (
                            g.left as f32 + (gw - gg.width) * 0.5,
                            g.top as f32 + (gh - gg.height) * 0.5,
                        ),
                        (gg.width, gg.height),
                        0.88,
                    )?;
                }

                // Bento tiles
                for (raw_rect, kind) in &self.layout.tiles {
                    let rect = shift_rect(*raw_rect);
                    let (icon, label, active, has_sub, is_hero) = match kind {
                        QuickTileKind::Wifi => ('\u{E701}', t.cc_wifi, self.wifi_on, false, true),
                        QuickTileKind::Bluetooth => {
                            ('\u{E702}', t.cc_bluetooth, self.bluetooth_on, false, true)
                        }
                        QuickTileKind::NightLight => (
                            '\u{E708}',
                            t.cc_night_light,
                            self.snapshot.night_light_on,
                            false,
                            false,
                        ),
                        QuickTileKind::EnergySaver => (
                            '\u{EC48}',
                            t.cc_energy_saver,
                            self.snapshot.energy_saver_on,
                            false,
                            false,
                        ),
                        QuickTileKind::LiveCaptions => (
                            '\u{E7F1}',
                            t.cc_live_captions,
                            self.snapshot.live_captions_on,
                            false,
                            false,
                        ),
                        QuickTileKind::NearbySharing => (
                            '\u{E72D}',
                            t.cc_nearby_sharing,
                            self.snapshot.nearby_sharing_on,
                            false,
                            false,
                        ),
                        QuickTileKind::Project => (
                            '\u{EC15}',
                            t.cc_project,
                            self.project_mode.is_some(),
                            true,
                            false,
                        ),
                        QuickTileKind::Accessibility => (
                            '\u{E776}',
                            t.cc_accessibility,
                            self.snapshot.magnifier_on
                                || self.snapshot.narrator_on
                                || self.snapshot.color_filters_on
                                || self.snapshot.high_contrast_on,
                            true,
                            false,
                        ),
                    };
                    let tile_r = px(if is_hero { 13.0 } else { 11.5 });
                    draw_rounded_shape(
                        c,
                        &page_layers,
                        rect,
                        tile_r,
                        if active { accent_soft } else { bento_fill },
                        Some(if active { accent_border } else { border_subtle }),
                    )?;
                    let rw = (rect.right - rect.left) as f32;
                    let rh = (rect.bottom - rect.top) as f32;
                    let badge_s = px(if is_hero { 30.0 } else { 26.0 });
                    let badge_x = rect.left as f32 + px(8.0);
                    let badge_y = rect.top as f32 + (rh - badge_s) * 0.5;
                    let badge_rect = rect_f(badge_x, badge_y, badge_s, badge_s);
                    draw_rounded_shape(
                        c,
                        &page_layers,
                        badge_rect,
                        badge_s * 0.5,
                        if active { accent_solid } else { bento_pill },
                        None,
                    )?;
                    let icon_ink = if active { accent_ink } else { ink };
                    let ib = gfx.glyph_brush(
                        &[(icon, if is_hero { 0.88 } else { 0.78 })],
                        self.scale,
                        icon_ink,
                    )?;
                    add_sprite(
                        c,
                        &page_layers,
                        &ib.brush,
                        (
                            badge_x + (badge_s - ib.width) * 0.5,
                            badge_y + (badge_s - ib.height) * 0.5,
                        ),
                        (ib.width, ib.height),
                        0.96,
                    )?;

                    let mut text_right = rect.right as f32 - px(8.0);
                    if has_sub {
                        let chev = gfx.glyph_brush(&[('\u{E76C}', 0.62)], self.scale, ink)?;
                        let cx = rect.right as f32 - chev.width - px(9.0);
                        add_sprite(
                            c,
                            &page_layers,
                            &chev.brush,
                            (cx, rect.top as f32 + (rh - chev.height) * 0.5),
                            (chev.width, chev.height),
                            0.64,
                        )?;
                        text_right = cx - px(4.0);
                    } else if is_hero {
                        let dot_s = px(6.0);
                        let dx = rect.right as f32 - px(10.0) - dot_s;
                        let dy = rect.top as f32 + (rh - dot_s) * 0.5;
                        draw_rounded_shape(
                            c,
                            &page_layers,
                            rect_f(dx, dy, dot_s, dot_s),
                            dot_s * 0.5,
                            if active { accent_solid } else { border_subtle },
                            None,
                        )?;
                        text_right = dx - px(6.0);
                    }

                    let text_left = badge_x + badge_s + px(8.0);
                    let max_tw = (text_right - text_left).max(20.0);
                    let lb = gfx.text_brush_fitted(
                        label,
                        self.scale,
                        if is_hero { 11.8 } else { 11.2 },
                        active || is_hero,
                        ink,
                        max_tw,
                    )?;
                    add_sprite(
                        c,
                        &page_layers,
                        &lb.brush,
                        (text_left, rect.top as f32 + (rh - lb.height) * 0.5),
                        (lb.width, lb.height),
                        if active { 0.98 } else { 0.88 },
                    )?;
                    let _ = rw;
                }

                // Integrated Bento sound capsule
                if let (Some(vc_raw), Some(vr_raw)) =
                    (self.layout.volume_card, self.layout.volume_row)
                {
                    let vc = shift_rect(vc_raw);
                    draw_rounded_shape(
                        c,
                        &page_layers,
                        vc,
                        px(13.0),
                        bento_fill,
                        Some(border_subtle),
                    )?;

                    let title_b = gfx.text_brush_fitted(
                        t.cc_sound_output,
                        self.scale,
                        10.8,
                        true,
                        ink,
                        (vc.right - vc.left) as f32 - px(58.0),
                    )?;
                    add_sprite(
                        c,
                        &page_layers,
                        &title_b.brush,
                        (vc.left as f32 + px(11.0), vc.top as f32 + px(7.0)),
                        (title_b.width, title_b.height),
                        0.72,
                    )?;

                    let pct_anchor = self
                        .layout
                        .volume_pct_anchor
                        .map(|p| POINT {
                            x: p.x + shift_x as i32,
                            y: p.y + shift_y as i32,
                        })
                        .unwrap_or(POINT {
                            x: vc.right - px(12.0) as i32,
                            y: vc.top + px(7.0) as i32,
                        });
                    let pct_holder = c.CreateContainerVisual()?;
                    let pct_children = pct_holder.Children()?;
                    page_layers.InsertAtTop(&pct_holder)?;
                    let pct_text = if self.volume_muted {
                        "0%".to_string()
                    } else {
                        format!("{}%", self.volume_percent.min(100))
                    };
                    let pb = gfx.text_brush_sized(&pct_text, self.scale, 11.0, true, ink)?;
                    add_sprite(
                        c,
                        &pct_children,
                        &pb.brush,
                        (pct_anchor.x as f32 - pb.width, pct_anchor.y as f32),
                        (pb.width, pb.height),
                        0.84,
                    )?;

                    let mute_rect = shift_rect(vr_raw.mute_btn);
                    draw_rounded_shape(
                        c,
                        &page_layers,
                        mute_rect,
                        (mute_rect.right - mute_rect.left) as f32 * 0.5,
                        bento_pill,
                        None,
                    )?;
                    let mute_holder = c.CreateContainerVisual()?;
                    page_layers.InsertAtTop(&mute_holder)?;
                    let is_muted = self.volume_muted || self.volume_percent == 0;
                    let mute_glyph = if is_muted { '\u{E74F}' } else { '\u{E995}' };
                    let mg = gfx.glyph_brush(&[(mute_glyph, 0.88)], self.scale, ink)?;
                    let mw_btn = (mute_rect.right - mute_rect.left) as f32;
                    let mh_btn = (mute_rect.bottom - mute_rect.top) as f32;
                    add_sprite(
                        c,
                        &mute_holder.Children()?,
                        &mg.brush,
                        (
                            mute_rect.left as f32 + (mw_btn - mg.width) * 0.5,
                            mute_rect.top as f32 + (mh_btn - mg.height) * 0.5,
                        ),
                        (mg.width, mg.height),
                        0.92,
                    )?;

                    let tr = shift_rect(vr_raw.track_rect);
                    let tw = (tr.right - tr.left) as f32;
                    let th = px(10.0);
                    let ty = tr.top as f32 + ((tr.bottom - tr.top) as f32 - th) * 0.5;
                    draw_rounded_shape(
                        c,
                        &page_layers,
                        rect_f(tr.left as f32, ty, tw, th),
                        th * 0.5,
                        track_bg,
                        Some(border_subtle),
                    )?;

                    let frac = if self.volume_muted {
                        0.0
                    } else {
                        f32::from(self.volume_percent.min(100)) / 100.0
                    };
                    let fill_w = (tw * frac).max(th.min(tw)).min(tw);
                    let fill_geom = draw_rounded_shape(
                        c,
                        &page_layers,
                        rect_f(tr.left as f32, ty, fill_w, th),
                        th * 0.5,
                        accent_solid,
                        None,
                    )?;

                    let knob_s = px(15.0);
                    let kx = (tr.left as f32 + tw * frac - knob_s * 0.5)
                        .clamp(tr.left as f32, tr.right as f32 - knob_s);
                    let ky = tr.top as f32 + ((tr.bottom - tr.top) as f32 - knob_s) * 0.5;
                    let knob = add_knob_visual(
                        c,
                        &page_layers,
                        kx,
                        ky,
                        knob_s,
                        rgba(255, 255, 255, 250),
                        rgba(0, 0, 0, 36),
                    )?;

                    if let Some(out_raw) = vr_raw.output_btn {
                        let out = shift_rect(out_raw);
                        draw_rounded_shape(
                            c,
                            &page_layers,
                            out,
                            (out.right - out.left) as f32 * 0.5,
                            bento_pill,
                            Some(border_subtle),
                        )?;
                        let og = gfx.glyph_brush(&[('\u{E7F5}', 0.80)], self.scale, ink)?;
                        let ow = (out.right - out.left) as f32;
                        let oh = (out.bottom - out.top) as f32;
                        add_sprite(
                            c,
                            &page_layers,
                            &og.brush,
                            (
                                out.left as f32 + (ow - og.width) * 0.5,
                                out.top as f32 + (oh - og.height) * 0.5,
                            ),
                            (og.width, og.height),
                            0.90,
                        )?;
                    }

                    live_volume = Some(LiveSliderVisuals {
                        fill_geom,
                        knob,
                        pct_holder,
                        mute_holder,
                        track_left: tr.left as f32,
                        track_w: tw,
                        track_h: th,
                        knob_y: ky,
                        knob_s,
                        pct_anchor,
                        mute_rect,
                        ink,
                        last_muted: is_muted,
                        mute_glyph_on: '\u{E74F}',
                        unmute_glyph: '\u{E995}',
                        mute_font_px: 11.0,
                    });
                }
            }
            ControlPage::SoundOutput | ControlPage::Project | ControlPage::Accessibility => {
                if let Some(back_raw) = self.layout.back_btn {
                    let back = shift_rect(back_raw);
                    let bw = (back.right - back.left) as f32;
                    let bh = (back.bottom - back.top) as f32;
                    draw_rounded_shape(
                        c,
                        &page_layers,
                        back,
                        bw * 0.5,
                        bento_pill,
                        Some(border_subtle),
                    )?;
                    let bg = gfx.glyph_brush(&[('\u{E72B}', 0.82)], self.scale, ink)?;
                    add_sprite(
                        c,
                        &page_layers,
                        &bg.brush,
                        (
                            back.left as f32 + (bw - bg.width) * 0.5,
                            back.top as f32 + (bh - bg.height) * 0.5,
                        ),
                        (bg.width, bg.height),
                        0.92,
                    )?;
                    let title = match self.page {
                        ControlPage::SoundOutput => t.cc_sound_output,
                        ControlPage::Project => t.cc_project,
                        ControlPage::Accessibility => t.cc_accessibility,
                        ControlPage::Main => "",
                    };
                    let tb = gfx.text_brush_fitted(
                        title,
                        self.scale,
                        13.0,
                        true,
                        ink,
                        (self.layout.width - (back.right as f32 + px(24.0))).max(80.0),
                    )?;
                    add_sprite(
                        c,
                        &page_layers,
                        &tb.brush,
                        (
                            back.right as f32 + px(10.0),
                            back.top as f32 + (bh - tb.height) * 0.5,
                        ),
                        (tb.width, tb.height),
                        0.96,
                    )?;
                    draw_rounded_shape(
                        c,
                        &page_layers,
                        rect_f(pad, back.bottom as f32 + px(5.0), mw - 2.0 * pad, 1.0),
                        0.5,
                        border_subtle,
                        None,
                    )?;
                }

                let render_sub_row = |target_layers: &VisualCollection,
                                      rect: RECT,
                                      idx: usize,
                                      action: &ControlAction|
                 -> Result<()> {
                    let (label, active, glyph) = match action {
                        ControlAction::SelectAudioOutput(_) => {
                            if let Some(dev) = self.snapshot.audio_outputs.get(idx) {
                                (
                                    dev.name.as_str(),
                                    dev.is_default,
                                    Some(if dev.is_default {
                                        '\u{E73E}'
                                    } else {
                                        '\u{E7F5}'
                                    }),
                                )
                            } else {
                                (t.cc_sound_output, false, None)
                            }
                        }
                        ControlAction::SelectProjectMode(mode) => {
                            let label = match mode {
                                ProjectMode::Internal => t.cc_proj_internal,
                                ProjectMode::Clone => t.cc_proj_clone,
                                ProjectMode::Extend => t.cc_proj_extend,
                                ProjectMode::External => t.cc_proj_external,
                            };
                            (label, self.project_mode == Some(*mode), Some('\u{EC15}'))
                        }
                        ControlAction::OpenWirelessDisplay => {
                            (t.cc_proj_wireless, false, Some('\u{E704}'))
                        }
                        ControlAction::ToggleMagnifier => (
                            t.cc_acc_magnifier,
                            self.snapshot.magnifier_on,
                            Some('\u{E721}'),
                        ),
                        ControlAction::ToggleNarrator => (
                            t.cc_acc_narrator,
                            self.snapshot.narrator_on,
                            Some('\u{EFA9}'),
                        ),
                        ControlAction::ToggleColorFilters => (
                            t.cc_acc_color_filters,
                            self.snapshot.color_filters_on,
                            Some('\u{E790}'),
                        ),
                        ControlAction::ToggleMonoAudio => (
                            t.cc_acc_mono_audio,
                            self.snapshot.mono_audio_on,
                            Some('\u{E767}'),
                        ),
                        ControlAction::OpenHighContrast => (
                            t.cc_acc_high_contrast,
                            self.snapshot.high_contrast_on,
                            Some('\u{E708}'),
                        ),
                        ControlAction::OpenMoreAccessibility => {
                            (t.cc_acc_more, false, Some('\u{E713}'))
                        }
                        _ => ("", false, None),
                    };
                    draw_rounded_shape(
                        c,
                        target_layers,
                        rect,
                        px(11.0),
                        if active { accent_soft } else { bento_fill },
                        Some(if active { accent_border } else { border_subtle }),
                    )?;
                    let rh = (rect.bottom - rect.top) as f32;
                    let mut tx = rect.left as f32 + px(9.0);
                    if let Some(glyph) = glyph {
                        let badge_s = px(24.0);
                        let by = rect.top as f32 + (rh - badge_s) * 0.5;
                        draw_rounded_shape(
                            c,
                            target_layers,
                            rect_f(tx, by, badge_s, badge_s),
                            badge_s * 0.5,
                            if active { accent_solid } else { bento_pill },
                            None,
                        )?;
                        let g_ink = if active { accent_ink } else { ink };
                        let gb = gfx.glyph_brush(&[(glyph, 0.78)], self.scale, g_ink)?;
                        add_sprite(
                            c,
                            target_layers,
                            &gb.brush,
                            (
                                tx + (badge_s - gb.width) * 0.5,
                                by + (badge_s - gb.height) * 0.5,
                            ),
                            (gb.width, gb.height),
                            0.96,
                        )?;
                        tx += badge_s + px(9.0);
                    }
                    let mut right_edge = rect.right as f32 - px(10.0);
                    if active {
                        let chk = gfx.glyph_brush(&[('\u{E73E}', 0.72)], self.scale, ink)?;
                        let cx = rect.right as f32 - chk.width - px(10.0);
                        add_sprite(
                            c,
                            target_layers,
                            &chk.brush,
                            (cx, rect.top as f32 + (rh - chk.height) * 0.5),
                            (chk.width, chk.height),
                            0.9,
                        )?;
                        right_edge = cx - px(6.0);
                    }
                    let lb = gfx.text_brush_fitted(
                        label,
                        self.scale,
                        11.8,
                        active,
                        ink,
                        (right_edge - tx).max(48.0),
                    )?;
                    add_sprite(
                        c,
                        target_layers,
                        &lb.brush,
                        (tx, rect.top as f32 + (rh - lb.height) * 0.5),
                        (lb.width, lb.height),
                        0.96,
                    )?;
                    Ok(())
                };

                if let Some(vp_raw) = self.layout.sound_viewport {
                    let vp = shift_rect(vp_raw);
                    let vp_w = (vp.right - vp.left) as f32;
                    let vp_h = (vp.bottom - vp.top) as f32;
                    let clip_container = c.CreateContainerVisual()?;
                    clip_container.SetSize(Vector2::new(vp_w, vp_h))?;
                    clip_container.SetOffset(Vector3::new(vp.left as f32, vp.top as f32, 0.0))?;
                    let vp_clip = c.CreateRectangleGeometry()?;
                    vp_clip.SetSize(Vector2::new(vp_w, vp_h))?;
                    clip_container.SetClip(&c.CreateGeometricClipWithGeometry(&vp_clip)?)?;
                    page_layers.InsertAtTop(&clip_container)?;

                    let scroll_holder = c.CreateContainerVisual()?;
                    scroll_holder
                        .SetSize(Vector2::new(vp_w, vp_h + self.layout.sound_scroll_max))?;
                    scroll_holder.SetOffset(Vector3::new(0.0, -self.sound_scroll.round(), 0.0))?;
                    let s_layers = scroll_holder.Children()?;
                    clip_container.Children()?.InsertAtTop(&scroll_holder)?;
                    sound_scroll = Some(scroll_holder);

                    let to_scroll = |r: RECT| {
                        let s = shift_rect(r);
                        RECT {
                            left: s.left - vp.left,
                            top: s.top - vp.top,
                            right: s.right - vp.left,
                            bottom: s.bottom - vp.top,
                        }
                    };

                    for (idx, (raw_rect, action)) in self.layout.sub_rows.iter().enumerate() {
                        render_sub_row(&s_layers, to_scroll(*raw_rect), idx, action)?;
                    }

                    if let Some((hx, hy)) = self.layout.mixer_header_pos {
                        let hdr_x = hx + shift_x - vp.left as f32;
                        let hdr_y = hy + shift_y - vp.top as f32;
                        let hb = gfx.text_brush_fitted(
                            t.cc_volume_mixer,
                            self.scale,
                            11.5,
                            true,
                            ink,
                            mw - 2.0 * pad,
                        )?;
                        add_sprite(
                            c,
                            &s_layers,
                            &hb.brush,
                            (hdr_x, hdr_y),
                            (hb.width, hb.height),
                            0.74,
                        )?;
                    }

                    if let Some(empty_raw) = self.layout.mixer_empty_rect {
                        let er = to_scroll(empty_raw);
                        draw_rounded_shape(
                            c,
                            &s_layers,
                            er,
                            px(11.0),
                            bento_fill,
                            Some(border_subtle),
                        )?;
                        let eb = gfx.text_brush_fitted(
                            t.cc_no_apps_audio,
                            self.scale,
                            11.5,
                            false,
                            ink,
                            (er.right - er.left) as f32 - px(20.0),
                        )?;
                        add_sprite(
                            c,
                            &s_layers,
                            &eb.brush,
                            (
                                er.left as f32 + px(12.0),
                                er.top as f32 + ((er.bottom - er.top) as f32 - eb.height) * 0.5,
                            ),
                            (eb.width, eb.height),
                            0.64,
                        )?;
                    }

                    for row in &self.layout.mixer_rows {
                        let Some(sess) = self
                            .snapshot
                            .audio_sessions
                            .iter()
                            .find(|s| s.id == row.session_id)
                        else {
                            continue;
                        };
                        let cr = to_scroll(row.card_rect);
                        draw_rounded_shape(
                            c,
                            &s_layers,
                            cr,
                            px(11.0),
                            bento_fill,
                            Some(border_subtle),
                        )?;

                        let icon_s = px(18.0);
                        let top_y = cr.top as f32 + px(6.0);
                        let mut name_x = cr.left as f32 + px(10.0);
                        if let Some(icon_img) = self.session_icons.get(&sess.id) {
                            if let Ok(brush) = gfx.icon_brush(icon_img, icon_s as u32) {
                                add_sprite(
                                    c,
                                    &s_layers,
                                    &brush,
                                    (name_x, top_y),
                                    (icon_s, icon_s),
                                    0.98,
                                )?;
                            }
                        } else {
                            let ig = gfx.glyph_brush(&[('\u{E7F5}', 0.72)], self.scale, ink)?;
                            add_sprite(
                                c,
                                &s_layers,
                                &ig.brush,
                                (
                                    name_x + (icon_s - ig.width) * 0.5,
                                    top_y + (icon_s - ig.height) * 0.5,
                                ),
                                (ig.width, ig.height),
                                0.78,
                            )?;
                        }
                        name_x += icon_s + px(8.0);

                        let pct_anchor = POINT {
                            x: row.pct_anchor.x + shift_x as i32 - vp.left,
                            y: row.pct_anchor.y + shift_y as i32 - vp.top,
                        };
                        let app_label = if sess.is_system_sounds {
                            t.cc_system_sounds
                        } else {
                            sess.name.as_str()
                        };
                        let max_name_w = (pct_anchor.x as f32 - name_x - px(36.0)).max(60.0);
                        let nb = gfx.text_brush_fitted(
                            app_label, self.scale, 11.5, true, ink, max_name_w,
                        )?;
                        add_sprite(
                            c,
                            &s_layers,
                            &nb.brush,
                            (name_x, top_y + (icon_s - nb.height) * 0.5),
                            (nb.width, nb.height),
                            0.94,
                        )?;

                        let pct_holder = c.CreateContainerVisual()?;
                        s_layers.InsertAtTop(&pct_holder)?;
                        let pct_text = if sess.muted {
                            "0%".to_string()
                        } else {
                            format!("{}%", sess.volume_percent)
                        };
                        let pb = gfx.text_brush_sized(&pct_text, self.scale, 10.5, true, ink)?;
                        add_sprite(
                            c,
                            &pct_holder.Children()?,
                            &pb.brush,
                            (pct_anchor.x as f32 - pb.width, pct_anchor.y as f32),
                            (pb.width, pb.height),
                            0.78,
                        )?;

                        let mute_rect = to_scroll(row.mute_btn);
                        draw_rounded_shape(
                            c,
                            &s_layers,
                            mute_rect,
                            (mute_rect.right - mute_rect.left) as f32 * 0.5,
                            bento_pill,
                            None,
                        )?;
                        let mute_holder = c.CreateContainerVisual()?;
                        s_layers.InsertAtTop(&mute_holder)?;
                        let is_muted = sess.muted || sess.volume_percent == 0;
                        let mute_glyph = if is_muted { '\u{E74F}' } else { '\u{E995}' };
                        let mg = gfx.glyph_brush(&[(mute_glyph, 0.78)], self.scale, ink)?;
                        let mw_b = (mute_rect.right - mute_rect.left) as f32;
                        let mh_b = (mute_rect.bottom - mute_rect.top) as f32;
                        add_sprite(
                            c,
                            &mute_holder.Children()?,
                            &mg.brush,
                            (
                                mute_rect.left as f32 + (mw_b - mg.width) * 0.5,
                                mute_rect.top as f32 + (mh_b - mg.height) * 0.5,
                            ),
                            (mg.width, mg.height),
                            0.90,
                        )?;

                        let tr = to_scroll(row.track_rect);
                        let tw = (tr.right - tr.left) as f32;
                        let th = px(8.0);
                        let ty = tr.top as f32 + ((tr.bottom - tr.top) as f32 - th) * 0.5;
                        draw_rounded_shape(
                            c,
                            &s_layers,
                            rect_f(tr.left as f32, ty, tw, th),
                            th * 0.5,
                            track_bg,
                            Some(border_subtle),
                        )?;
                        let frac = if sess.muted {
                            0.0
                        } else {
                            f32::from(sess.volume_percent.min(100)) / 100.0
                        };
                        let fill_w = (tw * frac).max(th.min(tw)).min(tw);
                        let fill_geom = draw_rounded_shape(
                            c,
                            &s_layers,
                            rect_f(tr.left as f32, ty, fill_w, th),
                            th * 0.5,
                            accent_solid,
                            None,
                        )?;
                        let knob_s = px(13.0);
                        let kx = (tr.left as f32 + tw * frac - knob_s * 0.5)
                            .clamp(tr.left as f32, tr.right as f32 - knob_s);
                        let ky = tr.top as f32 + ((tr.bottom - tr.top) as f32 - knob_s) * 0.5;
                        let knob = add_knob_visual(
                            c,
                            &s_layers,
                            kx,
                            ky,
                            knob_s,
                            rgba(255, 255, 255, 250),
                            rgba(0, 0, 0, 36),
                        )?;
                        live_mixer.insert(
                            sess.id.clone(),
                            LiveSliderVisuals {
                                fill_geom,
                                knob,
                                pct_holder,
                                mute_holder,
                                track_left: tr.left as f32,
                                track_w: tw,
                                track_h: th,
                                knob_y: ky,
                                knob_s,
                                pct_anchor,
                                mute_rect,
                                ink,
                                last_muted: is_muted,
                                mute_glyph_on: '\u{E74F}',
                                unmute_glyph: '\u{E995}',
                                mute_font_px: 10.5,
                            },
                        );
                    }
                } else {
                    for (idx, (raw_rect, action)) in self.layout.sub_rows.iter().enumerate() {
                        render_sub_row(&page_layers, shift_rect(*raw_rect), idx, action)?;
                    }
                }
            }
        }

        Ok(BuiltControlVisuals {
            root,
            page_content: page_holder,
            live_volume,
            sound_scroll,
            live_mixer,
        })
    }
}

impl Drop for ControlCenter {
    fn drop(&mut self) {
        crate::cursor::clear(self.hwnd);
        let _ = self
            .target
            .SetRoot(None::<&windows::UI::Composition::Visual>);
        let _ = self.target.Close();
        // SAFETY: Destroys Control Center popup owned by this struct.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color {
        A: a,
        R: r,
        G: g,
        B: b,
    }
}

fn draw_rounded_shape(
    c: &windows::UI::Composition::Compositor,
    layers: &VisualCollection,
    rect: RECT,
    radius: f32,
    fill: Color,
    border: Option<Color>,
) -> Result<CompositionRoundedRectangleGeometry> {
    let w = (rect.right - rect.left).max(1) as f32;
    let h = (rect.bottom - rect.top).max(1) as f32;
    let inset = if border.is_some() { 0.5 } else { 0.0 };
    let geom = c.CreateRoundedRectangleGeometry()?;
    geom.SetOffset(Vector2::new(inset, inset))?;
    geom.SetSize(Vector2::new(
        (w - inset * 2.0).max(1.0),
        (h - inset * 2.0).max(1.0),
    ))?;
    let r = radius.min(w * 0.5).min(h * 0.5);
    geom.SetCornerRadius(Vector2::new(r, r))?;
    let shape = c.CreateSpriteShapeWithGeometry(&geom)?;
    shape.SetFillBrush(&c.CreateColorBrushWithColor(fill)?)?;
    if let Some(stroke) = border {
        shape.SetStrokeBrush(&c.CreateColorBrushWithColor(stroke)?)?;
        shape.SetStrokeThickness(1.0)?;
    }
    let visual = c.CreateShapeVisual()?;
    visual.SetSize(Vector2::new(w, h))?;
    visual.SetOffset(Vector3::new(rect.left as f32, rect.top as f32, 0.0))?;
    visual.Shapes()?.Append(&shape)?;
    layers.InsertAtTop(&visual)?;
    Ok(geom)
}

fn add_knob_visual(
    c: &windows::UI::Composition::Compositor,
    layers: &VisualCollection,
    x: f32,
    y: f32,
    size: f32,
    fill: Color,
    shadow: Color,
) -> Result<SpriteVisual> {
    let sprite = c.CreateSpriteVisual()?;
    sprite.SetSize(Vector2::new(size, size))?;
    sprite.SetOffset(Vector3::new(x, y, 0.0))?;
    let geom = c.CreateRoundedRectangleGeometry()?;
    geom.SetSize(Vector2::new(size, size))?;
    geom.SetCornerRadius(Vector2::new(size * 0.5, size * 0.5))?;
    sprite.SetClip(&c.CreateGeometricClipWithGeometry(&geom)?)?;
    sprite.SetBrush(&c.CreateColorBrushWithColor(fill)?)?;
    let drop = c.CreateDropShadow()?;
    drop.SetColor(shadow)?;
    drop.SetBlurRadius(6.0)?;
    drop.SetOffset(Vector3::new(0.0, 1.5, 0.0))?;
    sprite.SetShadow(&drop)?;
    layers.InsertAtTop(&sprite)?;
    Ok(sprite)
}

fn animate_surface(
    gfx: &Gfx,
    visual: &ContainerVisual,
    scale: f32,
    anchor: PopupAnchor,
    anim: PendingAnimation,
) -> Result<()> {
    let c = &gfx.compositor;
    let ease =
        c.CreateCubicBezierEasingFunction(Vector2::new(0.16, 1.0), Vector2::new(0.3, 1.0))?;
    let (ms, start_x, start_y, start_opacity) = match anim {
        PendingAnimation::Open => {
            let (ox, oy) = anchor.open_slide_offset(10.0 * scale);
            (OPEN_ANIM_MS, ox, oy, 0.0f32)
        }
        PendingAnimation::SlideForward => (PAGE_ANIM_MS, 18.0 * scale, 0.0, 0.25f32),
        PendingAnimation::SlideBack => (PAGE_ANIM_MS, -18.0 * scale, 0.0, 0.25f32),
    };
    let dur = TimeSpan {
        Duration: ms * 10_000,
    };

    let fade = c.CreateScalarKeyFrameAnimation()?;
    fade.SetDuration(dur)?;
    fade.InsertKeyFrame(0.0, start_opacity)?;
    fade.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
    visual.StartAnimation(h!("Opacity"), &fade)?;

    let base = visual.Offset()?;
    if start_y.abs() > 0.1 {
        let slide_y = c.CreateScalarKeyFrameAnimation()?;
        slide_y.SetDuration(dur)?;
        slide_y.InsertKeyFrame(0.0, base.Y + start_y)?;
        slide_y.InsertKeyFrameWithEasingFunction(1.0, base.Y, &ease)?;
        visual.StartAnimation(h!("Offset.Y"), &slide_y)?;
    }

    if start_x.abs() > 0.1 {
        let slide_x = c.CreateScalarKeyFrameAnimation()?;
        slide_x.SetDuration(dur)?;
        slide_x.InsertKeyFrame(0.0, base.X + start_x)?;
        slide_x.InsertKeyFrameWithEasingFunction(1.0, base.X, &ease)?;
        visual.StartAnimation(h!("Offset.X"), &slide_x)?;
    }
    Ok(())
}

pub(crate) fn spawn_snapshot_read(popup_hwnd: HWND) {
    let source = popup_hwnd.0 as isize;
    thread::Builder::new()
        .name("muelle-cc-snapshot".into())
        .spawn(move || {
            let snap = cc::read_snapshot();
            let mut session_icons = HashMap::new();
            for sess in &snap.audio_sessions {
                if let Some(path) = sess.exe_path.as_deref()
                    && !session_icons.contains_key(&sess.id)
                    && let Some(img) = icons::load_icon(path, 24)
                        .ok()
                        .or_else(|| icons::load_file_image(Path::new(path), 24))
                {
                    session_icons.insert(sess.id.clone(), Arc::new(img));
                }
            }
            let payload = SnapshotPayload {
                snap,
                session_icons,
            };
            let boxed = Box::into_raw(Box::new(payload)) as isize;
            post_window_event(SNAPSHOT_READY, HWND(source as *mut _), boxed);
        })
        .ok();
}

pub(crate) fn take_snapshot(ptr: isize) -> Option<SnapshotPayload> {
    if ptr == 0 {
        return None;
    }
    // SAFETY: Paired with Box::into_raw in `spawn_snapshot_read`.
    Some(unsafe { *Box::from_raw(ptr as *mut SnapshotPayload) })
}

pub(crate) fn media_control_for(action: &ControlAction) -> Option<MediaControl> {
    match action {
        ControlAction::MediaPrev => Some(MediaControl::Previous),
        ControlAction::MediaPlayPause => Some(MediaControl::PlayPause),
        ControlAction::MediaNext => Some(MediaControl::Next),
        _ => None,
    }
}

pub(crate) fn decode_cc_event(raw: isize) -> Option<DecodedControlEvent> {
    if raw >= ACTION_MOVE_FLAG {
        let val = raw - ACTION_MOVE_FLAG;
        let pt = POINT {
            x: (val as u32 & 0xffff) as i16 as i32,
            y: ((val as u32 >> 16) & 0xffff) as i16 as i32,
        };
        Some(DecodedControlEvent::Move(pt))
    } else {
        Some(DecodedControlEvent::Base(decode_event(raw)))
    }
}

pub(crate) enum DecodedControlEvent {
    Move(POINT),
    Base(DecodedEvent),
}

fn create_cc_window(bounds: RECT) -> Result<HWND> {
    static CLASS: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    // SAFETY: Registers one popup window class for Muelle Control Center.
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = w!("MuelleControlCenter");
        CLASS.get_or_init(|| {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(cc_window_proc),
                hInstance: instance.into(),
                lpszClassName: class,
                ..Default::default()
            });
        });
        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class,
            w!("ControlCenter"),
            WS_POPUP,
            bounds.left,
            bounds.top,
            bounds.right - bounds.left,
            bounds.bottom - bounds.top,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        crate::menu::apply_popup_frame(hwnd);
        Ok(hwnd)
    }
}

unsafe extern "system" fn cc_window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let point = POINT {
        x: (l.0 as u32 & 0xffff) as i16 as i32,
        y: ((l.0 as u32 >> 16) & 0xffff) as i16 as i32,
    };
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_CLOSE => {
            post_window_event(POPUP_EVENT, hwnd, ACTION_CLOSE);
            return LRESULT(0);
        }
        WM_ACTIVATE if w.0 & 0xffff == WA_INACTIVE as usize => {
            post_window_event(POPUP_EVENT, hwnd, ACTION_CLOSE);
        }
        WM_CAPTURECHANGED if l.0 != hwnd.0 as isize => {
            return LRESULT(0);
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            let mut rect = RECT::default();
            let _ = unsafe { GetClientRect(hwnd, &mut rect) };
            if !contains(rect, point) {
                post_window_event(POPUP_EVENT, hwnd, ACTION_CLOSE);
            } else if msg == WM_LBUTTONDOWN {
                unsafe {
                    SetCapture(hwnd);
                }
                post_window_event(POPUP_EVENT, hwnd, ACTION_PRESS_FLAG - (l.0 as u32 as isize));
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            post_window_event(POPUP_EVENT, hwnd, ACTION_MOVE_FLAG + (l.0 as u32 as isize));
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            unsafe {
                let _ = ReleaseCapture();
            }
            post_window_event(POPUP_EVENT, hwnd, l.0 as u32 as isize);
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let delta = ((w.0 >> 16) as u16) as isize;
            post_window_event(POPUP_WHEEL, hwnd, delta);
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            if w.0 as u16 == VK_ESCAPE.0 {
                post_window_event(POPUP_EVENT, hwnd, ACTION_CLOSE);
                return LRESULT(0);
            }
        }
        WM_SETCURSOR => {
            if let Some(res) = handle_set_cursor(hwnd, l) {
                return res;
            }
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_center_layout_computes_media_banner_tiles_and_subpages() {
        let screen = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let bar = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 28,
        };
        let anchor = PopupAnchor::from_menu_bar(screen, bar, true);
        let cfg = ControlCenterDetailedConfig::default();

        // Main page with media card creates separated media card above main card + Sound Output/Project/Accessibility hits.
        let main = ControlLayout::compute(anchor, 1.0, &cfg, ControlPage::Main, true, 2);
        let Some(mc) = main.media_card else {
            panic!("media card present when show_media_card is enabled");
        };
        assert!(mc.bottom < main.main_card.top);
        assert!(main.tiles.len() >= 6);
        let Some(vr) = main.volume_row else {
            panic!("volume row present");
        };
        let pct_pt = POINT {
            x: (vr.track_rect.left + vr.track_rect.right) / 2,
            y: (vr.track_rect.top + vr.track_rect.bottom) / 2,
        };
        assert_eq!(main.hit(pct_pt, &[]), Some(ControlAction::SetVolume(50)));
        // Active drag tracks horizontal X position even if pointer drifts vertically above or below the track.
        let drifted_above = POINT {
            x: vr.track_rect.right,
            y: vr.track_rect.top - 90,
        };
        assert_eq!(
            main.hit_active_drag(&ActiveSliderDrag::Master, drifted_above),
            Some(SliderChange::Master(100))
        );

        // Sound Output subpage lists devices + per-app Volume Mixer rows and maps hits accurately.
        let devs = vec![cc::AudioOutputDevice {
            id: "spk-1".into(),
            name: "Speakers".into(),
            is_default: true,
        }];
        let sessions = vec!["system".to_owned(), r"c:\apps\spotify.exe".to_owned()];
        let snd = ControlLayout::compute_with_sessions(
            anchor,
            1.0,
            &cfg,
            ControlPage::SoundOutput,
            false,
            devs.len(),
            &sessions,
            true,
            true,
        );
        let r0 = snd.sub_rows[0].0;
        let pt = POINT {
            x: (r0.left + r0.right) / 2,
            y: (r0.top + r0.bottom) / 2,
        };
        assert_eq!(
            snd.hit(pt, &devs),
            Some(ControlAction::SelectAudioOutput("spk-1".into()))
        );
        assert_eq!(snd.mixer_rows.len(), 2);
        let mute_pt = POINT {
            x: (snd.mixer_rows[1].mute_btn.left + snd.mixer_rows[1].mute_btn.right) / 2,
            y: (snd.mixer_rows[1].mute_btn.top + snd.mixer_rows[1].mute_btn.bottom) / 2,
        };
        assert_eq!(
            snd.hit(mute_pt, &devs),
            Some(ControlAction::ToggleAppMute(
                r"c:\apps\spotify.exe".to_owned()
            ))
        );
        let app_slider_drag = POINT {
            x: snd.mixer_rows[1].track_rect.left,
            y: snd.mixer_rows[1].track_rect.bottom + 80,
        };
        assert_eq!(
            snd.hit_active_drag(
                &ActiveSliderDrag::App(r"c:\apps\spotify.exe".to_owned()),
                app_slider_drag
            ),
            Some(SliderChange::App(r"c:\apps\spotify.exe".to_owned(), 0))
        );

        let no_radios = ControlLayout::compute_with_sessions(
            anchor,
            1.0,
            &cfg,
            ControlPage::Main,
            false,
            0,
            &[],
            false,
            false,
        );
        assert!(
            !no_radios
                .tiles
                .iter()
                .any(|(_, kind)| matches!(kind, QuickTileKind::Wifi | QuickTileKind::Bluetooth)),
            "absent Wi-Fi and Bluetooth radios must not render quick tiles"
        );
    }
}
