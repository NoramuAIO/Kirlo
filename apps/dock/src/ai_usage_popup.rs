//! Frosted-glass AI Usage Dashboard popup (`MuelleAiUsagePopup`) anchored to either
//! the Dock or the top Menu Bar via `PopupAnchor`.
//!
//! Renders real Direct2D hourly activity bar charts, quota trend area graphs, peak
//! usage hour/weekday analytics, remaining quota readouts, reset countdowns, and
//! per-provider pacing indicators.

use std::sync::OnceLock;
use std::time::Duration;

use anyhow::Result;
use chrono::{DateTime, Utc};
use muelle_config::{AiUsageHistoryStore, remaining_percent, window_pacing};
use windows::{
    UI::{
        Color,
        Composition::{
            CompositionBrush, CompositionDrawingSurface, CompositionSurfaceBrush, ContainerVisual,
            Desktop::DesktopWindowTarget, SpriteVisual, Visual, VisualCollection,
        },
    },
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Direct2D::{
            Common::{D2D_RECT_F, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED},
            D2D1_ELLIPSE, D2D1_ROUNDED_RECT, ID2D1DeviceContext,
        },
        Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute},
        System::{LibraryLoader::GetModuleHandleW, WinRT::Composition::ICompositorDesktopInterop},
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, LoadCursorW,
            MA_NOACTIVATE, PostMessageW, RegisterClassW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
            SWP_SHOWWINDOW, SetWindowPos, ShowWindow, WM_APP, WM_LBUTTONDOWN, WM_LBUTTONUP,
            WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_SETCURSOR, WNDCLASSW,
            WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
        },
    },
    core::{BOOL, Interface, w},
};
use windows_numerics::{Vector2, Vector3};

use crate::{
    appearance::Look,
    cursor::{HoverCursor, handle_set_cursor, set_zones},
    gfx::{Gfx, Ink},
    menubar::paint::{add_rounded_box, add_visual, rgba},
    popup_anchor::{PopupAnchor, PopupEdge},
    scene::Theme,
    strings,
    usage::{self, ActiveProviders, Provider, ProviderUsage, Snapshot, State, Window},
};

pub const POPUP_EVENT: u32 = WM_APP + 154;
pub const POPUP_WHEEL: u32 = WM_APP + 155;

const DETAILED_WIDTH: f32 = 432.0;
const COMPACT_WIDTH: f32 = 356.0;
const HEADER_HEIGHT: f32 = 48.0;
const FOOTER_HEIGHT: f32 = 24.0;
const OUTER_PAD: f32 = 14.0;
const CARD_RADIUS: f32 = 18.0;
const GAP_FROM_ANCHOR: f32 = 10.0;
const SCREEN_MARGIN: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartMode {
    Hourly,
    Trend,
    Weekly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsagePopupAction {
    Refresh,
    ToggleDetailed,
    SetChartMode(ChartMode),
    FilterProvider(Option<Provider>),
}

pub struct AiUsagePopup {
    hwnd: HWND,
    target: DesktopWindowTarget,
    pub anchor: PopupAnchor,
    pub scale: f32,
    pub look: Look,
    pub detailed: bool,
    pub chart_mode: ChartMode,
    pub selected_provider: Option<Provider>,
    pub snapshot: Snapshot,
    pub active: ActiveProviders,
    pub refreshing: bool,
    pub history: AiUsageHistoryStore,
    scroll_offset: f32,
    max_scroll: f32,
    scroll_visual: Option<ContainerVisual>,
    body_rect: RECT,
    header_hits: Vec<(RECT, UsagePopupAction)>,
    body_hits: Vec<(RECT, UsagePopupAction)>,
    bounds: RECT,
}

impl AiUsagePopup {
    #[expect(
        clippy::too_many_arguments,
        reason = "Opening the AI Usage popup requires anchor geometry, theme look, live snapshot, active flags, history store, and initial mode"
    )]
    pub fn open(
        gfx: &Gfx,
        anchor: PopupAnchor,
        scale: f32,
        look: Look,
        detailed: bool,
        snapshot: Snapshot,
        active: ActiveProviders,
        refreshing: bool,
        history: AiUsageHistoryStore,
    ) -> Result<Self> {
        let (width, height) =
            compute_desired_size(anchor, scale, detailed, None, &snapshot, active, &history);
        let bounds = anchor.place(
            width,
            height,
            (GAP_FROM_ANCHOR * scale).round() as i32,
            (SCREEN_MARGIN * scale).round() as i32,
        );
        let hwnd = create_window(bounds)?;
        let target = unsafe {
            gfx.compositor
                .cast::<ICompositorDesktopInterop>()?
                .CreateDesktopWindowTarget(hwnd, true)
        };
        let target = match target {
            Ok(target) => target,
            Err(error) => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return Err(error.into());
            }
        };
        let mut popup = Self {
            hwnd,
            target,
            anchor,
            scale,
            look,
            detailed,
            chart_mode: ChartMode::Hourly,
            selected_provider: None,
            snapshot,
            active,
            refreshing,
            history,
            scroll_offset: 0.0,
            max_scroll: 0.0,
            scroll_visual: None,
            body_rect: RECT::default(),
            header_hits: Vec::new(),
            body_hits: Vec::new(),
            bounds,
        };
        popup.rebuild(gfx, true)?;
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(popup)
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn update_data(
        &mut self,
        gfx: &Gfx,
        snapshot: Snapshot,
        active: ActiveProviders,
        refreshing: bool,
        history: AiUsageHistoryStore,
    ) -> Result<()> {
        self.snapshot = snapshot;
        self.active = active;
        self.refreshing = refreshing;
        self.history = history;
        self.rebuild(gfx, false)
    }

    pub fn set_look(&mut self, gfx: &Gfx, look: Look) -> Result<()> {
        if self.look != look {
            self.look = look;
            self.rebuild(gfx, false)?;
        }
        Ok(())
    }

    pub fn refresh_backdrops(&self, gfx: &Gfx) -> Result<()> {
        if let Ok(root) = self.target.Root()
            && let Ok(container) = root.cast::<ContainerVisual>()
        {
            gfx.refresh_backdrops(&container)?;
        }
        Ok(())
    }

    pub fn scroll(&mut self, delta: i16) -> Result<()> {
        if self.max_scroll <= 0.0 {
            return Ok(());
        }
        let step = -f32::from(delta) / 120.0 * 44.0 * self.scale;
        let next = (self.scroll_offset + step).clamp(0.0, self.max_scroll);
        if (next - self.scroll_offset).abs() > 0.5 {
            self.scroll_offset = next;
            if let Some(visual) = &self.scroll_visual {
                visual.SetOffset(Vector3::new(0.0, -self.scroll_offset.round(), 0.0))?;
            }
            self.sync_cursors();
        }
        Ok(())
    }

    pub fn handle_click(&mut self, gfx: &Gfx, local_pt: POINT) -> Result<Option<UsagePopupAction>> {
        if let Some((_, action)) = self
            .header_hits
            .iter()
            .find(|(rect, _)| contains(*rect, local_pt))
            .copied()
        {
            return self.apply_local_action(gfx, action);
        }
        if contains(self.body_rect, local_pt) {
            let scrolled_pt = POINT {
                x: local_pt.x - self.body_rect.left,
                y: local_pt.y - self.body_rect.top + self.scroll_offset.round() as i32,
            };
            if let Some((_, action)) = self
                .body_hits
                .iter()
                .find(|(rect, _)| contains(*rect, scrolled_pt))
                .copied()
            {
                return self.apply_local_action(gfx, action);
            }
        }
        Ok(None)
    }

    fn apply_local_action(
        &mut self,
        gfx: &Gfx,
        action: UsagePopupAction,
    ) -> Result<Option<UsagePopupAction>> {
        match action {
            UsagePopupAction::ToggleDetailed => {
                self.detailed = !self.detailed;
                self.scroll_offset = 0.0;
                self.rebuild(gfx, false)?;
                Ok(None)
            }
            UsagePopupAction::SetChartMode(mode) => {
                if self.chart_mode != mode {
                    self.chart_mode = mode;
                    self.rebuild(gfx, false)?;
                }
                Ok(None)
            }
            UsagePopupAction::FilterProvider(provider) => {
                if self.selected_provider != provider {
                    self.selected_provider = provider;
                    self.scroll_offset = 0.0;
                    self.rebuild(gfx, false)?;
                }
                Ok(None)
            }
            UsagePopupAction::Refresh => Ok(Some(UsagePopupAction::Refresh)),
        }
    }

    fn px(&self, logical: f32) -> f32 {
        (logical * self.scale).round()
    }

    fn visible_providers(&self) -> Vec<Provider> {
        let visible_active = self.snapshot.visible_providers(self.active);
        let mut list = Vec::new();
        for provider in Provider::ALL {
            let usage = self.snapshot.get(provider);
            let has_history = self.history.last_readings.contains_key(provider.id());
            if visible_active.has(provider)
                || !usage.windows.is_empty()
                || (self.detailed && has_history)
            {
                list.push(provider);
            }
        }
        list
    }

    fn filtered_providers(&self) -> Vec<Provider> {
        let all = self.visible_providers();
        if let Some(selected) = self.selected_provider
            && all.contains(&selected)
        {
            return vec![selected];
        }
        all
    }

    fn desired_size(&self) -> (i32, i32) {
        compute_desired_size(
            self.anchor,
            self.scale,
            self.detailed,
            self.selected_provider,
            &self.snapshot,
            self.active,
            &self.history,
        )
    }

    fn provider_card_logical_height(&self, usage: &ProviderUsage) -> f32 {
        provider_card_height(usage, self.detailed)
    }

    pub fn rebuild(&mut self, gfx: &Gfx, animate: bool) -> Result<()> {
        let (width, height) = self.desired_size();
        let next_bounds = self.anchor.place(
            width,
            height,
            self.px(GAP_FROM_ANCHOR) as i32,
            self.px(SCREEN_MARGIN) as i32,
        );
        if next_bounds != self.bounds {
            self.bounds = next_bounds;
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    next_bounds.left,
                    next_bounds.top,
                    next_bounds.right - next_bounds.left,
                    next_bounds.bottom - next_bounds.top,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }

        let w = (self.bounds.right - self.bounds.left).max(1) as f32;
        let h = (self.bounds.bottom - self.bounds.top).max(1) as f32;
        let c = &gfx.compositor;
        let theme = Theme::for_popup_look(self.look);
        let light = self.look.light;
        let ink = if light { Ink::Dark } else { Ink::Light };
        let text = strings::text();

        let root = c.CreateContainerVisual()?;
        root.SetSize(Vector2::new(w, h))?;
        let layers = root.Children()?;

        // Frosted glass backdrop
        let radius = self.px(CARD_RADIUS);
        let surface = theme.panel(gfx, Vector2::new(w, h), radius, self.scale)?;
        layers.InsertAtTop(&surface)?;

        let pad = self.px(OUTER_PAD);
        let card_fill = if light {
            rgba(255, 255, 255, 138)
        } else {
            rgba(255, 255, 255, 16)
        };
        let card_border = if light {
            rgba(30, 48, 70, 26)
        } else {
            rgba(235, 244, 255, 26)
        };
        let pill_fill = if light {
            rgba(18, 30, 48, 16)
        } else {
            rgba(255, 255, 255, 24)
        };
        let accent_color = self.selected_provider.map_or(rgba(96, 152, 255, 255), |p| {
            let [r, g, b] = p.accent_rgb();
            rgba(r, g, b, 255)
        });

        self.header_hits.clear();
        self.body_hits.clear();

        // --- Header ---
        let header_h = self.px(HEADER_HEIGHT);
        let title_brush = gfx.text_brush_sized(text.usage_title, self.scale, 14.0, true, ink)?;
        add_visual(
            c,
            &layers,
            &title_brush.brush.cast()?,
            pad,
            (header_h - title_brush.height) * 0.5,
            title_brush.width,
            title_brush.height,
        )?;

        // Refresh button (far right)
        let refresh_txt = if self.refreshing {
            text.usage_refreshing
        } else {
            text.usage_refresh
        };
        let ref_lbl = gfx.text_brush_sized(refresh_txt, self.scale, 11.0, true, ink)?;
        let btn_h = self.px(26.0);
        let btn_y = (header_h - btn_h) * 0.5;
        let ref_w = ref_lbl.width + self.px(18.0);
        let ref_x = w - pad - ref_w;
        add_rounded_box(
            c,
            &layers,
            ref_x,
            btn_y,
            ref_w,
            btn_h,
            btn_h * 0.5,
            pill_fill,
            Some(card_border),
        )?;
        add_visual(
            c,
            &layers,
            &ref_lbl.brush.cast()?,
            ref_x + self.px(9.0),
            btn_y + (btn_h - ref_lbl.height) * 0.5,
            ref_lbl.width,
            ref_lbl.height,
        )?
        .SetOpacity(if self.refreshing { 0.55 } else { 0.94 })?;
        if !self.refreshing {
            self.header_hits.push((
                rect_i(ref_x, btn_y, ref_w, btn_h),
                UsagePopupAction::Refresh,
            ));
        }

        // Detailed / Compact toggle pill (left of Refresh)
        let mode_txt = if self.detailed {
            text.usage_compact_toggle
        } else {
            text.usage_detail_toggle
        };
        let mode_lbl = gfx.text_brush_sized(mode_txt, self.scale, 11.0, false, ink)?;
        let mode_w = mode_lbl.width + self.px(16.0);
        let mode_x = ref_x - self.px(6.0) - mode_w;
        add_rounded_box(
            c,
            &layers,
            mode_x,
            btn_y,
            mode_w,
            btn_h,
            btn_h * 0.5,
            pill_fill,
            Some(card_border),
        )?;
        add_visual(
            c,
            &layers,
            &mode_lbl.brush.cast()?,
            mode_x + self.px(8.0),
            btn_y + (btn_h - mode_lbl.height) * 0.5,
            mode_lbl.width,
            mode_lbl.height,
        )?
        .SetOpacity(0.86)?;
        self.header_hits.push((
            rect_i(mode_x, btn_y, mode_w, btn_h),
            UsagePopupAction::ToggleDetailed,
        ));

        // Hairline under header
        add_visual(
            c,
            &layers,
            &c.CreateColorBrushWithColor(card_border)?.cast()?,
            pad,
            header_h - 1.0,
            w - 2.0 * pad,
            1.0,
        )?;

        // --- Scrollable Body ---
        let footer_h = self.px(FOOTER_HEIGHT);
        let body_top = header_h + self.px(4.0);
        let body_h = (h - body_top - footer_h).max(1.0);
        self.body_rect = rect_i(0.0, body_top, w, body_h);

        let viewport = c.CreateContainerVisual()?;
        viewport.SetOffset(Vector3::new(0.0, body_top, 0.0))?;
        viewport.SetSize(Vector2::new(w, body_h))?;
        viewport.SetClip(&c.CreateInsetClip()?)?;

        let content = c.CreateContainerVisual()?;
        let body_layers = content.Children()?;

        let all_providers = self.visible_providers();
        let shown_providers = self.filtered_providers();
        let inner_w = w - 2.0 * pad;
        let mut cursor_y = self.px(4.0);

        if self.detailed {
            // Provider filter chips (when >= 2 providers exist)
            if all_providers.len() >= 2 {
                let chip_h = self.px(24.0);
                let mut cx = pad;
                let mut chips: Vec<(Option<Provider>, &str, Color)> =
                    vec![(None, text.usage_all_providers, rgba(96, 152, 255, 255))];
                for &p in &all_providers {
                    let [r, g, b] = p.accent_rgb();
                    chips.push((Some(p), p.name(), rgba(r, g, b, 255)));
                }
                for (target, label, chip_accent) in chips {
                    let selected = self.selected_provider == target;
                    let lbl = gfx.text_brush_sized(label, self.scale, 11.0, selected, ink)?;
                    let cw = lbl.width + self.px(16.0);
                    if cx + cw > w - pad {
                        break;
                    }
                    let fill = if selected {
                        rgba(
                            chip_accent.R,
                            chip_accent.G,
                            chip_accent.B,
                            if light { 56 } else { 78 },
                        )
                    } else {
                        pill_fill
                    };
                    let border = if selected {
                        Some(rgba(chip_accent.R, chip_accent.G, chip_accent.B, 190))
                    } else {
                        Some(card_border)
                    };
                    add_rounded_box(
                        c,
                        &body_layers,
                        cx,
                        cursor_y,
                        cw,
                        chip_h,
                        chip_h * 0.5,
                        fill,
                        border,
                    )?;
                    add_visual(
                        c,
                        &body_layers,
                        &lbl.brush.cast()?,
                        cx + self.px(8.0),
                        cursor_y + (chip_h - lbl.height) * 0.5,
                        lbl.width,
                        lbl.height,
                    )?;
                    self.body_hits.push((
                        rect_i(cx, cursor_y, cw, chip_h),
                        UsagePopupAction::FilterProvider(target),
                    ));
                    cx += cw + self.px(6.0);
                }
                cursor_y += chip_h + self.px(10.0);
            }

            // 3 Bento KPI Cards
            let kpi_gap = self.px(8.0);
            let kpi_w = ((inner_w - 2.0 * kpi_gap) / 3.0).floor();
            let kpi_h = self.px(64.0);
            let now_utc = Utc::now();

            // KPI 1: Remaining quota (minimum / lowest remaining across shown ready providers)
            let remaining_min = shown_providers
                .iter()
                .filter_map(|&p| {
                    self.snapshot
                        .get(p)
                        .main_window()
                        .map(|w| remaining_percent(w.used_percent))
                })
                .min();
            let kpi1_val = remaining_min.map_or_else(|| "—".to_owned(), |pct| format!("{pct}%"));
            let kpi1_sub = if remaining_min.is_some() {
                format!("{} ({})", text.usage_remaining, shown_providers.len())
            } else {
                text.usage_remaining.to_owned()
            };

            // KPI 2: Peak usage hour & weekday
            let filter_id = self.selected_provider.map(Provider::id);
            let peak_h = self.history.peak_hour(filter_id);
            let peak_day = self.history.peak_weekday(filter_id);
            let kpi2_val =
                peak_h.map_or_else(|| "—".to_owned(), |(hour, _)| format_hour_range(hour));
            let kpi2_sub = peak_day
                .and_then(|(d, _)| text.weekdays_full.get(usize::from(d)).copied())
                .unwrap_or(text.usage_peak_hour)
                .to_owned();

            // KPI 3: Earliest reset countdown
            let earliest_reset = shown_providers
                .iter()
                .filter_map(|&p| self.snapshot.get(p).main_window().and_then(|w| w.resets_at))
                .min();
            let (kpi3_val, kpi3_sub) = match earliest_reset {
                Some(reset) => {
                    let secs = (reset.timestamp() - now_utc.timestamp()).max(0);
                    let local_str = reset
                        .with_timezone(&chrono::Local)
                        .format("%H:%M")
                        .to_string();
                    (format_countdown(secs), local_str)
                }
                None => ("—".to_owned(), text.usage_next_reset.to_owned()),
            };

            let kpis = [
                (text.usage_remaining, kpi1_val, kpi1_sub),
                (text.usage_peak_hour, kpi2_val, kpi2_sub),
                (text.usage_next_reset, kpi3_val, kpi3_sub),
            ];
            for (idx, (title_k, val_k, sub_k)) in kpis.into_iter().enumerate() {
                let kx = pad + idx as f32 * (kpi_w + kpi_gap);
                add_rounded_box(
                    c,
                    &body_layers,
                    kx,
                    cursor_y,
                    kpi_w,
                    kpi_h,
                    self.px(12.0),
                    card_fill,
                    Some(card_border),
                )?;
                let lbl_t = gfx.text_brush_fitted(
                    title_k,
                    self.scale,
                    10.0,
                    false,
                    ink,
                    kpi_w - self.px(14.0),
                )?;
                add_visual(
                    c,
                    &body_layers,
                    &lbl_t.brush.cast()?,
                    kx + self.px(8.0),
                    cursor_y + self.px(7.0),
                    lbl_t.width,
                    lbl_t.height,
                )?
                .SetOpacity(0.66)?;

                let lbl_v = gfx.text_brush_fitted(
                    &val_k,
                    self.scale,
                    14.5,
                    true,
                    ink,
                    kpi_w - self.px(14.0),
                )?;
                add_visual(
                    c,
                    &body_layers,
                    &lbl_v.brush.cast()?,
                    kx + self.px(8.0),
                    cursor_y + self.px(23.0),
                    lbl_v.width,
                    lbl_v.height,
                )?;

                let lbl_s = gfx.text_brush_fitted(
                    &sub_k,
                    self.scale,
                    10.0,
                    false,
                    ink,
                    kpi_w - self.px(14.0),
                )?;
                add_visual(
                    c,
                    &body_layers,
                    &lbl_s.brush.cast()?,
                    kx + self.px(8.0),
                    cursor_y + self.px(44.0),
                    lbl_s.width,
                    lbl_s.height,
                )?
                .SetOpacity(0.68)?;
            }
            cursor_y += kpi_h + self.px(10.0);

            // Direct2D Chart Card
            let chart_card_h = self.px(150.0);
            add_rounded_box(
                c,
                &body_layers,
                pad,
                cursor_y,
                inner_w,
                chart_card_h,
                self.px(14.0),
                card_fill,
                Some(card_border),
            )?;

            let chart_title = match self.chart_mode {
                ChartMode::Hourly => text.usage_chart_hourly,
                ChartMode::Trend => text.usage_chart_trend,
                ChartMode::Weekly => "7d",
            };
            let ct_lbl = gfx.text_brush_sized(chart_title, self.scale, 12.0, true, ink)?;
            add_visual(
                c,
                &body_layers,
                &ct_lbl.brush.cast()?,
                pad + self.px(12.0),
                cursor_y + self.px(10.0),
                ct_lbl.width,
                ct_lbl.height,
            )?;

            // Segmented Chart Mode Switcher (top right of chart card: Hourly | Trend | 7d)
            let seg_h = self.px(22.0);
            let seg_y = cursor_y + self.px(8.0);
            let weekly_lbl = gfx.text_brush_sized(
                "7d",
                self.scale,
                10.5,
                self.chart_mode == ChartMode::Weekly,
                ink,
            )?;
            let trend_lbl = gfx.text_brush_sized(
                text.usage_chart_trend,
                self.scale,
                10.5,
                self.chart_mode == ChartMode::Trend,
                ink,
            )?;
            let hourly_lbl = gfx.text_brush_sized(
                text.usage_chart_hourly,
                self.scale,
                10.5,
                self.chart_mode == ChartMode::Hourly,
                ink,
            )?;
            let weekly_w = weekly_lbl.width + self.px(14.0);
            let trend_w = trend_lbl.width + self.px(14.0);
            let hourly_w = hourly_lbl.width + self.px(14.0);
            let weekly_x = pad + inner_w - self.px(10.0) - weekly_w;
            let trend_x = weekly_x - self.px(4.0) - trend_w;
            let hourly_x = trend_x - self.px(4.0) - hourly_w;

            for (sx, sw, lbl, active_seg, mode) in [
                (
                    hourly_x,
                    hourly_w,
                    hourly_lbl,
                    self.chart_mode == ChartMode::Hourly,
                    ChartMode::Hourly,
                ),
                (
                    trend_x,
                    trend_w,
                    trend_lbl,
                    self.chart_mode == ChartMode::Trend,
                    ChartMode::Trend,
                ),
                (
                    weekly_x,
                    weekly_w,
                    weekly_lbl,
                    self.chart_mode == ChartMode::Weekly,
                    ChartMode::Weekly,
                ),
            ] {
                let sfill = if active_seg {
                    rgba(
                        accent_color.R,
                        accent_color.G,
                        accent_color.B,
                        if light { 56 } else { 82 },
                    )
                } else {
                    pill_fill
                };
                add_rounded_box(
                    c,
                    &body_layers,
                    sx,
                    seg_y,
                    sw,
                    seg_h,
                    seg_h * 0.5,
                    sfill,
                    None,
                )?;
                add_visual(
                    c,
                    &body_layers,
                    &lbl.brush.cast()?,
                    sx + self.px(7.0),
                    seg_y + (seg_h - lbl.height) * 0.5,
                    lbl.width,
                    lbl.height,
                )?
                .SetOpacity(if active_seg { 1.0 } else { 0.72 })?;
                self.body_hits.push((
                    rect_i(sx, seg_y, sw, seg_h),
                    UsagePopupAction::SetChartMode(mode),
                ));
            }

            let canvas_x = pad + self.px(12.0);
            let canvas_y = cursor_y + self.px(36.0);
            let canvas_w = (inner_w - self.px(24.0)).max(40.0);
            let canvas_h = self.px(90.0);

            match self.chart_mode {
                ChartMode::Hourly => {
                    let hourly = self.history.hourly_distribution(filter_id);
                    let peak_idx = peak_h.map(|(h, _)| usize::from(h));
                    let has_any = hourly.iter().any(|&v| v > 0);
                    let chart_brush = draw_hourly_chart_brush(
                        gfx,
                        canvas_w as u32,
                        canvas_h as u32,
                        self.scale,
                        light,
                        accent_color,
                        &hourly,
                        peak_idx,
                    )?;
                    add_visual(
                        c,
                        &body_layers,
                        &chart_brush.cast()?,
                        canvas_x,
                        canvas_y,
                        canvas_w,
                        canvas_h,
                    )?;
                    if !has_any {
                        let empty_lbl = gfx.text_brush_fitted(
                            text.usage_no_history_yet,
                            self.scale,
                            11.0,
                            false,
                            ink,
                            canvas_w - self.px(16.0),
                        )?;
                        add_visual(
                            c,
                            &body_layers,
                            &empty_lbl.brush.cast()?,
                            canvas_x + (canvas_w - empty_lbl.width) * 0.5,
                            canvas_y + (canvas_h - empty_lbl.height) * 0.5,
                            empty_lbl.width,
                            empty_lbl.height,
                        )?
                        .SetOpacity(0.65)?;
                    }
                    // X-axis hour markers
                    let axis_y = canvas_y + canvas_h + self.px(2.0);
                    for (slot, label) in [(0, "00"), (6, "06"), (12, "12"), (18, "18"), (23, "23")]
                    {
                        let frac = slot as f32 / 23.0;
                        let ax_lbl = gfx.text_brush_sized(label, self.scale, 9.5, false, ink)?;
                        let ax_x = (canvas_x + frac * (canvas_w - ax_lbl.width))
                            .clamp(canvas_x, canvas_x + canvas_w - ax_lbl.width);
                        add_visual(
                            c,
                            &body_layers,
                            &ax_lbl.brush.cast()?,
                            ax_x,
                            axis_y,
                            ax_lbl.width,
                            ax_lbl.height,
                        )?
                        .SetOpacity(0.58)?;
                    }
                }
                ChartMode::Trend => {
                    let points = self.history.trend_points(filter_id, 48);
                    let chart_brush = draw_trend_chart_brush(
                        gfx,
                        canvas_w as u32,
                        canvas_h as u32,
                        self.scale,
                        light,
                        accent_color,
                        &points,
                    )?;
                    add_visual(
                        c,
                        &body_layers,
                        &chart_brush.cast()?,
                        canvas_x,
                        canvas_y,
                        canvas_w,
                        canvas_h,
                    )?;
                    if points.is_empty() {
                        let empty_lbl = gfx.text_brush_fitted(
                            text.usage_no_history_yet,
                            self.scale,
                            11.0,
                            false,
                            ink,
                            canvas_w - self.px(16.0),
                        )?;
                        add_visual(
                            c,
                            &body_layers,
                            &empty_lbl.brush.cast()?,
                            canvas_x + (canvas_w - empty_lbl.width) * 0.5,
                            canvas_y + (canvas_h - empty_lbl.height) * 0.5,
                            empty_lbl.width,
                            empty_lbl.height,
                        )?
                        .SetOpacity(0.65)?;
                    } else {
                        let axis_y = canvas_y + canvas_h + self.px(2.0);
                        if let Some(&(first_ts, _)) = points.first() {
                            let start_str = format_short_time(first_ts);
                            let sl =
                                gfx.text_brush_sized(&start_str, self.scale, 9.5, false, ink)?;
                            add_visual(
                                c,
                                &body_layers,
                                &sl.brush.cast()?,
                                canvas_x,
                                axis_y,
                                sl.width,
                                sl.height,
                            )?
                            .SetOpacity(0.58)?;
                        }
                        if let Some(&(last_ts, _)) = points.last() {
                            let end_str = format_short_time(last_ts);
                            let el = gfx.text_brush_sized(&end_str, self.scale, 9.5, false, ink)?;
                            add_visual(
                                c,
                                &body_layers,
                                &el.brush.cast()?,
                                canvas_x + canvas_w - el.width,
                                axis_y,
                                el.width,
                                el.height,
                            )?
                            .SetOpacity(0.58)?;
                        }
                    }
                }
                ChartMode::Weekly => {
                    let weekly = self.history.weekday_distribution(filter_id);
                    let peak_day_idx = peak_day.map(|(d, _)| usize::from(d));
                    let has_any = weekly.iter().any(|&v| v > 0);
                    let chart_brush = draw_weekly_chart_brush(
                        gfx,
                        canvas_w as u32,
                        canvas_h as u32,
                        self.scale,
                        light,
                        accent_color,
                        &weekly,
                        peak_day_idx,
                    )?;
                    add_visual(
                        c,
                        &body_layers,
                        &chart_brush.cast()?,
                        canvas_x,
                        canvas_y,
                        canvas_w,
                        canvas_h,
                    )?;
                    if !has_any {
                        let empty_lbl = gfx.text_brush_fitted(
                            text.usage_no_history_yet,
                            self.scale,
                            11.0,
                            false,
                            ink,
                            canvas_w - self.px(16.0),
                        )?;
                        add_visual(
                            c,
                            &body_layers,
                            &empty_lbl.brush.cast()?,
                            canvas_x + (canvas_w - empty_lbl.width) * 0.5,
                            canvas_y + (canvas_h - empty_lbl.height) * 0.5,
                            empty_lbl.width,
                            empty_lbl.height,
                        )?
                        .SetOpacity(0.65)?;
                    }
                    let axis_y = canvas_y + canvas_h + self.px(2.0);
                    let slot_w = canvas_w / 7.0;
                    for (day_idx, day_name) in text.weekdays_short.iter().take(7).enumerate() {
                        let ax_lbl = gfx.text_brush_sized(day_name, self.scale, 9.5, false, ink)?;
                        let cx = canvas_x + day_idx as f32 * slot_w + (slot_w - ax_lbl.width) * 0.5;
                        add_visual(
                            c,
                            &body_layers,
                            &ax_lbl.brush.cast()?,
                            cx.clamp(canvas_x, canvas_x + canvas_w - ax_lbl.width),
                            axis_y,
                            ax_lbl.width,
                            ax_lbl.height,
                        )?
                        .SetOpacity(if peak_day_idx == Some(day_idx) {
                            0.92
                        } else {
                            0.58
                        })?;
                    }
                }
            }
            cursor_y += chart_card_h + self.px(12.0);
        }

        // --- Provider Cards ---
        if shown_providers.is_empty() {
            let empty_h = self.px(78.0);
            add_rounded_box(
                c,
                &body_layers,
                pad,
                cursor_y,
                inner_w,
                empty_h,
                self.px(14.0),
                card_fill,
                Some(card_border),
            )?;
            let msg = gfx.text_brush_fitted(
                text.usage_no_active_clients,
                self.scale,
                12.0,
                false,
                ink,
                inner_w - self.px(24.0),
            )?;
            add_visual(
                c,
                &body_layers,
                &msg.brush.cast()?,
                pad + (inner_w - msg.width) * 0.5,
                cursor_y + (empty_h - msg.height) * 0.5,
                msg.width,
                msg.height,
            )?
            .SetOpacity(0.72)?;
            cursor_y += empty_h + self.px(8.0);
        } else {
            let now_unix = Utc::now().timestamp();
            for provider in shown_providers {
                let usage = self.snapshot.get(provider);
                let card_h = self.px(self.provider_card_logical_height(usage));
                self.draw_provider_card(
                    gfx,
                    &body_layers,
                    provider,
                    usage,
                    pad,
                    cursor_y,
                    inner_w,
                    card_h,
                    card_fill,
                    card_border,
                    light,
                    ink,
                    now_unix,
                )?;
                cursor_y += card_h + self.px(10.0);
            }
        }

        content.SetSize(Vector2::new(w, cursor_y.max(body_h)))?;
        self.max_scroll = (cursor_y - body_h).max(0.0);
        self.scroll_offset = self.scroll_offset.clamp(0.0, self.max_scroll);
        content.SetOffset(Vector3::new(0.0, -self.scroll_offset.round(), 0.0))?;
        viewport.Children()?.InsertAtTop(&content)?;
        layers.InsertAtTop(&viewport)?;
        self.scroll_visual = Some(content);

        // --- Footer (oldest reading age) ---
        let oldest_age = all_providers
            .iter()
            .filter_map(|&p| self.snapshot.get(p).age_minutes())
            .max();
        if let Some(minutes) = oldest_age {
            let status = format!("{} {minutes} min", text.usage_updated);
            let lbl = gfx.text_brush_sized(&status, self.scale, 10.5, false, ink)?;
            add_visual(
                c,
                &layers,
                &lbl.brush.cast()?,
                (w - lbl.width) * 0.5,
                h - footer_h + (footer_h - lbl.height) * 0.5,
                lbl.width,
                lbl.height,
            )?
            .SetOpacity(0.6)?;
        }

        if let Ok(prev) = self.target.Root()
            && let Ok(prev_container) = prev.cast::<ContainerVisual>()
        {
            self.target.SetRoot(&root)?;
            close_tree(&prev_container);
        } else {
            self.target.SetRoot(&root)?;
        }

        if animate && muelle_shell::system::animations_enabled() {
            let _ = animate_enter(gfx, &root, self.anchor.edge, self.px(10.0));
        }
        self.sync_cursors();
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Drawing a provider card combines layout coordinates, theme brushes, live quota, and timestamp"
    )]
    fn draw_provider_card(
        &self,
        gfx: &Gfx,
        layers: &VisualCollection,
        provider: Provider,
        usage: &ProviderUsage,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        card_fill: Color,
        card_border: Color,
        light: bool,
        ink: Ink,
        now_unix: i64,
    ) -> Result<()> {
        let c = &gfx.compositor;
        let text = strings::text();
        let [ar, ag, ab] = provider.accent_rgb();
        let accent = rgba(ar, ag, ab, 255);

        add_rounded_box(
            c,
            layers,
            x,
            y,
            w,
            h,
            self.px(14.0),
            card_fill,
            Some(card_border),
        )?;

        // Provider icon badge
        let badge = self.px(30.0);
        add_rounded_box(
            c,
            layers,
            x + self.px(12.0),
            y + self.px(11.0),
            badge,
            badge,
            self.px(9.0),
            rgba(ar, ag, ab, if light { 34 } else { 46 }),
            None,
        )?;
        if let Some(image) = usage::logo(provider) {
            let icon_size = self.px(18.0) as u32;
            let image_brush = gfx.icon_brush(image, icon_size)?;
            let brush: CompositionBrush =
                if !matches!(provider, Provider::Claude | Provider::Gemini) && light {
                    let tinted = c.CreateMaskBrush()?;
                    tinted.SetMask(&image_brush)?;
                    tinted.SetSource(&c.CreateColorBrushWithColor(rgba(27, 34, 45, 255))?)?;
                    tinted.cast()?
                } else {
                    image_brush.cast()?
                };
            add_visual(
                c,
                layers,
                &brush,
                x + self.px(12.0) + (badge - icon_size as f32) * 0.5,
                y + self.px(11.0) + (badge - icon_size as f32) * 0.5,
                icon_size as f32,
                icon_size as f32,
            )?;
        }

        let name_lbl = gfx.text_brush_sized(provider.name(), self.scale, 13.5, true, ink)?;
        add_visual(
            c,
            layers,
            &name_lbl.brush.cast()?,
            x + self.px(50.0),
            y + self.px(10.0),
            name_lbl.width,
            name_lbl.height,
        )?;

        if let Some(main) = usage.main_window() {
            let rem = remaining_percent(main.used_percent);
            let pacing = window_pacing(
                main.used_percent,
                main.minutes,
                main.resets_at.map(|r| r.timestamp()),
                now_unix,
            );

            // Subtitle (window title + optional pacing pill)
            let sub_lbl = gfx.text_brush_sized(&main.title(), self.scale, 11.0, false, ink)?;
            add_visual(
                c,
                layers,
                &sub_lbl.brush.cast()?,
                x + self.px(50.0),
                y + self.px(28.0),
                sub_lbl.width,
                sub_lbl.height,
            )?
            .SetOpacity(0.7)?;

            if self.detailed
                && let Some(p) = pacing
                && p.elapsed_percent >= 5
            {
                let fast = p.projected_percent > 105;
                let pace_txt = if fast {
                    text.usage_pace_fast
                } else {
                    text.usage_pace_ok
                };
                let (pr, pg, pb) = if fast { (245, 158, 11) } else { (34, 197, 94) };
                let plbl = gfx.text_brush_sized(pace_txt, self.scale, 9.5, true, ink)?;
                let pw = plbl.width + self.px(10.0);
                let ph = self.px(16.0);
                let px_pos = x + self.px(50.0) + sub_lbl.width + self.px(6.0);
                let py_pos = y + self.px(27.0);
                add_rounded_box(
                    c,
                    layers,
                    px_pos,
                    py_pos,
                    pw,
                    ph,
                    ph * 0.5,
                    rgba(pr, pg, pb, if light { 44 } else { 58 }),
                    None,
                )?;
                add_visual(
                    c,
                    layers,
                    &plbl.brush.cast()?,
                    px_pos + self.px(5.0),
                    py_pos + (ph - plbl.height) * 0.5,
                    plbl.width,
                    plbl.height,
                )?;
            }

            // Right-side dual readout: Remaining % (bold) + Used % (sub)
            let right_x = x + w - self.px(12.0);
            let rem_str = format!("{rem}% {}", text.usage_remaining);
            let rem_lbl = gfx.text_brush_sized(&rem_str, self.scale, 14.5, true, ink)?;
            add_visual(
                c,
                layers,
                &rem_lbl.brush.cast()?,
                right_x - rem_lbl.width,
                y + self.px(9.0),
                rem_lbl.width,
                rem_lbl.height,
            )?;

            let used_str = format!("{}% {}", main.used_percent, text.usage_used);
            let used_lbl = gfx.text_brush_sized(&used_str, self.scale, 10.5, false, ink)?;
            add_visual(
                c,
                layers,
                &used_lbl.brush.cast()?,
                right_x - used_lbl.width,
                y + self.px(28.0),
                used_lbl.width,
                used_lbl.height,
            )?
            .SetOpacity(0.68)?;

            // Main progress bar with elapsed-time pacing notch
            let bar_x = x + self.px(12.0);
            let bar_w = w - self.px(24.0);
            let bar_y = y + self.px(50.0);
            let bar_h = self.px(7.0);
            let track_color = if light {
                rgba(48, 66, 88, 36)
            } else {
                rgba(224, 236, 250, 40)
            };
            add_rounded_box(
                c,
                layers,
                bar_x,
                bar_y,
                bar_w,
                bar_h,
                bar_h * 0.5,
                track_color,
                None,
            )?;
            let fill_w = (bar_w * f32::from(main.used_percent) / 100.0).clamp(0.0, bar_w);
            let bar_color = if main.used_percent >= 95 {
                rgba(235, 76, 76, 255)
            } else if main.used_percent >= 80 {
                rgba(240, 162, 46, 255)
            } else {
                accent
            };
            if fill_w > 1.0 {
                add_rounded_box(
                    c,
                    layers,
                    bar_x,
                    bar_y,
                    fill_w,
                    bar_h,
                    bar_h * 0.5,
                    bar_color,
                    None,
                )?;
            }
            if self.detailed
                && let Some(p) = pacing
                && p.elapsed_percent > 0
                && p.elapsed_percent < 100
            {
                let notch_x = bar_x + bar_w * f32::from(p.elapsed_percent) / 100.0;
                let notch_color = if light {
                    rgba(20, 30, 44, 190)
                } else {
                    rgba(255, 255, 255, 220)
                };
                add_visual(
                    c,
                    layers,
                    &c.CreateColorBrushWithColor(notch_color)?.cast()?,
                    notch_x - 1.0,
                    bar_y - self.px(2.0),
                    2.0,
                    bar_h + self.px(4.0),
                )?;
            }

            // Reset countdown & exact clock time (+ burn-rate / projected pace in Detailed mode)
            let info_y = y + self.px(63.0);
            if self.detailed
                && let Some(p) = pacing
                && p.elapsed_percent >= 5
                && main.used_percent > 0
            {
                let total_secs = main.minutes.max(1) * 60;
                let elapsed_secs =
                    (total_secs as f32 * f32::from(p.elapsed_percent) / 100.0).max(60.0);
                let rate_per_hr = f32::from(main.used_percent) / (elapsed_secs / 3600.0);
                let pace_info = if p.projected_percent > 100 && main.used_percent < 100 {
                    let rem_pct = f32::from(100u8.saturating_sub(main.used_percent));
                    let eta_secs = ((rem_pct / rate_per_hr.max(0.1)) * 3600.0).round() as i64;
                    format!(
                        "~{}% · {rate_per_hr:.1}%/h · ETA {}",
                        p.projected_percent,
                        format_countdown(eta_secs)
                    )
                } else {
                    format!("~{}% · {rate_per_hr:.1}%/h", p.projected_percent)
                };
                let plbl =
                    gfx.text_brush_fitted(&pace_info, self.scale, 10.0, false, ink, bar_w * 0.54)?;
                add_visual(
                    c,
                    layers,
                    &plbl.brush.cast()?,
                    bar_x,
                    info_y,
                    plbl.width,
                    plbl.height,
                )?
                .SetOpacity(0.68)?;
            }
            if let Some(reset_str) = format_window_reset(main, now_unix, text.usage_resets) {
                let rlbl =
                    gfx.text_brush_fitted(&reset_str, self.scale, 10.5, false, ink, bar_w)?;
                add_visual(
                    c,
                    layers,
                    &rlbl.brush.cast()?,
                    right_x - rlbl.width,
                    info_y,
                    rlbl.width,
                    rlbl.height,
                )?
                .SetOpacity(0.74)?;
            }
            if usage.state == State::Unavailable
                || (usage.local_account.is_none() && usage.age_minutes().is_some_and(|m| m > 5))
            {
                let slbl = gfx.text_brush_sized(text.usage_stale, self.scale, 10.5, false, ink)?;
                add_visual(
                    c,
                    layers,
                    &slbl.brush.cast()?,
                    bar_x,
                    info_y,
                    slbl.width,
                    slbl.height,
                )?
                .SetOpacity(0.65)?;
            }

            // Secondary windows
            let mut sub_y = y + self.px(if self.detailed { 88.0 } else { 78.0 });
            let sub_step = self.px(if self.detailed { 38.0 } else { 24.0 });
            for secondary in usage.windows.iter().skip(1) {
                add_visual(
                    c,
                    layers,
                    &c.CreateColorBrushWithColor(card_border)?.cast()?,
                    bar_x,
                    sub_y - self.px(4.0),
                    bar_w,
                    1.0,
                )?;
                let srem = remaining_percent(secondary.used_percent);
                let left_txt =
                    format!("{} · {}% {}", secondary.title(), srem, text.usage_remaining);
                let llbl =
                    gfx.text_brush_fitted(&left_txt, self.scale, 11.0, true, ink, bar_w * 0.62)?;
                add_visual(
                    c,
                    layers,
                    &llbl.brush.cast()?,
                    bar_x,
                    sub_y,
                    llbl.width,
                    llbl.height,
                )?
                .SetOpacity(0.92)?;

                if let Some(reset_str) = format_window_reset(secondary, now_unix, text.usage_resets)
                {
                    let rlbl = gfx.text_brush_fitted(
                        &reset_str,
                        self.scale,
                        10.0,
                        false,
                        ink,
                        bar_w * 0.38,
                    )?;
                    add_visual(
                        c,
                        layers,
                        &rlbl.brush.cast()?,
                        right_x - rlbl.width,
                        sub_y + self.px(1.0),
                        rlbl.width,
                        rlbl.height,
                    )?
                    .SetOpacity(0.7)?;
                }

                if self.detailed {
                    let sb_y = sub_y + self.px(18.0);
                    let sb_h = self.px(5.0);
                    add_rounded_box(
                        c,
                        layers,
                        bar_x,
                        sb_y,
                        bar_w,
                        sb_h,
                        sb_h * 0.5,
                        track_color,
                        None,
                    )?;
                    let sfill =
                        (bar_w * f32::from(secondary.used_percent) / 100.0).clamp(0.0, bar_w);
                    if sfill > 1.0 {
                        add_rounded_box(
                            c,
                            layers,
                            bar_x,
                            sb_y,
                            sfill,
                            sb_h,
                            sb_h * 0.5,
                            rgba(ar, ag, ab, 215),
                            None,
                        )?;
                    }
                }
                sub_y += sub_step;
            }
        } else {
            let message = match usage.state {
                State::Loading => text.usage_loading,
                State::SignIn if provider == Provider::Claude => text.usage_claude_sign_in,
                State::SignIn if provider == Provider::Gemini => text.usage_gemini_sign_in,
                State::SignIn => text.usage_sign_in,
                State::Ready | State::Unavailable if usage.local_account.is_some() => {
                    text.usage_claude_sign_in
                }
                State::Ready | State::Unavailable => text.usage_unavailable,
            };
            for (idx, line) in message.lines().take(2).enumerate() {
                let lbl = gfx.text_brush_fitted(
                    line,
                    self.scale,
                    11.0,
                    false,
                    ink,
                    (w - self.px(64.0)).max(1.0),
                )?;
                add_visual(
                    c,
                    layers,
                    &lbl.brush.cast()?,
                    x + self.px(50.0),
                    y + self.px(30.0 + idx as f32 * 16.0),
                    lbl.width,
                    lbl.height,
                )?
                .SetOpacity(0.72)?;
            }
        }

        Ok(())
    }

    fn sync_cursors(&self) {
        let mut zones = Vec::with_capacity(self.header_hits.len() + self.body_hits.len());
        for (rect, _) in &self.header_hits {
            zones.push((*rect, HoverCursor::Hand));
        }
        let scroll = self.scroll_offset.round() as i32;
        for (rect, _) in &self.body_hits {
            let mapped = RECT {
                left: (rect.left + self.body_rect.left).max(self.body_rect.left),
                top: (rect.top + self.body_rect.top - scroll).max(self.body_rect.top),
                right: (rect.right + self.body_rect.left).min(self.body_rect.right),
                bottom: (rect.bottom + self.body_rect.top - scroll).min(self.body_rect.bottom),
            };
            if mapped.left < mapped.right && mapped.top < mapped.bottom {
                zones.push((mapped, HoverCursor::Hand));
            }
        }
        set_zones(self.hwnd, zones);
    }
}

impl Drop for AiUsagePopup {
    fn drop(&mut self) {
        crate::cursor::clear(self.hwnd);
        if let Ok(root) = self.target.Root() {
            let _ = self
                .target
                .SetRoot(None::<&windows::UI::Composition::Visual>);
            if let Ok(container) = root.cast::<ContainerVisual>() {
                close_tree(&container);
            }
        }
        let _ = self.target.Close();
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Direct2D weekly bar chart brush draws dimensions, scale, theme, accent, 7 weekday buckets, and peak index"
)]
fn draw_weekly_chart_brush(
    gfx: &Gfx,
    width: u32,
    height: u32,
    scale: f32,
    light: bool,
    accent: Color,
    weekly: &[u32; 7],
    peak_idx: Option<usize>,
) -> Result<CompositionSurfaceBrush> {
    let max_val = weekly.iter().copied().max().unwrap_or(0).max(1) as f32;
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;
    let top_pad = 10.0 * scale;
    let bot_pad = 4.0 * scale;
    let usable_h = (h - top_pad - bot_pad).max(1.0);
    let slot_w = w / 7.0;
    let bar_w = (slot_w * 0.44).clamp(10.0 * scale, 28.0 * scale);
    let radius = (bar_w * 0.35).min(6.0 * scale);

    gfx.draw_custom(width.max(1), height.max(1), |dc: &ID2D1DeviceContext| {
        unsafe {
            let grid_color = if light {
                d2d_rgba(30, 48, 70, 0.10)
            } else {
                d2d_rgba(235, 244, 255, 0.11)
            };
            let grid_brush = dc.CreateSolidColorBrush(&grid_color, None)?;
            for frac in [0.0f32, 0.5, 1.0] {
                let gy = top_pad + usable_h * frac;
                dc.DrawLine(
                    Vector2 { X: 0.0, Y: gy },
                    Vector2 { X: w, Y: gy },
                    &grid_brush,
                    1.0,
                    None,
                );
            }
            let normal_color = d2d_rgba(
                accent.R,
                accent.G,
                accent.B,
                if light { 0.48 } else { 0.55 },
            );
            let peak_color = d2d_rgba(accent.R, accent.G, accent.B, 0.96);
            let empty_color = if light {
                d2d_rgba(30, 48, 70, 0.08)
            } else {
                d2d_rgba(235, 244, 255, 0.09)
            };
            let normal_brush = dc.CreateSolidColorBrush(&normal_color, None)?;
            let peak_brush = dc.CreateSolidColorBrush(&peak_color, None)?;
            let empty_brush = dc.CreateSolidColorBrush(&empty_color, None)?;

            for (idx, &val) in weekly.iter().enumerate() {
                let cx = idx as f32 * slot_w + slot_w * 0.5;
                let left = cx - bar_w * 0.5;
                let right = cx + bar_w * 0.5;
                let bottom = h - bot_pad;
                let is_peak = peak_idx == Some(idx) && val > 0;
                let bh = if val == 0 {
                    (4.0 * scale).min(usable_h)
                } else {
                    ((val as f32 / max_val) * usable_h).max(6.0 * scale)
                };
                let top = bottom - bh;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left,
                        top,
                        right,
                        bottom,
                    },
                    radiusX: radius,
                    radiusY: radius,
                };
                let brush = if val == 0 {
                    &empty_brush
                } else if is_peak {
                    &peak_brush
                } else {
                    &normal_brush
                };
                dc.FillRoundedRectangle(&rr, brush);
                if is_peak {
                    let dot_r = 2.8 * scale;
                    dc.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: Vector2 {
                                X: cx,
                                Y: (top - 5.0 * scale).max(dot_r + 1.0),
                            },
                            radiusX: dot_r,
                            radiusY: dot_r,
                        },
                        &peak_brush,
                    );
                }
            }
        }
        Ok(())
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "Direct2D bar chart brush draws dimensions, scale, theme, accent, 24 hourly buckets, and peak index"
)]
fn draw_hourly_chart_brush(
    gfx: &Gfx,
    width: u32,
    height: u32,
    scale: f32,
    light: bool,
    accent: Color,
    hourly: &[u32; 24],
    peak_idx: Option<usize>,
) -> Result<CompositionSurfaceBrush> {
    let max_val = hourly.iter().copied().max().unwrap_or(0).max(1) as f32;
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;
    let top_pad = 10.0 * scale;
    let bot_pad = 4.0 * scale;
    let usable_h = (h - top_pad - bot_pad).max(1.0);
    let slot_w = w / 24.0;
    let bar_w = (slot_w * 0.62).max(2.0);
    let radius = (bar_w * 0.45).min(4.0 * scale);

    gfx.draw_custom(width.max(1), height.max(1), |dc: &ID2D1DeviceContext| {
        unsafe {
            let grid_color = if light {
                d2d_rgba(30, 48, 70, 0.10)
            } else {
                d2d_rgba(235, 244, 255, 0.11)
            };
            let grid_brush = dc.CreateSolidColorBrush(&grid_color, None)?;
            for frac in [0.0f32, 0.5, 1.0] {
                let gy = top_pad + usable_h * frac;
                dc.DrawLine(
                    Vector2 { X: 0.0, Y: gy },
                    Vector2 { X: w, Y: gy },
                    &grid_brush,
                    1.0,
                    None,
                );
            }

            let normal_color = d2d_rgba(
                accent.R,
                accent.G,
                accent.B,
                if light { 0.42 } else { 0.48 },
            );
            let peak_color = d2d_rgba(accent.R, accent.G, accent.B, 0.96);
            let empty_color = if light {
                d2d_rgba(30, 48, 70, 0.08)
            } else {
                d2d_rgba(235, 244, 255, 0.09)
            };
            let normal_brush = dc.CreateSolidColorBrush(&normal_color, None)?;
            let peak_brush = dc.CreateSolidColorBrush(&peak_color, None)?;
            let empty_brush = dc.CreateSolidColorBrush(&empty_color, None)?;

            for (idx, &val) in hourly.iter().enumerate() {
                let cx = idx as f32 * slot_w + slot_w * 0.5;
                let left = cx - bar_w * 0.5;
                let right = cx + bar_w * 0.5;
                let bottom = h - bot_pad;
                let is_peak = peak_idx == Some(idx) && val > 0;
                let bh = if val == 0 {
                    (3.0 * scale).min(usable_h)
                } else {
                    ((val as f32 / max_val) * usable_h).max(5.0 * scale)
                };
                let top = bottom - bh;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left,
                        top,
                        right,
                        bottom,
                    },
                    radiusX: radius,
                    radiusY: radius,
                };
                let brush = if val == 0 {
                    &empty_brush
                } else if is_peak {
                    &peak_brush
                } else {
                    &normal_brush
                };
                dc.FillRoundedRectangle(&rr, brush);

                if is_peak {
                    let dot_r = 2.6 * scale;
                    dc.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: Vector2 {
                                X: cx,
                                Y: (top - 5.0 * scale).max(dot_r + 1.0),
                            },
                            radiusX: dot_r,
                            radiusY: dot_r,
                        },
                        &peak_brush,
                    );
                }
            }
        }
        Ok(())
    })
}

fn draw_trend_chart_brush(
    gfx: &Gfx,
    width: u32,
    height: u32,
    scale: f32,
    light: bool,
    accent: Color,
    points: &[(i64, u8)],
) -> Result<CompositionSurfaceBrush> {
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;
    let pad_y = 8.0 * scale;
    let pad_x = 4.0 * scale;
    let usable_w = (w - 2.0 * pad_x).max(1.0);
    let usable_h = (h - 2.0 * pad_y).max(1.0);

    gfx.draw_custom(width.max(1), height.max(1), |dc: &ID2D1DeviceContext| {
        unsafe {
            let grid_color = if light {
                d2d_rgba(30, 48, 70, 0.10)
            } else {
                d2d_rgba(235, 244, 255, 0.11)
            };
            let grid_brush = dc.CreateSolidColorBrush(&grid_color, None)?;
            for frac in [0.0f32, 0.5, 1.0] {
                let gy = pad_y + usable_h * frac;
                dc.DrawLine(
                    Vector2 { X: 0.0, Y: gy },
                    Vector2 { X: w, Y: gy },
                    &grid_brush,
                    1.0,
                    None,
                );
            }

            if points.is_empty() {
                return Ok(());
            }

            let line_brush =
                dc.CreateSolidColorBrush(&d2d_rgba(accent.R, accent.G, accent.B, 0.96), None)?;
            let fill_brush = dc.CreateSolidColorBrush(
                &d2d_rgba(
                    accent.R,
                    accent.G,
                    accent.B,
                    if light { 0.18 } else { 0.22 },
                ),
                None,
            )?;

            let coords: Vec<Vector2> = if points.len() == 1 {
                let y = pad_y + usable_h * (1.0 - f32::from(points[0].1) / 100.0);
                vec![
                    Vector2 { X: pad_x, Y: y },
                    Vector2 {
                        X: pad_x + usable_w,
                        Y: y,
                    },
                ]
            } else {
                let count = (points.len() - 1) as f32;
                points
                    .iter()
                    .enumerate()
                    .map(|(i, &(_, pct))| Vector2 {
                        X: pad_x + (i as f32 / count) * usable_w,
                        Y: pad_y + usable_h * (1.0 - f32::from(pct.min(100)) / 100.0),
                    })
                    .collect()
            };

            // Area fill polygon under the curve
            if let Ok(factory) = dc.GetFactory()
                && let Ok(geo) = factory.CreatePathGeometry()
                && let Ok(sink) = geo.Open()
            {
                let base_y = h - pad_y;
                sink.BeginFigure(
                    Vector2 {
                        X: coords[0].X,
                        Y: base_y,
                    },
                    D2D1_FIGURE_BEGIN_FILLED,
                );
                for &pt in &coords {
                    sink.AddLine(pt);
                }
                if let Some(&last) = coords.last() {
                    sink.AddLine(Vector2 {
                        X: last.X,
                        Y: base_y,
                    });
                }
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                if sink.Close().is_ok() {
                    dc.FillGeometry(&geo, &fill_brush, None);
                }
            }

            // Crisp curve segments
            let stroke = (2.0 * scale).max(1.5);
            for pair in coords.windows(2) {
                dc.DrawLine(pair[0], pair[1], &line_brush, stroke, None);
            }

            // Terminal marker dot
            if let Some(&last) = coords.last() {
                let r = 3.2 * scale;
                dc.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: last,
                        radiusX: r,
                        radiusY: r,
                    },
                    &line_brush,
                );
            }
        }
        Ok(())
    })
}

fn d2d_rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a,
    }
}

fn format_window_reset(window: &Window, now_unix: i64, prefix: &str) -> Option<String> {
    let reset = window.resets_at?;
    let secs = (reset.timestamp() - now_unix).max(0);
    let countdown = format_countdown(secs);
    let clock = window.reset_text()?;
    Some(format!("{prefix} {countdown} · {clock}"))
}

#[must_use]
pub fn format_countdown(secs: i64) -> String {
    let total_mins = (secs.max(0) + 30) / 60;
    let days = total_mins / (24 * 60);
    let hours = (total_mins % (24 * 60)) / 60;
    let mins = total_mins % 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

#[must_use]
pub fn format_hour_range(hour: u8) -> String {
    let h = hour % 24;
    let next = (h + 1) % 24;
    format!("{h:02}:00–{next:02}:00")
}

fn format_short_time(unix_secs: i64) -> String {
    DateTime::<Utc>::from_timestamp(unix_secs, 0)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%d/%m %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

fn rect_i(x: f32, y: f32, w: f32, h: f32) -> RECT {
    RECT {
        left: x.round() as i32,
        top: y.round() as i32,
        right: (x + w).round() as i32,
        bottom: (y + h).round() as i32,
    }
}

fn contains(r: RECT, pt: POINT) -> bool {
    pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
}

fn animate_enter(gfx: &Gfx, root: &ContainerVisual, edge: PopupEdge, distance: f32) -> Result<()> {
    let c = &gfx.compositor;
    let dur = Duration::from_millis(210);
    let (dx, dy) = match edge {
        PopupEdge::Above => (0.0, distance),
        PopupEdge::Below => (0.0, -distance),
        PopupEdge::RightOf => (-distance, 0.0),
        PopupEdge::LeftOf => (distance, 0.0),
    };
    let ease =
        c.CreateCubicBezierEasingFunction(Vector2::new(0.16, 1.0), Vector2::new(0.3, 1.0))?;
    let offset = c.CreateVector3KeyFrameAnimation()?;
    offset.InsertKeyFrame(0.0, Vector3::new(dx, dy, 0.0))?;
    offset.InsertKeyFrameWithEasingFunction(1.0, Vector3::new(0.0, 0.0, 0.0), &ease)?;
    offset.SetDuration(dur.into())?;

    let fade = c.CreateScalarKeyFrameAnimation()?;
    fade.InsertKeyFrame(0.0, 0.0)?;
    fade.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
    fade.SetDuration(dur.into())?;

    root.StartAnimation(&windows::core::HSTRING::from("Offset"), &offset)?;
    root.StartAnimation(&windows::core::HSTRING::from("Opacity"), &fade)?;
    Ok(())
}

fn compute_desired_size(
    anchor: PopupAnchor,
    scale: f32,
    detailed: bool,
    selected_provider: Option<Provider>,
    snapshot: &Snapshot,
    active: ActiveProviders,
    history: &AiUsageHistoryStore,
) -> (i32, i32) {
    let logical_w = if detailed {
        DETAILED_WIDTH
    } else {
        COMPACT_WIDTH
    };
    let screen_w = (anchor.screen.right - anchor.screen.left)
        .saturating_sub((2.0 * SCREEN_MARGIN * scale).round() as i32)
        .max(240);
    let width = ((logical_w * scale).round() as i32).min(screen_w);

    let visible_active = snapshot.visible_providers(active);
    let all_providers: Vec<Provider> = Provider::ALL
        .into_iter()
        .filter(|&p| {
            visible_active.has(p)
                || !snapshot.get(p).windows.is_empty()
                || (detailed && history.last_readings.contains_key(p.id()))
        })
        .collect();
    let shown: Vec<Provider> = match selected_provider {
        Some(sel) if all_providers.contains(&sel) => vec![sel],
        _ => all_providers.clone(),
    };
    let mut body_logical = 4.0;
    if detailed {
        if all_providers.len() >= 2 {
            body_logical += 34.0;
        }
        body_logical += 68.0 + 10.0 + 152.0 + 12.0;
    }
    if shown.is_empty() {
        body_logical += 88.0;
    } else {
        for &provider in &shown {
            body_logical += provider_card_height(snapshot.get(provider), detailed) + 10.0;
        }
    }
    body_logical += 6.0;
    let total_logical = HEADER_HEIGHT + body_logical + FOOTER_HEIGHT + 8.0;
    let max_h = anchor
        .max_height(
            (GAP_FROM_ANCHOR * scale).round() as i32,
            (SCREEN_MARGIN * scale).round() as i32,
        )
        .min(((anchor.screen.bottom - anchor.screen.top) as f32 * 0.84) as i32)
        .max((200.0 * scale).round() as i32);
    let height = ((total_logical * scale).round() as i32).clamp(180, max_h);
    (width, height)
}

fn provider_card_height(usage: &ProviderUsage, detailed: bool) -> f32 {
    if usage.main_window().is_none() {
        return 72.0;
    }
    let extra_windows = usage.windows.len().saturating_sub(1) as f32;
    if detailed {
        94.0 + extra_windows * 38.0
    } else {
        78.0 + extra_windows * 24.0
    }
}

fn create_window(bounds: RECT) -> Result<HWND> {
    static CLASS: OnceLock<()> = OnceLock::new();
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = w!("MuelleAiUsagePopup");
        CLASS.get_or_init(|| {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: class,
                ..Default::default()
            });
        });
        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class,
            w!("Muelle AI Usage"),
            WS_POPUP,
            bounds.left,
            bounds.top,
            (bounds.right - bounds.left).max(1),
            (bounds.bottom - bounds.top).max(1),
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let enable = BOOL::from(true);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_HOSTBACKDROPBRUSH,
            (&raw const enable).cast(),
            size_of::<BOOL>() as u32,
        );
        let border_none = COLORREF(0xffff_fffe);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&raw const border_none).cast(),
            size_of::<COLORREF>() as u32,
        );
        Ok(hwnd)
    }
}

fn close_tree(root: &ContainerVisual) {
    fn close(visual: &Visual) {
        if let Ok(container) = visual.cast::<ContainerVisual>()
            && let Ok(collection) = container.Children()
        {
            let children: Vec<_> = (&collection).into_iter().collect();
            let _ = collection.RemoveAll();
            for child in children {
                close(&child);
            }
        }
        if let Ok(sprite) = visual.cast::<SpriteVisual>()
            && let Ok(brush) = sprite.Brush()
        {
            let _ = sprite.SetBrush(None::<&CompositionBrush>);
            if let Ok(surface_brush) = brush.cast::<CompositionSurfaceBrush>()
                && let Ok(surface) = surface_brush.Surface()
                && let Ok(drawing) = surface.cast::<CompositionDrawingSurface>()
            {
                let _ = drawing.Close();
            }
            let _ = brush.Close();
        }
        let _ = visual.Close();
    }
    if let Ok(visual) = root.cast::<Visual>() {
        close(&visual);
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            crate::cursor::refresh(hwnd);
        }
        WM_SETCURSOR => {
            if let Some(res) = handle_set_cursor(hwnd, l) {
                return res;
            }
        }
        WM_LBUTTONDOWN => return LRESULT(0),
        WM_LBUTTONUP => {
            let main =
                HWND(crate::app::MAIN_WINDOW.load(std::sync::atomic::Ordering::Relaxed) as *mut _);
            unsafe {
                let _ = PostMessageW(Some(main), POPUP_EVENT, WPARAM(hwnd.0 as usize), l);
            }
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let delta = ((w.0 >> 16) as u16) as i16;
            let main =
                HWND(crate::app::MAIN_WINDOW.load(std::sync::atomic::Ordering::Relaxed) as *mut _);
            unsafe {
                let _ = PostMessageW(
                    Some(main),
                    POPUP_WHEEL,
                    WPARAM(hwnd.0 as usize),
                    LPARAM(isize::from(delta)),
                );
            }
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countdown_and_hour_range_format_cleanly() {
        assert_eq!(format_countdown(0), "0m");
        assert_eq!(format_countdown(45 * 60), "45m");
        assert_eq!(format_countdown(3 * 3600 + 18 * 60), "3h 18m");
        assert_eq!(format_countdown(2 * 86400 + 5 * 3600), "2d 5h");

        assert_eq!(format_hour_range(0), "00:00–01:00");
        assert_eq!(format_hour_range(14), "14:00–15:00");
        assert_eq!(format_hour_range(23), "23:00–00:00");
    }
}
