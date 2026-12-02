//! 第 1a 层：即时模式 UI 框架 / Layer 1a: Immediate-Mode UI Framework
//!
//! 对外提供声明式控件 API (`button`, `checkbox`, `slider`, `scroll_area`)：
//! 负责管理 `clip_stack` 裁剪栈、跨帧拖拽状态 `active_id` 与命中测试，并将图元记录进 `DisplayList`。
//! Provides immediate-mode widget APIs, nested `clip_stack` management, cross-frame
//! active widget tracking, and hit testing, emitting `DrawCmd`s into a `DisplayList`.

use std::hash::{Hash, Hasher};

use crate::display_list::{CmdKind, DisplayList, DrawCmd};
use crate::font8x8;
use crate::geom::{Color, Rect};

/// 控件与示例面板共用的语义化调色板 / Semantic color palette shared by widgets and demo panels.
pub mod theme {
    use crate::geom::Color;

    pub const BG: Color = Color::hex(0x0F141E);
    pub const PANEL_BG: Color = Color::hex(0x161D2B);
    pub const PANEL_BORDER: Color = Color::hex(0x2D384D);

    pub const SURFACE_DARK: Color = Color::hex(0x0D121B);
    pub const SURFACE_BORDER: Color = Color::hex(0x283246);
    pub const TRACK_BG: Color = Color::hex(0x1E2636);

    pub const SCROLL_BG: Color = Color::hex(0x151B26);
    pub const SCROLL_BORDER: Color = Color::hex(0x334155);
    pub const SCROLL_THUMB: Color = Color::hex(0x64748B);

    pub const BUTTON_BG: Color = Color::hex(0x2B3344);
    pub const TILE_BG: Color = Color::hex(0x232C3E);

    pub const ACCENT: Color = Color::hex(0x3B82F6);
    pub const ACCENT_BUTTON: Color = Color::hex(0x2563EB);
    pub const ACCENT_SELECTED: Color = Color::hex(0x1D4ED8);
    pub const SUCCESS: Color = Color::hex(0x10B981);
    pub const WARNING: Color = Color::hex(0xD97706);

    pub const BORDER_DEFAULT: Color = Color::hex(0x455068);
    pub const BORDER_HOVER: Color = Color::hex(0x7DA6FF);

    pub const TEXT_PRIMARY: Color = Color::hex(0xF8FAFC);
    pub const TEXT_SECONDARY: Color = Color::hex(0xCBD5E1);
    pub const TEXT_ACCENT: Color = Color::hex(0x93C5FD);
}

/// 由调用方任意键值哈希生成的确定性控件 ID / Deterministic widget identifier hashed from any caller-supplied key.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct WidgetId(u64);

impl WidgetId {
    pub fn from_key(key: impl Hash) -> Self {
        let mut hasher = Fnv1aHasher::default();
        key.hash(&mut hasher);
        Self(hasher.finish())
    }
}

struct Fnv1aHasher(u64);

impl Default for Fnv1aHasher {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Hasher for Fnv1aHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= byte as u64;
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
}

/// 每帧传入即时模式 UI 的输入快照 / Per-frame input snapshot fed into the immediate-mode UI pass.
#[derive(Clone, Debug, Default)]
pub struct InputState {
    pub mouse_x: i32,
    pub mouse_y: i32,
    pub mouse_down: bool,
    pub mouse_pressed: bool,
    pub mouse_released: bool,
    pub scroll_y: i32,
    pub window_rect: Rect,
}

impl InputState {
    pub fn end_frame(&mut self) {
        self.mouse_pressed = false;
        self.mouse_released = false;
        self.scroll_y = 0;
    }
}

/// 极简跨帧交互状态（当前按住或拖拽中的控件 ID）/ Minimal cross-frame interaction state (active/dragged widget).
#[derive(Clone, Debug, Default)]
pub struct UiPersist {
    pub active_id: Option<WidgetId>,
}

/// 自顶向下纵向流式布局辅助器，避免手写 `y` 偏移 / Top-down vertical cursor layout helper to avoid manual `y` offsets.
pub struct ColumnLayout {
    area: Rect,
    y: i32,
    gap: i32,
}

impl ColumnLayout {
    pub fn new(area: Rect, gap: i32) -> Self {
        Self {
            area,
            y: area.y,
            gap: gap.max(0),
        }
    }

    pub fn take(&mut self, height: i32) -> Rect {
        let h = height.max(0).min((self.area.bottom() - self.y).max(0));
        let rect = Rect::new(self.area.x, self.y, self.area.w, h);
        self.y += h + self.gap;
        rect
    }

    pub fn space(&mut self, px: i32) {
        self.y += px;
    }
}

#[derive(Copy, Clone, Debug)]
struct Interaction {
    hovered: bool,
    active: bool,
    clicked: bool,
}

/// 即时模式 UI 上下文：负责向 `DisplayList` 录制绘制指令。
/// Immediate-mode UI context that records `DrawCmd`s into a `DisplayList`.
pub struct Ui<'a> {
    pub input: &'a InputState,
    pub persist: &'a mut UiPersist,
    list: &'a mut DisplayList,
    clip_stack: Vec<Rect>,
}

impl<'a> Ui<'a> {
    pub fn new(
        input: &'a InputState,
        persist: &'a mut UiPersist,
        list: &'a mut DisplayList,
    ) -> Self {
        if !input.mouse_down && !input.mouse_released {
            persist.active_id = None;
        }
        Self {
            input,
            persist,
            list,
            clip_stack: vec![input.window_rect],
        }
    }

    pub fn current_clip(&self) -> Rect {
        self.clip_stack
            .last()
            .copied()
            .unwrap_or(self.input.window_rect)
    }

    /// 压入子容器裁剪框：与父级裁剪框求交，实现滚动区域 `overflow: hidden`。
    /// Pushes a nested clip rect intersected with parent clip (like CSS `overflow: hidden`).
    pub fn push_clip(&mut self, rect: Rect) {
        let next = self.current_clip().intersect(rect);
        self.clip_stack.push(next);
    }

    pub fn pop_clip(&mut self) {
        if self.clip_stack.len() > 1 {
            self.clip_stack.pop();
        }
    }

    /// 命中测试必须与 `current_clip()` 求交，防止点到被滚动容器裁掉的不可见条目。
    /// Hit-testing intersects `current_clip()` so scrolled-out items cannot be clicked invisibly.
    pub fn is_hovered(&self, rect: Rect) -> bool {
        rect.intersect(self.current_clip())
            .contains_point(self.input.mouse_x, self.input.mouse_y)
    }

    /// 统一的控件交互状态机：支持跨帧拖拽（如滑块拖出边界后仍保持激活直到松手）。
    /// Unified pointer state machine supporting cross-frame dragging via `persist.active_id`.
    fn interact(&mut self, id: WidgetId, hit_rect: Rect) -> Interaction {
        let hovered = self.is_hovered(hit_rect);
        if hovered && self.input.mouse_pressed {
            self.persist.active_id = Some(id);
        }

        let was_active = self.persist.active_id == Some(id);
        let clicked = was_active && self.input.mouse_released && hovered;
        if was_active && self.input.mouse_released {
            self.persist.active_id = None;
        }

        let active = self.persist.active_id == Some(id);
        Interaction {
            hovered,
            active,
            clicked,
        }
    }

    pub fn fill_rect(&mut self, bounds: Rect, color: Color) {
        self.list.push(DrawCmd {
            bounds,
            clip: self.current_clip(),
            kind: CmdKind::FillRect { color },
        });
    }

    pub fn rounded_rect(&mut self, bounds: Rect, radius: i32, color: Color) {
        self.list.push(DrawCmd {
            bounds,
            clip: self.current_clip(),
            kind: CmdKind::RoundedRect { radius, color },
        });
    }

    pub fn stroke_rect(&mut self, bounds: Rect, thickness: i32, color: Color) {
        self.list.push(DrawCmd {
            bounds,
            clip: self.current_clip(),
            kind: CmdKind::StrokeRect { thickness, color },
        });
    }

    pub fn text(&mut self, x: i32, y: i32, text: impl Into<String>, scale: i32, color: Color) {
        let s = scale.max(1);
        let text = text.into();
        let (w, h) = font8x8::measure_text(&text, s);
        self.list.push(DrawCmd {
            bounds: Rect::new(x, y, w, h),
            clip: self.current_clip(),
            kind: CmdKind::Text {
                text,
                scale: s,
                color,
            },
        });
    }

    pub fn panel(&mut self, rect: Rect, bg: Color, border: Color) {
        self.rounded_rect(rect, 8, bg);
        self.stroke_rect(rect, 1, border);
    }

    pub fn button(
        &mut self,
        key: impl Hash,
        rect: Rect,
        label: &str,
        accent: Option<Color>,
    ) -> bool {
        let id = WidgetId::from_key(key);
        let state = self.interact(id, rect);

        let base = accent.unwrap_or(theme::BUTTON_BG);
        let bg = if state.active && state.hovered {
            base.darken(18)
        } else if state.hovered {
            base.lighten(24)
        } else {
            base
        };
        let border = if state.hovered {
            theme::BORDER_HOVER
        } else {
            theme::BORDER_DEFAULT
        };

        self.rounded_rect(rect, 6, bg);
        self.stroke_rect(rect, 1, border);

        let scale = 2;
        let (tw, th) = font8x8::measure_text(label, scale);
        self.text(
            rect.x + (rect.w - tw) / 2,
            rect.y + (rect.h - th) / 2,
            label,
            scale,
            theme::TEXT_PRIMARY,
        );

        state.clicked
    }

    pub fn checkbox(
        &mut self,
        key: impl Hash,
        rect: Rect,
        label: &str,
        checked: &mut bool,
    ) -> bool {
        let id = WidgetId::from_key(key);
        let state = self.interact(id, rect);
        if state.clicked {
            *checked = !*checked;
        }

        let box_size = (rect.h - 6).clamp(16, 22);
        let box_rect = Rect::new(
            rect.x + 2,
            rect.y + (rect.h - box_size) / 2,
            box_size,
            box_size,
        );
        let box_bg = if *checked {
            theme::ACCENT
        } else if state.hovered {
            theme::BUTTON_BG.lighten(8)
        } else {
            theme::BUTTON_BG.darken(8)
        };
        let border = if state.hovered {
            theme::BORDER_HOVER
        } else {
            theme::BORDER_DEFAULT
        };

        self.rounded_rect(box_rect, 4, box_bg);
        self.stroke_rect(box_rect, 1, border);
        if *checked {
            self.rounded_rect(box_rect.inset(5), 2, theme::TEXT_PRIMARY);
        }

        let scale = 2;
        let (_, th) = font8x8::measure_text(label, scale);
        self.text(
            box_rect.right() + 10,
            rect.y + (rect.h - th) / 2,
            label,
            scale,
            theme::TEXT_SECONDARY,
        );

        state.clicked
    }

    pub fn slider(
        &mut self,
        key: impl Hash,
        rect: Rect,
        label: &str,
        value: &mut f32,
        min: f32,
        max: f32,
    ) -> bool {
        let id = WidgetId::from_key(key);
        let (label_rect, track_rect) = rect.split_top(20, 0);
        let state = self.interact(id, rect);

        let mut changed = false;
        if state.active && self.input.mouse_down {
            let pad = 8;
            let usable_w = (track_rect.w - 2 * pad).max(1) as f32;
            let t = ((self.input.mouse_x - (track_rect.x + pad)) as f32 / usable_w).clamp(0.0, 1.0);
            let next = min + t * (max - min);
            if (next - *value).abs() > 1e-4 {
                *value = next;
                changed = true;
            }
        }

        let norm = if (max - min).abs() > 1e-6 {
            ((*value - min) / (max - min)).clamp(0.0, 1.0)
        } else {
            0.0
        };

        self.text(
            label_rect.x,
            label_rect.y + 2,
            format!("{label}: {:.2}", *value),
            2,
            theme::TEXT_SECONDARY,
        );

        let bar_h = 8;
        let bar_y = track_rect.y + (track_rect.h - bar_h) / 2;
        self.rounded_rect(
            Rect::new(track_rect.x, bar_y, track_rect.w, bar_h),
            4,
            theme::TRACK_BG,
        );

        let fill_w = ((track_rect.w as f32) * norm).round() as i32;
        if fill_w > 0 {
            self.rounded_rect(
                Rect::new(track_rect.x, bar_y, fill_w, bar_h),
                4,
                theme::ACCENT,
            );
        }

        let knob_w = 14;
        let knob_h = 20;
        let knob_travel = (track_rect.w - knob_w).max(0);
        let knob_x = track_rect.x + ((knob_travel as f32) * norm).round() as i32;
        let knob_y = track_rect.y + (track_rect.h - knob_h) / 2;
        let knob_color = if state.active || state.hovered {
            theme::TEXT_ACCENT
        } else {
            theme::TEXT_SECONDARY
        };
        self.rounded_rect(Rect::new(knob_x, knob_y, knob_w, knob_h), 5, knob_color);

        changed
    }

    /// 滚动容器：悬停时响应滚轮，压入内部裁剪框后调用 `f(ui, inner_rect, *scroll_y)`，最后绘制滚动条。
    /// Scrollable container: handles wheel when hovered, pushes clipped interior, invokes `f`, and draws scrollbar.
    pub fn scroll_area(
        &mut self,
        rect: Rect,
        scroll_y: &mut i32,
        content_height: i32,
        f: impl FnOnce(&mut Ui<'_>, Rect, i32),
    ) {
        self.panel(rect, theme::SCROLL_BG, theme::SCROLL_BORDER);

        let inner = rect.inset(6);
        let max_scroll = (content_height - inner.h).max(0);
        if self.is_hovered(rect) && self.input.scroll_y != 0 {
            *scroll_y = (*scroll_y - self.input.scroll_y * 28).clamp(0, max_scroll);
        } else {
            *scroll_y = (*scroll_y).clamp(0, max_scroll);
        }

        let (content_rect, track_area) = inner.split_left((inner.w - 10).max(1), 4);
        self.push_clip(content_rect);
        f(self, content_rect, *scroll_y);
        self.pop_clip();

        if max_scroll > 0 && inner.h > 0 && track_area.w > 0 {
            let track = Rect::new(track_area.x, inner.y, track_area.w.min(6), inner.h);
            self.rounded_rect(track, 3, theme::TRACK_BG);

            let ratio = (inner.h as f32) / (content_height as f32);
            let thumb_h = ((inner.h as f32) * ratio).round().max(24.0) as i32;
            let travel = (inner.h - thumb_h).max(1);
            let offset = ((*scroll_y as f32 / max_scroll as f32) * travel as f32).round() as i32;
            self.rounded_rect(
                Rect::new(track.x, track.y + offset, track.w, thumb_h),
                3,
                theme::SCROLL_THUMB,
            );
        }
    }
}
