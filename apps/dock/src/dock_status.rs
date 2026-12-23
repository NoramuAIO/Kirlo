//! Glass status capsules (`MuelleDockStatus`) rendered in the Dock corners or inside
//! the Dock bar when status items are moved off the top Menu Bar.

use std::sync::OnceLock;

use anyhow::Result;
use muelle_config::{DockStatusItemsConfig, DockWidgetPosition, StatusItemPlacement};
use muelle_shell::{
    status::{Network, Volume},
    system::Battery,
};
use windows::{
    UI::Composition::{
        CompositionBrush, CompositionDrawingSurface, CompositionSurfaceBrush, ContainerVisual,
        Desktop::DesktopWindowTarget, SpriteVisual, Visual,
    },
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute},
        System::{LibraryLoader::GetModuleHandleW, WinRT::Composition::ICompositorDesktopInterop},
        UI::{
            Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW,
                HWND_TOPMOST, IDC_ARROW, LoadCursorW, MA_NOACTIVATE, RegisterClassW,
                SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowLongPtrW,
                SetWindowPos, ShowWindow, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
                WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WNDCLASSW,
                WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                WS_POPUP,
            },
        },
    },
    core::{BOOL, Interface, w},
};
use windows_numerics::{Vector2, Vector3};

use crate::{
    cursor::{HoverCursor, handle_set_cursor, set_zones},
    gfx::{Gfx, Ink, LabelBrush},
    menubar::glyph,
    scene::DockStyle,
    strings::Strings,
    weather::Placement,
};

const WM_MOUSELEAVE: u32 = 0x02A3;

pub const EVENT_ENTER: usize = 1;
pub const EVENT_LEAVE: usize = 0;
pub const EVENT_LEFT_CLICK: usize = 2;
pub const EVENT_RIGHT_CLICK: usize = 3;
pub const EVENT_WHEEL: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusItemKind {
    Widgets,
    Search,
    TaskView,
    Battery,
    Bluetooth,
    Network,
    Sound,
    ControlCenter,
    Notifications,
    AiUsage,
}

impl StatusItemKind {
    pub const ALL: [Self; 10] = [
        Self::Widgets,
        Self::Search,
        Self::TaskView,
        Self::AiUsage,
        Self::Battery,
        Self::Bluetooth,
        Self::Network,
        Self::Sound,
        Self::ControlCenter,
        Self::Notifications,
    ];

    #[must_use]
    pub const fn placement(self, cfg: DockStatusItemsConfig) -> StatusItemPlacement {
        match self {
            Self::ControlCenter => cfg.control_center,
            Self::Sound => cfg.sound,
            Self::Network => cfg.network,
            Self::Bluetooth => cfg.bluetooth,
            Self::Battery => cfg.battery,
            Self::Notifications => cfg.notifications,
            Self::Search => cfg.search,
            Self::TaskView => cfg.task_view,
            Self::Widgets => cfg.widgets,
            Self::AiUsage => cfg.ai_usage,
        }
    }

    pub fn set_placement(self, cfg: &mut DockStatusItemsConfig, val: StatusItemPlacement) {
        match self {
            Self::ControlCenter => cfg.control_center = val,
            Self::Sound => cfg.sound = val,
            Self::Network => cfg.network = val,
            Self::Bluetooth => cfg.bluetooth = val,
            Self::Battery => cfg.battery = val,
            Self::Notifications => cfg.notifications = val,
            Self::Search => cfg.search = val,
            Self::TaskView => cfg.task_view = val,
            Self::Widgets => cfg.widgets = val,
            Self::AiUsage => cfg.ai_usage = val,
        }
    }

    #[must_use]
    pub const fn label(self, t: &Strings) -> &'static str {
        match self {
            Self::ControlCenter => t.dock_status_control_center,
            Self::Sound => t.dock_status_sound,
            Self::Network => t.dock_status_network,
            Self::Bluetooth => t.dock_status_bluetooth,
            Self::Battery => t.dock_status_battery,
            Self::Notifications => t.dock_status_notifications,
            Self::Search => t.dock_status_search,
            Self::TaskView => t.dock_status_task_view,
            Self::Widgets => t.dock_status_widgets,
            Self::AiUsage => t.dock_status_ai_usage,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatusSnapshot {
    pub network: Network,
    pub volume: Option<Volume>,
    pub bluetooth_on: bool,
    pub battery: Option<Battery>,
    pub ai_usage_enabled: bool,
    pub ai_usage_percent: Option<u8>,
    pub ai_usage_accent: Option<[u8; 3]>,
}

impl Default for StatusSnapshot {
    fn default() -> Self {
        Self {
            network: Network::Offline,
            volume: None,
            bluetooth_on: false,
            battery: None,
            ai_usage_enabled: true,
            ai_usage_percent: None,
            ai_usage_accent: None,
        }
    }
}

#[must_use]
pub fn items_for_slot(
    cfg: DockStatusItemsConfig,
    pos: DockWidgetPosition,
    snap: StatusSnapshot,
) -> Vec<StatusItemKind> {
    StatusItemKind::ALL
        .into_iter()
        .filter(|kind| {
            kind.placement(cfg).dock_position() == Some(pos)
                && (*kind != StatusItemKind::Battery || snap.battery.is_some())
                && (*kind != StatusItemKind::AiUsage || snap.ai_usage_enabled)
        })
        .collect()
}

/// Along-axis length of a single status capsule slot in pixels (`0.0` when empty).
#[must_use]
pub fn slot_length_for(
    cfg: DockStatusItemsConfig,
    pos: DockWidgetPosition,
    snap: StatusSnapshot,
    icon: f32,
    scale: f32,
) -> f32 {
    let items = items_for_slot(cfg, pos, snap);
    if items.is_empty() {
        return 0.0;
    }
    let item_span = (icon * 0.68).clamp(24.0 * scale, 34.0 * scale);
    let gap = (4.0 * scale).round();
    let pad = (6.0 * scale).round();
    (2.0 * pad + items.len() as f32 * item_span + (items.len() - 1) as f32 * gap).round()
}

#[must_use]
pub fn slot_lengths(
    cfg: DockStatusItemsConfig,
    snap: StatusSnapshot,
    icon: f32,
    scale: f32,
) -> [f32; 4] {
    [
        slot_length_for(cfg, DockWidgetPosition::FarLeft, snap, icon, scale),
        slot_length_for(cfg, DockWidgetPosition::DockLeft, snap, icon, scale),
        slot_length_for(cfg, DockWidgetPosition::DockRight, snap, icon, scale),
        slot_length_for(cfg, DockWidgetPosition::FarRight, snap, icon, scale),
    ]
}

#[derive(Clone, Copy, PartialEq)]
pub struct Key {
    pub slot: usize,
    pub placement: Placement,
    pub screen: RECT,
    pub style: DockStyle,
    pub scale: f32,
    pub snap: StatusSnapshot,
    pub revision: u64,
}

impl Key {
    pub fn visible_bounds(self) -> Option<RECT> {
        let visible = RECT {
            left: self.placement.bounds.left.max(self.screen.left),
            top: self.placement.bounds.top.max(self.screen.top),
            right: self.placement.bounds.right.min(self.screen.right),
            bottom: self.placement.bounds.bottom.min(self.screen.bottom),
        };
        (visible.left < visible.right && visible.top < visible.bottom).then_some(visible)
    }

    pub fn same_surface(self, other: Self) -> bool {
        let a = self.placement.bounds;
        let b = other.placement.bounds;
        self.slot == other.slot
            && a.right - a.left == b.right - b.left
            && a.bottom - a.top == b.bottom - b.top
            && self.placement.edge == other.placement.edge
            && self.placement.standalone == other.placement.standalone
            && self.style == other.style
            && self.scale == other.scale
            && self.snap == other.snap
            && self.revision == other.revision
    }
}

pub struct StatusCapsule {
    hwnd: HWND,
    target: DesktopWindowTarget,
    pub key: Key,
    pub items: Vec<StatusItemKind>,
    item_rects: Vec<RECT>,
    applied_rect: RECT,
}

impl StatusCapsule {
    pub fn new(gfx: &Gfx, key: Key, items: Vec<StatusItemKind>) -> Result<Self> {
        let (root, item_rects) = build_surface(gfx, key, &items)?;
        let visible = key
            .visible_bounds()
            .ok_or_else(|| anyhow::anyhow!("dock status capsule outside monitor"))?;
        let hwnd = create_window(visible, key.slot)?;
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
        let view = Self {
            hwnd,
            target,
            key,
            items,
            item_rects,
            applied_rect: visible,
        };
        view.target.SetRoot(&root)?;
        view.sync_cursors();
        view.crop(key)?;
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(view)
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn track_after_menu(&self, track: bool) {
        // SAFETY: Updates GWLP_USERDATA hover bit and optionally arms TME_LEAVE on our own HWND.
        unsafe {
            let slot_bits = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) & !0xff;
            if track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.hwnd,
                    dwHoverTime: 0,
                };
                if TrackMouseEvent(&mut tme).is_ok() {
                    SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, slot_bits | 1);
                } else {
                    SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, slot_bits);
                }
            } else {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, slot_bits);
            }
        }
    }

    pub fn item_at(&self, local_pt: POINT) -> Option<(usize, StatusItemKind)> {
        self.item_rects.iter().enumerate().find_map(|(idx, r)| {
            (local_pt.x >= r.left
                && local_pt.x < r.right
                && local_pt.y >= r.top
                && local_pt.y < r.bottom)
                .then(|| self.items.get(idx).copied().map(|kind| (idx, kind)))?
        })
    }

    pub fn item_screen_rect(&self, index: usize) -> Option<RECT> {
        let local = self.item_rects.get(index)?;
        let base = self.key.placement.bounds;
        Some(RECT {
            left: base.left + local.left,
            top: base.top + local.top,
            right: base.left + local.right,
            bottom: base.top + local.bottom,
        })
    }

    pub fn update(&mut self, gfx: &Gfx, key: Key, items: Vec<StatusItemKind>) -> Result<()> {
        if !self.key.same_surface(key) || self.items != items {
            let (next_root, rects) = build_surface(gfx, key, &items)?;
            let previous = self.target.Root()?.cast()?;
            self.target.SetRoot(&next_root)?;
            close_tree(&previous);
            self.key = key;
            self.items = items;
            self.item_rects = rects;
            self.sync_cursors();
        }
        self.reposition(key)
    }

    pub fn reposition(&mut self, key: Key) -> Result<()> {
        let Some(visible) = key.visible_bounds() else {
            return Ok(());
        };
        self.key = key;
        if visible != self.applied_rect {
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    visible.left,
                    visible.top,
                    visible.right - visible.left,
                    visible.bottom - visible.top,
                    SWP_NOACTIVATE,
                );
            }
            self.applied_rect = visible;
            self.crop(key)?;
        }
        Ok(())
    }

    pub fn raise(&self) {
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub fn refresh_backdrops(&self, gfx: &Gfx) -> Result<()> {
        gfx.refresh_backdrops(&self.target.Root()?.cast()?)?;
        Ok(())
    }

    fn sync_cursors(&self) {
        let zones = self
            .item_rects
            .iter()
            .map(|r| (*r, HoverCursor::Hand))
            .collect();
        set_zones(self.hwnd, zones);
    }

    fn crop(&self, key: Key) -> Result<()> {
        let root = self.target.Root()?.cast::<ContainerVisual>()?;
        let Some(visible) = key.visible_bounds() else {
            return Ok(());
        };
        root.SetOffset(Vector3::new(
            (key.placement.bounds.left - visible.left) as f32,
            (key.placement.bounds.top - visible.top) as f32,
            0.0,
        ))
        .map_err(Into::into)
    }
}

impl Drop for StatusCapsule {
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
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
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

fn item_brush(
    gfx: &Gfx,
    kind: StatusItemKind,
    snap: StatusSnapshot,
    scale: f32,
    ink: Ink,
) -> Result<LabelBrush> {
    let icon_scale = (scale * 0.92).max(0.6);
    match kind {
        StatusItemKind::ControlCenter => gfx.control_center_brush(icon_scale, ink),
        StatusItemKind::Sound => {
            let ch = match snap.volume {
                Some(v) if v.muted || v.percent == 0 => glyph::MUTE,
                Some(v) => glyph::VOLUME[(usize::from(v.percent) / 34).min(3)],
                None => glyph::MUTE,
            };
            gfx.glyph_brush(&[(ch, 1.0)], icon_scale, ink)
        }
        StatusItemKind::Network => match snap.network {
            Network::Wifi { bars, has_internet } => {
                gfx.wifi_brush(bars, has_internet, icon_scale, ink)
            }
            Network::Ethernet => gfx.glyph_brush(&[(glyph::ETHERNET, 1.0)], icon_scale, ink),
            Network::Airplane => gfx.glyph_brush(&[(glyph::AIRPLANE, 1.0)], icon_scale, ink),
            Network::Offline => gfx.glyph_brush(&[(glyph::OFFLINE, 1.0)], icon_scale, ink),
        },
        StatusItemKind::Bluetooth => {
            let alpha = if snap.bluetooth_on { 1.0 } else { 0.45 };
            gfx.glyph_brush(&[(glyph::BLUETOOTH, alpha)], icon_scale, ink)
        }
        StatusItemKind::Battery => {
            if let Some(b) = snap.battery {
                gfx.battery_brush(b.percent, b.charging, b.saver, icon_scale, ink)
            } else {
                gfx.glyph_brush(&[('\u{E83F}', 0.8)], icon_scale, ink)
            }
        }
        StatusItemKind::Notifications => {
            gfx.glyph_brush(&[(glyph::NOTIFICATIONS, 1.0)], icon_scale, ink)
        }
        StatusItemKind::Search => gfx.glyph_brush(&[(glyph::SEARCH, 1.0)], icon_scale, ink),
        StatusItemKind::TaskView => gfx.glyph_brush(&[(glyph::TASK_VIEW, 1.0)], icon_scale, ink),
        StatusItemKind::Widgets => gfx.glyph_brush(&[(glyph::WIDGETS, 1.0)], icon_scale, ink),
        StatusItemKind::AiUsage => {
            let [r, g, b] = snap.ai_usage_accent.unwrap_or([111, 146, 255]);
            gfx.usage_ring(
                snap.ai_usage_percent,
                icon_scale,
                windows::UI::Color {
                    A: 255,
                    R: r,
                    G: g,
                    B: b,
                },
            )
        }
    }
}

fn build_surface(
    gfx: &Gfx,
    key: Key,
    items: &[StatusItemKind],
) -> Result<(ContainerVisual, Vec<RECT>)> {
    let r = key.placement.bounds;
    let width = (r.right - r.left).max(1) as f32;
    let height = (r.bottom - r.top).max(1) as f32;
    let style = key.style;
    let theme = style.theme();
    let ink = if style.prefers_dark_ink() {
        Ink::Dark
    } else {
        Ink::Light
    };
    let root = gfx.compositor.CreateContainerVisual()?;
    root.SetSize(Vector2::new(width, height))?;

    if key.placement.standalone {
        let radius = style.corner_radius(height.min(width), key.scale);
        let pod = theme.dock_capsule(
            gfx,
            Vector2::new(width, height),
            radius,
            key.scale,
            key.placement.edge,
        )?;
        root.Children()?.InsertAtTop(&pod)?;
    }

    let mut rects = Vec::with_capacity(items.len());
    if items.is_empty() {
        return Ok((root, rects));
    }
    let children = root.Children()?;
    let vertical = key.placement.edge.is_vertical();
    let pad = if key.placement.standalone {
        (10.0 * key.scale).min(width.min(height) * 0.22)
    } else {
        (4.0 * key.scale).round()
    };
    let gap = (4.0 * key.scale).round();
    let count = items.len() as f32;
    let total_along = if vertical { height } else { width };
    let usable_along = (total_along - 2.0 * pad - gap * (count - 1.0)).max(count);
    let cell_along = usable_along / count;
    let cross_span = if vertical { width } else { height };

    for (idx, &kind) in items.iter().enumerate() {
        let pos_along = pad + idx as f32 * (cell_along + gap);
        let rect = if vertical {
            RECT {
                left: 0,
                top: pos_along.round() as i32,
                right: cross_span.round() as i32,
                bottom: (pos_along + cell_along).round() as i32,
            }
        } else {
            RECT {
                left: pos_along.round() as i32,
                top: 0,
                right: (pos_along + cell_along).round() as i32,
                bottom: cross_span.round() as i32,
            }
        };
        rects.push(rect);

        if let Ok(lbl) = item_brush(gfx, kind, key.snap, key.scale, ink) {
            let bw = (rect.right - rect.left) as f32;
            let bh = (rect.bottom - rect.top) as f32;
            let sprite = gfx.compositor.CreateSpriteVisual()?;
            sprite.SetBrush(&lbl.brush.cast::<CompositionBrush>()?)?;
            sprite.SetSize(Vector2::new(lbl.width, lbl.height))?;
            sprite.SetOffset(Vector3::new(
                rect.left as f32 + (bw - lbl.width) * 0.5,
                rect.top as f32 + (bh - lbl.height) * 0.5,
                0.0,
            ))?;
            sprite.SetOpacity(0.94)?;
            children.InsertAtTop(&sprite)?;
        }
    }

    Ok((root, rects))
}

fn create_window(r: RECT, slot: usize) -> Result<HWND> {
    static CLASS: OnceLock<()> = OnceLock::new();
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = w!("MuelleDockStatus");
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
            w!("DockStatus"),
            WS_POPUP,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (slot as isize) << 8);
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

pub fn pack_signal(event_kind: usize, point: POINT, extra: i16) -> usize {
    let x = point.x as i16 as u16 as usize;
    let y = point.y as i16 as u16 as usize;
    let ex = extra as u16 as usize;
    (event_kind & 0xff) | (x << 8) | (y << 24) | (ex << 40)
}

pub fn unpack_signal(w: usize) -> (usize, POINT, i16) {
    let event_kind = w & 0xff;
    let x = ((w >> 8) & 0xffff) as u16 as i16 as i32;
    let y = ((w >> 24) & 0xffff) as u16 as i16 as i32;
    let extra = ((w >> 40) & 0xffff) as u16 as i16;
    (event_kind, POINT { x, y }, extra)
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let point = POINT {
        x: (l.0 as u32 & 0xffff) as i16 as i32,
        y: ((l.0 as u32 >> 16) & 0xffff) as i16 as i32,
    };
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            crate::cursor::refresh(hwnd);
            unsafe {
                let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
                if data & 1 == 0 {
                    let mut tracked = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if TrackMouseEvent(&mut tracked).is_ok() {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, data | 1);
                        crate::app::dock_status_signal(hwnd, pack_signal(EVENT_ENTER, point, 0));
                    }
                }
            }
        }
        WM_MOUSELEAVE => unsafe {
            let slot_bits = GetWindowLongPtrW(hwnd, GWLP_USERDATA) & !0xff;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, slot_bits);
            crate::app::dock_status_signal(hwnd, pack_signal(EVENT_LEAVE, point, 0));
        },
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => unsafe {
            let bit = if msg == WM_LBUTTONDOWN { 2 } else { 4 };
            let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, data | bit);
        },
        WM_LBUTTONUP | WM_RBUTTONUP => unsafe {
            let bit = if msg == WM_LBUTTONUP { 2 } else { 4 };
            let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, data & !bit);
            if data & bit != 0 {
                let kind = if bit == 2 {
                    EVENT_LEFT_CLICK
                } else {
                    EVENT_RIGHT_CLICK
                };
                crate::app::dock_status_signal(hwnd, pack_signal(kind, point, 0));
            }
        },
        WM_MOUSEWHEEL => {
            let delta = ((w.0 >> 16) as u16) as i16;
            crate::app::dock_status_signal(hwnd, pack_signal(EVENT_WHEEL, point, delta));
            return LRESULT(0);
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
    fn pack_and_unpack_signal_preserves_signed_wheel_delta() {
        let packed = pack_signal(EVENT_WHEEL, POINT { x: 42, y: 18 }, -120);
        let (kind, pt, delta) = unpack_signal(packed);
        assert_eq!(kind, EVENT_WHEEL);
        assert_eq!(pt, POINT { x: 42, y: 18 });
        assert_eq!(delta, -120);
    }

    #[test]
    fn items_for_slot_filters_battery_when_absent_and_measures_nonzero_length() {
        let cfg = DockStatusItemsConfig {
            sound: StatusItemPlacement::DockRight,
            battery: StatusItemPlacement::DockRight,
            notifications: StatusItemPlacement::FarRight,
            ..Default::default()
        };

        let without_bat = StatusSnapshot::default();
        assert_eq!(
            items_for_slot(cfg, DockWidgetPosition::DockRight, without_bat),
            vec![StatusItemKind::Sound]
        );
        let len_one = slot_length_for(cfg, DockWidgetPosition::DockRight, without_bat, 48.0, 1.0);
        assert!(len_one > 30.0);

        let with_bat = StatusSnapshot {
            battery: Some(Battery {
                percent: 82,
                charging: false,
                saver: false,
            }),
            ..without_bat
        };
        assert_eq!(
            items_for_slot(cfg, DockWidgetPosition::DockRight, with_bat),
            vec![StatusItemKind::Battery, StatusItemKind::Sound]
        );
        let lengths = slot_lengths(cfg, with_bat, 48.0, 1.0);
        assert_eq!(lengths[0], 0.0);
        assert_eq!(lengths[1], 0.0);
        assert!(lengths[2] > len_one);
        assert!(lengths[3] > 30.0);
    }
}
