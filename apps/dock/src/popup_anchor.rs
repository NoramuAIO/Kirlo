//! Unified screen-space anchoring for Muelle popups and flyouts across both the top
//! Menu Bar and all Dock/monitor corner widget positions (`Bottom`, `Left`, `Right`).

use muelle_core::frame::DockEdge;
use windows::Win32::Foundation::RECT;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupEdge {
    Below,
    Above,
    RightOf,
    LeftOf,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupAnchor {
    pub screen: RECT,
    pub anchor: RECT,
    pub edge: PopupEdge,
    pub align_end: bool,
}

impl PopupAnchor {
    /// Anchors a popup beneath the top Menu Bar (`align_end: true` pins to right edge).
    #[must_use]
    pub const fn from_menu_bar(screen: RECT, bar: RECT, align_end: bool) -> Self {
        Self {
            screen,
            anchor: bar,
            edge: PopupEdge::Below,
            align_end,
        }
    }

    /// Anchors a popup centered horizontally under `(anchor_x, bar_bottom)` on the top Menu Bar.
    #[must_use]
    pub const fn from_menu_bar_point(screen: RECT, anchor_x: i32, bar_bottom: i32) -> Self {
        Self {
            screen,
            anchor: RECT {
                left: anchor_x,
                top: bar_bottom - 28,
                right: anchor_x,
                bottom: bar_bottom,
            },
            edge: PopupEdge::Below,
            align_end: false,
        }
    }

    /// Anchors a popup outward from a Dock capsule or corner card (`Above` on bottom Dock,
    /// `RightOf` on left Dock, `LeftOf` on right Dock).
    #[must_use]
    pub const fn from_dock_rect(screen: RECT, anchor: RECT, dock_edge: DockEdge) -> Self {
        let edge = match dock_edge {
            DockEdge::Bottom => PopupEdge::Above,
            DockEdge::Left => PopupEdge::RightOf,
            DockEdge::Right => PopupEdge::LeftOf,
        };
        Self {
            screen,
            anchor,
            edge,
            align_end: false,
        }
    }

    /// Anchors a popup flush to the top edge of `screen` (used when Menu Bar is hidden/closed).
    #[must_use]
    pub const fn from_screen_top(screen: RECT, align_end: bool) -> Self {
        Self {
            screen,
            anchor: RECT {
                left: screen.left,
                top: screen.top,
                right: screen.right,
                bottom: screen.top,
            },
            edge: PopupEdge::Below,
            align_end,
        }
    }

    /// Anchors a popup flush to the chosen Dock screen edge (Bottom/Left/Right) when
    /// the Dock is hidden/closed, avoiding any phantom Dock gap.
    #[must_use]
    pub const fn from_screen_edge(screen: RECT, dock_edge: DockEdge, align_end: bool) -> Self {
        let (anchor, edge) = match dock_edge {
            DockEdge::Bottom => (
                RECT {
                    left: screen.left,
                    top: screen.bottom,
                    right: screen.right,
                    bottom: screen.bottom,
                },
                PopupEdge::Above,
            ),
            DockEdge::Left => (
                RECT {
                    left: screen.left,
                    top: screen.top,
                    right: screen.left,
                    bottom: screen.bottom,
                },
                PopupEdge::RightOf,
            ),
            DockEdge::Right => (
                RECT {
                    left: screen.right,
                    top: screen.top,
                    right: screen.right,
                    bottom: screen.bottom,
                },
                PopupEdge::LeftOf,
            ),
        };
        Self {
            screen,
            anchor,
            edge,
            align_end,
        }
    }

    /// Returns `true` when this anchor sits flush against a monitor edge (zero-thickness).
    #[must_use]
    const fn is_flush_screen_edge(&self) -> bool {
        match self.edge {
            PopupEdge::Below => self.anchor.bottom <= self.screen.top,
            PopupEdge::Above => self.anchor.top >= self.screen.bottom,
            PopupEdge::RightOf => self.anchor.right <= self.screen.left,
            PopupEdge::LeftOf => self.anchor.left >= self.screen.right,
        }
    }

    /// Computes clamped popup bounds on `screen`, respecting `gap` from the trigger and `margin`
    /// from monitor edges so popups never clip off portrait/narrow monitors.
    #[must_use]
    pub fn place(&self, width: i32, height: i32, gap: i32, margin: i32) -> RECT {
        let min_left = self.screen.left + margin;
        let max_left = (self.screen.right - margin - width).max(min_left);
        let min_top = self.screen.top + margin;
        let max_top = (self.screen.bottom - margin - height).max(min_top);
        let eff_gap = if self.is_flush_screen_edge() { 0 } else { gap };

        let anchor_cx = self.anchor.left + (self.anchor.right - self.anchor.left) / 2;
        let anchor_cy = self.anchor.top + (self.anchor.bottom - self.anchor.top) / 2;

        let (raw_left, raw_top) = match self.edge {
            PopupEdge::Below => {
                let x = if self.align_end {
                    self.screen.right - margin - width
                } else {
                    anchor_cx - width / 2
                };
                (x, self.anchor.bottom + eff_gap)
            }
            PopupEdge::Above => {
                let x = if self.align_end {
                    self.anchor.right - margin - width
                } else {
                    anchor_cx - width / 2
                };
                (x, self.anchor.top - eff_gap - height)
            }
            PopupEdge::RightOf => (
                self.anchor.right + eff_gap,
                if self.align_end {
                    self.screen.bottom - margin - height
                } else {
                    anchor_cy - height / 2
                },
            ),
            PopupEdge::LeftOf => (
                self.anchor.left - eff_gap - width,
                if self.align_end {
                    self.screen.bottom - margin - height
                } else {
                    anchor_cy - height / 2
                },
            ),
        };

        let left = raw_left.clamp(min_left, max_left);
        let top = raw_top.clamp(min_top, max_top);
        RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    /// Maximum height available on this side of the anchor inside `screen`.
    #[must_use]
    pub fn max_height(&self, gap: i32, margin: i32) -> i32 {
        let eff_gap = if self.is_flush_screen_edge() { 0 } else { gap };
        let available = match self.edge {
            PopupEdge::Below => self.screen.bottom - self.anchor.bottom - eff_gap - margin,
            PopupEdge::Above => self.anchor.top - self.screen.top - eff_gap - margin,
            PopupEdge::RightOf | PopupEdge::LeftOf => {
                self.screen.bottom - self.screen.top - 2 * margin
            }
        };
        available.max(220)
    }

    /// Initial composition slide offset `(dx, dy)` moving inward from the anchor trigger.
    #[must_use]
    pub const fn open_slide_offset(&self, distance: f32) -> (f32, f32) {
        match self.edge {
            PopupEdge::Below => (0.0, -distance),
            PopupEdge::Above => (0.0, distance),
            PopupEdge::RightOf => (-distance, 0.0),
            PopupEdge::LeftOf => (distance, 0.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> RECT {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    }

    #[test]
    fn places_above_dock_clock_without_jumping_to_top() {
        let clock = RECT {
            left: 1680,
            top: 1004,
            right: 1860,
            bottom: 1068,
        };
        let anchor = PopupAnchor::from_dock_rect(screen(), clock, DockEdge::Bottom);
        let placed = anchor.place(344, 520, 10, 12);
        assert_eq!(placed.bottom, clock.top - 10);
        assert!(placed.top >= 12);
        assert!(placed.right <= 1908);
        assert!(placed.left > 1400);
        assert_eq!(anchor.open_slide_offset(14.0), (0.0, 14.0));
    }

    #[test]
    fn places_beside_left_and_right_docks() {
        let left_card = RECT {
            left: 12,
            top: 480,
            right: 84,
            bottom: 580,
        };
        let left_anchor = PopupAnchor::from_dock_rect(screen(), left_card, DockEdge::Left);
        let left_placed = left_anchor.place(320, 400, 10, 12);
        assert_eq!(left_placed.left, left_card.right + 10);
        assert_eq!(left_anchor.open_slide_offset(12.0), (-12.0, 0.0));

        let right_card = RECT {
            left: 1836,
            top: 480,
            right: 1908,
            bottom: 580,
        };
        let right_anchor = PopupAnchor::from_dock_rect(screen(), right_card, DockEdge::Right);
        let right_placed = right_anchor.place(320, 400, 10, 12);
        assert_eq!(right_placed.right, right_card.left - 10);
        assert_eq!(right_anchor.open_slide_offset(12.0), (12.0, 0.0));
    }

    #[test]
    fn menu_bar_align_end_and_vertical_clamp() {
        let portrait = RECT {
            left: 0,
            top: 0,
            right: 600,
            bottom: 1200,
        };
        let bar = RECT {
            left: 0,
            top: 0,
            right: 600,
            bottom: 28,
        };
        let anchor = PopupAnchor::from_menu_bar(portrait, bar, true);
        let placed = anchor.place(344, 480, 8, 12);
        assert_eq!(placed.right, portrait.right - 12);
        assert_eq!(placed.top, 36);
        assert_eq!(anchor.max_height(8, 12), 1152);
    }

    #[test]
    fn screen_edge_anchors_pin_flush_without_phantom_bar_or_dock_gap() {
        let top_anchor = PopupAnchor::from_screen_top(screen(), true);
        let top_placed = top_anchor.place(344, 480, 14, 12);
        assert_eq!(top_placed.top, 12);
        assert_eq!(top_placed.right, 1920 - 12);

        let bottom_anchor = PopupAnchor::from_screen_edge(screen(), DockEdge::Bottom, true);
        let bottom_placed = bottom_anchor.place(344, 480, 14, 12);
        assert_eq!(bottom_placed.bottom, 1080 - 12);
        assert_eq!(bottom_placed.right, 1920 - 12);
    }
}
