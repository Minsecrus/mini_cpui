//! 广义渲染引擎总装器（零 SDL2 依赖）/ Rendering Engine Pipeline Orchestrator (Zero SDL2 Dependency)
//!
//! 为什么平时常说“某某渲染引擎实现了 Dirty Rect”？
//! 因为狭义光栅器 (`raster.rs`) 只是一支无状态画笔，而真正的广义渲染引擎 (`Engine`)
//! 负责把以下四步按顺序总装成一条闭环流水线：
//!   1. 标记脏区 (`ui` + `display_list::diff_display_lists`)
//!   2. 合并脏区 (`damage::DamageTracker`)
//!   3. 裁剪重绘 (`DisplayList::paint_clipped` 粗剔除 + `raster::Canvas` 细裁剪)
//!   4. 局部提交 (`presenter::Presenter::present_with_damage`)
//!
//! Notice that this module has ZERO `sdl2` imports: it orchestrates the 4-stage pipeline
//! purely against internal layer interfaces and the platform-agnostic `Presenter` trait.

use std::time::Instant;

use crate::damage::DamageTracker;
use crate::display_list::{DisplayList, diff_display_lists};
use crate::geom::{Color, Rect};
use crate::presenter::Presenter;
use crate::raster::Backbuffer;
use crate::ui::{InputState, Ui, UiPersist};

/// 由应用帧回调返回的本帧渲染配置 / Per-frame rendering options returned by the UI pass.
#[derive(Copy, Clone, Debug)]
pub struct RenderOptions {
    pub clear_color: Color,
    pub show_dirty_overlay: bool,
    pub force_full_redraw: bool,
}

/// 单帧性能与脏区统计（展示在窗口标题栏，避免 HUD 文字自身污染画布脏区）
/// Per-frame telemetry shown in the window title so HUD text never dirties canvas pixels.
#[derive(Copy, Clone, Debug)]
pub struct FrameStats {
    pub dirty_rects: usize,
    pub area_pct: f64,
    pub cmds_drawn: usize,
    pub cmds_tested: usize,
    pub pixels_written: u64,
    pub elapsed_ms: f64,
}

/// 跨帧状态总装引擎：持有前后帧指令表、脏区合并器、交互状态与纯净离屏缓冲。
/// Cross-frame pipeline coordinator owning display lists, damage tracker, and clean backbuffer.
pub struct Engine {
    prev_list: DisplayList,
    curr_list: DisplayList,
    damage: DamageTracker,
    persist: UiPersist,
    backbuffer: Backbuffer,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Self {
        let mut damage = DamageTracker::new();
        // 启动首帧标记全屏脏区 / Trigger an initial full paint on the very first frame.
        damage.mark_full();
        Self {
            prev_list: DisplayList::default(),
            curr_list: DisplayList::default(),
            damage,
            persist: UiPersist::default(),
            backbuffer: Backbuffer::new(),
        }
    }

    pub fn mark_full_damage(&mut self) {
        self.damage.mark_full();
    }

    /// 驱动完整四步渲染管线；当本帧无脏区且无待清理叠加框时直接返回 `Ok(None)`（零像素开销）。
    /// Drives all 4 pipeline stages; returns `Ok(None)` immediately when nothing changed.
    pub fn render_frame(
        &mut self,
        presenter: &mut impl Presenter,
        input: &InputState,
        build_ui: impl FnOnce(&mut Ui<'_>, Rect) -> RenderOptions,
    ) -> Result<Option<FrameStats>, String> {
        let frame_start = Instant::now();
        let win_rect = input.window_rect;

        // ── 第 1 步：运行即时模式 UI 描述，并与上一帧 DisplayList 做 Diff 推导脏区 ──
        // ── Stage 1: Build immediate-mode DisplayList & diff against previous frame ──
        self.curr_list.clear();
        let options = {
            let mut ui = Ui::new(input, &mut self.persist, &mut self.curr_list);
            build_ui(&mut ui, win_rect)
        };
        diff_display_lists(&self.prev_list, &self.curr_list, |dirty_rect| {
            self.damage.add(dirty_rect, win_rect);
        });
        if options.force_full_redraw && !self.damage.is_empty() {
            self.damage.mark_full();
        }

        // ── 第 2 步：合并重叠/邻近脏矩形，超阈值时自动退化为全屏重绘 ──
        // ── Stage 2: Coalesce dirty rects or fall back to full-window redraw ──
        let mut dirty_rects = self.damage.finalize(win_rect);
        if dirty_rects.is_empty()
            && !self.backbuffer.bounds().is_empty()
            && !presenter.needs_overlay_clear(options.show_dirty_overlay)
        {
            presenter.sync_overlay(options.show_dirty_overlay);
            std::mem::swap(&mut self.prev_list, &mut self.curr_list);
            self.damage.clear();
            return Ok(None);
        }

        let spec = presenter.surface_spec()?;
        let surf_rect = Rect::new(0, 0, spec.width, spec.height);
        if self
            .backbuffer
            .ensure_size(spec.width, spec.height, spec.format)
        {
            dirty_rects = vec![surf_rect];
        }

        // ── 第 3 步：UI 框架粗剔除 + 狭义光栅器细裁剪，仅向离屏 Backbuffer 写脏区像素 ──
        // ── Stage 3: Broad-phase cull + fine-clip rasterization into clean Backbuffer ──
        let (cmds_drawn, pixels_written) = if !dirty_rects.is_empty() {
            let mut canvas = self.backbuffer.canvas();
            let mut drawn = 0;
            for &dirty in &dirty_rects {
                drawn += self
                    .curr_list
                    .paint_clipped(dirty, options.clear_color, &mut canvas);
            }
            (drawn, canvas.pixels_written)
        } else {
            (0, 0)
        };

        // ── 第 4 步：由呈现后端将脏区提交给窗口系统与操作系统合成器 ──
        // ── Stage 4: Partial present dirty regions via window backend to OS compositor ──
        presenter.present_with_damage(
            &self.backbuffer,
            &dirty_rects,
            options.show_dirty_overlay,
        )?;

        let dirty_area: i64 = dirty_rects.iter().map(|r| r.area()).sum();
        let area_pct = (dirty_area as f64) * 100.0 / (surf_rect.area().max(1) as f64);
        let stats = FrameStats {
            dirty_rects: dirty_rects.len(),
            area_pct,
            cmds_drawn,
            cmds_tested: self.curr_list.cmds.len() * dirty_rects.len(),
            pixels_written,
            elapsed_ms: frame_start.elapsed().as_secs_f64() * 1000.0,
        };

        std::mem::swap(&mut self.prev_list, &mut self.curr_list);
        self.damage.clear();
        Ok(Some(stats))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::PixelFormatSpec;
    use crate::presenter::SurfaceSpec;

    /// 零窗口依赖的虚拟呈现后端：验证整条四层管线可脱离 SDL2 独立运行与测试。
    /// Headless mock presenter proving the entire 4-stage engine runs without SDL2.
    struct MockPresenter {
        spec: SurfaceSpec,
        last_presented: Vec<Rect>,
    }

    impl Presenter for MockPresenter {
        fn surface_spec(&self) -> Result<SurfaceSpec, String> {
            Ok(self.spec)
        }

        fn needs_overlay_clear(&self, _show_dirty_overlay: bool) -> bool {
            false
        }

        fn sync_overlay(&mut self, _show_dirty_overlay: bool) {}

        fn present_with_damage(
            &mut self,
            _backbuffer: &Backbuffer,
            dirty_rects: &[Rect],
            _show_dirty_overlay: bool,
        ) -> Result<(), String> {
            self.last_presented = dirty_rects.to_vec();
            Ok(())
        }
    }

    #[test]
    fn engine_pipeline_updates_only_changed_widget() {
        let win = Rect::new(0, 0, 400, 300);
        let mut presenter = MockPresenter {
            spec: SurfaceSpec {
                width: win.w,
                height: win.h,
                format: PixelFormatSpec::argb8888(),
            },
            last_presented: Vec::new(),
        };
        let input = InputState {
            window_rect: win,
            ..Default::default()
        };
        let opts = RenderOptions {
            clear_color: Color::rgb(15, 20, 30),
            show_dirty_overlay: false,
            force_full_redraw: false,
        };

        let mut engine = Engine::new();

        // 第 1 帧：首次全屏绘制 / Frame 1: initial full-window paint.
        let s1 = engine
            .render_frame(&mut presenter, &input, |ui, _| {
                ui.fill_rect(Rect::new(20, 20, 60, 40), Color::rgb(100, 100, 100));
                ui.fill_rect(Rect::new(200, 150, 50, 30), Color::rgb(50, 80, 120));
                opts
            })
            .unwrap()
            .unwrap();
        assert_eq!(s1.dirty_rects, 1);
        assert_eq!(presenter.last_presented, vec![win]);

        // 第 2 帧：界面完全未变 -> 零重绘跳过 / Frame 2: identical UI -> skipped (`None`).
        let s2 = engine
            .render_frame(&mut presenter, &input, |ui, _| {
                ui.fill_rect(Rect::new(20, 20, 60, 40), Color::rgb(100, 100, 100));
                ui.fill_rect(Rect::new(200, 150, 50, 30), Color::rgb(50, 80, 120));
                opts
            })
            .unwrap();
        assert!(s2.is_none());

        // 第 3 帧：仅第二个矩形变色 -> 只局部重绘并提交该 50x30 区域，且粗剔除跳过第一个矩形！
        // Frame 3: only the second rect changes color -> only `200,150,50,30` is drawn & presented.
        let s3 = engine
            .render_frame(&mut presenter, &input, |ui, _| {
                ui.fill_rect(Rect::new(20, 20, 60, 40), Color::rgb(100, 100, 100));
                ui.fill_rect(Rect::new(200, 150, 50, 30), Color::rgb(255, 90, 0));
                opts
            })
            .unwrap()
            .unwrap();
        assert_eq!(presenter.last_presented, vec![Rect::new(200, 150, 50, 30)]);
        assert_eq!(s3.dirty_rects, 1);
        assert_eq!(s3.cmds_drawn, 1);
    }
}
