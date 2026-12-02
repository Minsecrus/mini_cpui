//! 第 2 层：脏区合并与退化调度器 / Layer 2: Damage Coalescing & Fallback Scheduler
//!
//! 相当于浏览器合成器里的 `DamageTracker` 或 Qt 的 `QRegion`：
//! 负责把上层报出的零碎矩形合并去重，并在脏区过于碎片化或面积过大时止损，退化为全屏重绘。
//! Analogous to Chromium's `cc::DamageTracker` or Qt's `QRegion`:
//! coalesces fragmented dirty rects and falls back to full-screen redraw when cheaper.

use crate::geom::Rect;

/// 脏区跟踪器：最多维护 16 个互不重叠矩形，超数量或超 65% 面积阈值时退化为全屏。
/// Tracks up to 16 non-overlapping dirty rects; falls back to full redraw above 65% area.
#[derive(Clone, Debug)]
pub struct DamageTracker {
    rects: Vec<Rect>,
    full_redraw: bool,
    max_rects: usize,
    coalesce_pad: i32,
    full_threshold: f32,
}

impl Default for DamageTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl DamageTracker {
    pub fn new() -> Self {
        Self {
            rects: Vec::with_capacity(16),
            full_redraw: false,
            max_rects: 16,
            coalesce_pad: 4,
            full_threshold: 0.65,
        }
    }

    pub fn clear(&mut self) {
        self.rects.clear();
        self.full_redraw = false;
    }

    pub fn mark_full(&mut self) {
        self.rects.clear();
        self.full_redraw = true;
    }

    pub fn is_empty(&self) -> bool {
        !self.full_redraw && self.rects.is_empty()
    }

    /// 将 `rect` 裁剪至 `bounds` 后加入脏区，并与重叠或邻近的矩形合并。
    /// Adds a dirty rectangle clipped to `bounds`, coalescing overlapping or nearby rects.
    pub fn add(&mut self, rect: Rect, bounds: Rect) {
        if self.full_redraw {
            return;
        }
        let mut r = rect.intersect(bounds);
        if r.is_empty() {
            return;
        }

        // 不动点循环合并：若 B 同时桥接了不相连的 A 与 C，循环能把 A ∪ B ∪ C 一次收敛成单个外接矩形，
        // 避免产生重叠脏区导致同一像素被反复重绘 (Overdraw)。
        // Fixed-point merge loop: collapses chained bridges (A overlaps B, B overlaps C) into
        // a single bounding rect so overlapping dirty rects never cause redundant overdraw.
        loop {
            let mut merged_any = false;
            let mut i = 0;
            while i < self.rects.len() {
                if self.rects[i].overlaps_or_adjacent(r, self.coalesce_pad) {
                    let existing = self.rects.swap_remove(i);
                    r = r.union(existing);
                    merged_any = true;
                } else {
                    i += 1;
                }
            }
            if !merged_any {
                break;
            }
        }

        self.rects.push(r);
        if self.rects.len() > self.max_rects {
            self.mark_full();
        }
    }

    /// 输出最终需要光栅化与提交的脏矩形列表。
    /// Returns the final list of dirty rectangles to rasterize and present.
    pub fn finalize(&self, bounds: Rect) -> Vec<Rect> {
        if bounds.is_empty() || self.is_empty() {
            return Vec::new();
        }
        if self.full_redraw {
            return vec![bounds];
        }

        // 止损决策：当总脏面积超过窗口 65% 时，多次裁剪遍历的开销大于直接全屏重绘，退化为全屏。
        // Cost-benefit fallback: when dirty area >= 65% of window, a single full redraw beats multi-clip passes.
        let total_area: i64 = self.rects.iter().map(|r| r.area()).sum();
        let win_area = bounds.area();
        if win_area > 0 && (total_area as f32) >= (win_area as f32) * self.full_threshold {
            return vec![bounds];
        }

        self.rects.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: Rect = Rect::new(0, 0, 1000, 1000);

    #[test]
    fn keeps_disjoint_rects_separate() {
        let mut dt = DamageTracker::new();
        dt.add(Rect::new(10, 10, 40, 40), WIN);
        dt.add(Rect::new(200, 200, 40, 40), WIN);
        let out = dt.finalize(WIN);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn merges_overlapping_rects() {
        let mut dt = DamageTracker::new();
        dt.add(Rect::new(10, 10, 50, 50), WIN);
        dt.add(Rect::new(40, 40, 50, 50), WIN);
        let out = dt.finalize(WIN);
        assert_eq!(out, vec![Rect::new(10, 10, 80, 80)]);
    }

    #[test]
    fn chain_merges_bridged_rects() {
        let mut dt = DamageTracker::new();
        dt.add(Rect::new(10, 10, 30, 30), WIN);
        dt.add(Rect::new(100, 10, 30, 30), WIN);
        // 桥接矩形同时接触 A（在 coalesce_pad=4 范围内）与 C
        // Bridge touches both A (within coalesce_pad=4) and C
        dt.add(Rect::new(38, 10, 64, 30), WIN);
        let out = dt.finalize(WIN);
        assert_eq!(out, vec![Rect::new(10, 10, 120, 30)]);
    }

    #[test]
    fn falls_back_to_full_when_area_exceeds_threshold() {
        let mut dt = DamageTracker::new();
        // 占 1000x1000 窗口的 70%（超过 65% 阈值）
        // 70% of 1000x1000 (exceeds 65% threshold)
        dt.add(Rect::new(0, 0, 700, 1000), WIN);
        let out = dt.finalize(WIN);
        assert_eq!(out, vec![WIN]);
    }

    #[test]
    fn falls_back_to_full_when_exceeding_max_rects() {
        let mut dt = DamageTracker::new();
        for i in 0..17 {
            dt.add(Rect::new(i * 50, 10, 10, 10), WIN);
        }
        let out = dt.finalize(WIN);
        assert_eq!(out, vec![WIN]);
    }

    #[test]
    fn clips_added_rects_to_window_bounds() {
        let mut dt = DamageTracker::new();
        dt.add(Rect::new(-20, -10, 50, 50), WIN);
        dt.add(Rect::new(1050, 1050, 50, 50), WIN);
        let out = dt.finalize(WIN);
        assert_eq!(out, vec![Rect::new(0, 0, 30, 40)]);
    }
}
