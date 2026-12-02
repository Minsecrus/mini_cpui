//! 第 1b 层 & 第 3a 层：绘制指令表、帧间 Diff 与粗剔除重放
//! Layer 1b & Layer 3a: Display List, Frame Diffing & Broad-Phase Clipped Replay
//!
//! 本模块承担即时模式 UI 框架在渲染管线中的两项核心工作：
//! 1. **第 1b 层（标记脏区）**：`diff_display_lists` 对比前后两帧指令，自动产出变更的新/旧包围盒；
//! 2. **第 3a 层（粗剔除重放）**：`DisplayList::paint_clipped` 遍历指令表，与脏矩形不相交的指令
//!    直接跳过（连命令都不发给底层 `Canvas`），只把相交指令翻译为画笔原语调用。
//!
//! This module handles the UI framework's two scene responsibilities:
//! 1. **Layer 1b (Diff)**: `diff_display_lists` compares `prev` vs `curr` to emit old/new dirty rects;
//! 2. **Layer 3a (Broad-phase Culling)**: `DisplayList::paint_clipped` skips non-intersecting
//!    commands upfront without calling `Canvas`, dispatching only intersecting primitives.

use crate::geom::{Color, Rect};
use crate::raster::Canvas;

/// 即时模式 UI 层发出的基础绘制原语 / Primitive draw command emitted by the UI layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CmdKind {
    FillRect {
        color: Color,
    },
    RoundedRect {
        radius: i32,
        color: Color,
    },
    StrokeRect {
        thickness: i32,
        color: Color,
    },
    Text {
        text: String,
        scale: i32,
        color: Color,
    },
}

/// 带屏幕包围盒与父容器裁剪框的绘制指令 / Draw command with bounds and container clip rect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawCmd {
    pub bounds: Rect,
    pub clip: Rect,
    pub kind: CmdKind,
}

impl DrawCmd {
    /// 返回指令在屏幕上的真实可见范围 (`bounds ∩ clip`)。
    /// 例如滚动列表被裁剪到容器外部的部分，不应触发窗口级脏区，也不应参与绘制。
    /// Effective screen-space footprint (`bounds ∩ clip`); clipped-out portions trigger no work.
    pub fn effective_bounds(&self) -> Rect {
        self.bounds.intersect(self.clip)
    }
}

/// 每帧由即时模式 UI 构建的扁平绘制指令表 / Flat display list built every frame by immediate-mode UI.
#[derive(Clone, Default, Debug)]
pub struct DisplayList {
    pub cmds: Vec<DrawCmd>,
}

impl DisplayList {
    pub fn clear(&mut self) {
        self.cmds.clear();
    }

    pub fn push(&mut self, cmd: DrawCmd) {
        self.cmds.push(cmd);
    }

    /// 第 3a 层核心：对单个脏矩形执行「画家顺序清背景 + AABB 粗剔除 + 派发细裁剪画笔」。
    /// 返回实际提交给 `Canvas` 的绘制指令数量（用于观察粗剔除效率）。
    /// Layer 3a core: Clears `dirty`, performs broad-phase AABB culling in Painter's Order,
    /// and dispatches only intersecting commands to the stateless `Canvas`.
    pub fn paint_clipped(&self, dirty: Rect, clear_color: Color, canvas: &mut Canvas<'_>) -> usize {
        if dirty.is_empty() {
            return 0;
        }

        // 1. 先清脏区背景，再按从底到顶的画家顺序重放所有相交指令，
        //    否则半透明边缘、圆角抗锯齿或上下重叠控件会被破坏。
        //    Clear background first and replay intersecting commands back-to-front (Painter's Order)
        //    so alpha edges, anti-aliased corners, and overlapping widgets remain intact.
        canvas.set_clip(dirty);
        canvas.fill_rect(dirty, clear_color);

        let mut cmds_drawn = 0;
        for cmd in &self.cmds {
            // 2. 粗剔除 (Broad-phase Culling)：包围盒与脏矩形不相交时直接跳过，连命令都不发给光栅器。
            //    Skip commands outside `dirty` without invoking the rasterizer at all.
            if !cmd.effective_bounds().intersects(dirty) {
                continue;
            }

            let effective_clip = dirty.intersect(cmd.clip);
            if effective_clip.is_empty() {
                continue;
            }

            cmds_drawn += 1;
            // 3. 细裁剪 (Fine Clipping)：将画笔裁剪框锁死在 `dirty ∩ cmd.clip`，交由光栅器逐行夹紧像素边界。
            //    Lock the rasterizer's scissor rect to `dirty ∩ cmd.clip` and draw primitive pixels.
            canvas.set_clip(effective_clip);
            match &cmd.kind {
                CmdKind::FillRect { color } => canvas.fill_rect(cmd.bounds, *color),
                CmdKind::RoundedRect { radius, color } => {
                    canvas.fill_rounded_rect(cmd.bounds, *radius, *color);
                }
                CmdKind::StrokeRect { thickness, color } => {
                    canvas.stroke_rect(cmd.bounds, *thickness, *color);
                }
                CmdKind::Text { text, scale, color } => {
                    canvas.draw_text(cmd.bounds.x, cmd.bounds.y, text, *scale, *color);
                }
            }
        }

        cmds_drawn
    }
}

/// 第 1b 层核心：比对前后两帧绘制指令，通过回调输出所有脏矩形（不耦合具体的 `DamageTracker`）。
/// Layer 1b core: Diffs previous and current display lists, emitting dirty rects via callback.
pub fn diff_display_lists(
    prev: &DisplayList,
    curr: &DisplayList,
    mut report_dirty: impl FnMut(Rect),
) {
    let min_len = prev.cmds.len().min(curr.cmds.len());
    for i in 0..min_len {
        if prev.cmds[i] != curr.cmds[i] {
            // 防残影关键：控件位置或尺寸变化时，必须把「旧包围盒」和「新包围盒」同时标脏。
            // Anti-ghosting rule: dirty BOTH old and new bounds whenever a command moves or resizes.
            report_dirty(prev.cmds[i].effective_bounds());
            report_dirty(curr.cmds[i].effective_bounds());
        }
    }
    for cmd in &prev.cmds[min_len..] {
        report_dirty(cmd.effective_bounds());
    }
    for cmd in &curr.cmds[min_len..] {
        report_dirty(cmd.effective_bounds());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::damage::DamageTracker;
    use crate::geom::PixelFormatSpec;
    use crate::raster::Backbuffer;

    const WIN: Rect = Rect::new(0, 0, 800, 600);

    fn rect_cmd(bounds: Rect, color: Color) -> DrawCmd {
        DrawCmd {
            bounds,
            clip: WIN,
            kind: CmdKind::FillRect { color },
        }
    }

    #[test]
    fn identical_frames_produce_no_damage() {
        let mut prev = DisplayList::default();
        prev.push(rect_cmd(Rect::new(10, 10, 50, 50), Color::rgb(10, 20, 30)));
        let curr = prev.clone();

        let mut dt = DamageTracker::new();
        diff_display_lists(&prev, &curr, |r| dt.add(r, WIN));
        assert!(dt.is_empty());
    }

    #[test]
    fn color_change_dirties_only_changed_rect() {
        let mut prev = DisplayList::default();
        prev.push(rect_cmd(Rect::new(10, 10, 50, 50), Color::rgb(10, 20, 30)));
        prev.push(rect_cmd(
            Rect::new(200, 200, 60, 40),
            Color::rgb(40, 50, 60),
        ));

        let mut curr = prev.clone();
        curr.cmds[1].kind = CmdKind::FillRect {
            color: Color::rgb(255, 0, 0),
        };

        let mut dt = DamageTracker::new();
        diff_display_lists(&prev, &curr, |r| dt.add(r, WIN));
        assert_eq!(dt.finalize(WIN), vec![Rect::new(200, 200, 60, 40)]);
    }

    #[test]
    fn moved_rect_dirties_both_old_and_new_bounds() {
        let mut prev = DisplayList::default();
        prev.push(rect_cmd(Rect::new(10, 10, 40, 40), Color::rgb(1, 2, 3)));

        let mut curr = DisplayList::default();
        curr.push(rect_cmd(Rect::new(300, 10, 40, 40), Color::rgb(1, 2, 3)));

        let mut dt = DamageTracker::new();
        diff_display_lists(&prev, &curr, |r| dt.add(r, WIN));
        let rects = dt.finalize(WIN);
        assert_eq!(rects.len(), 2);
        assert!(rects.contains(&Rect::new(10, 10, 40, 40)));
        assert!(rects.contains(&Rect::new(300, 10, 40, 40)));
    }

    #[test]
    fn added_and_removed_commands_dirty_trailing_bounds() {
        let mut prev = DisplayList::default();
        prev.push(rect_cmd(Rect::new(10, 10, 20, 20), Color::rgb(1, 1, 1)));

        let mut curr = prev.clone();
        curr.push(rect_cmd(Rect::new(100, 100, 30, 30), Color::rgb(2, 2, 2)));

        let mut dt = DamageTracker::new();
        diff_display_lists(&prev, &curr, |r| dt.add(r, WIN));
        assert_eq!(dt.finalize(WIN), vec![Rect::new(100, 100, 30, 30)]);

        // 移除第二条指令时同样应将其区域标脏 / Removing the second command should dirty it as well.
        let mut dt2 = DamageTracker::new();
        diff_display_lists(&curr, &prev, |r| dt2.add(r, WIN));
        assert_eq!(dt2.finalize(WIN), vec![Rect::new(100, 100, 30, 30)]);
    }

    #[test]
    fn paint_clipped_skips_commands_outside_dirty_rect() {
        let mut list = DisplayList::default();
        list.push(rect_cmd(Rect::new(10, 10, 20, 20), Color::rgb(200, 0, 0)));
        list.push(rect_cmd(Rect::new(200, 200, 20, 20), Color::rgb(0, 200, 0)));
        list.push(rect_cmd(Rect::new(400, 400, 20, 20), Color::rgb(0, 0, 200)));

        let mut bb = Backbuffer::new();
        bb.ensure_size(500, 500, PixelFormatSpec::argb8888());
        let mut canvas = bb.canvas();

        // 仅重绘中间矩形区域，其余两条指令应被粗剔除直接跳过
        // Only repaint the middle region; the other two commands must be culled upfront.
        let drawn = list.paint_clipped(
            Rect::new(195, 195, 30, 30),
            Color::rgb(0, 0, 0),
            &mut canvas,
        );
        assert_eq!(drawn, 1);
    }
}
