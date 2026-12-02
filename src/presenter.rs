//! 第 4 层：窗口呈现后端与非侵入式调试叠加层
//! Layer 4: Window Presentation Backend & Non-Intrusive Debug Overlay
//!
//! 职责对应现代 UI 框架里的呈现后端（如 `softbuffer`）：
//! 1. 屏蔽底层平台窗口图形接口（本项目中除了 `main.rs`，只有本文件依赖 `sdl2`）；
//! 2. 接收第 3 层产出的纯净离屏 `Backbuffer` 与脏矩形列表，拷贝脏区像素到 `SDL_WindowSurface`；
//! 3. 可选在窗口表面上直接叠加调试红框（绝不回写污染 `Backbuffer`）；
//! 4. 调用 `SDL_UpdateWindowSurfaceRects` 将脏矩形提交给操作系统合成器（DWM / Wayland / WindowServer）。
//!
//! Analogous to `softbuffer`, this module is the sole rendering module touching `sdl2`:
//! it blits dirty regions from the clean `Backbuffer` into `SDL_WindowSurface`, composites
//! optional debug outlines strictly on the window surface, and calls `update_window_rects`
//! so the OS compositor refreshes only damaged desktop regions.

use sdl2::EventPump;
use sdl2::pixels::PixelFormatEnum;
use sdl2::video::Window;

use crate::geom::{Color, PixelFormatSpec, Rect};
use crate::raster::{Backbuffer, Canvas};

const DEBUG_BORDER_THICKNESS: i32 = 2;
const DEBUG_OUTLINE_COLOR: Color = Color::hex(0xFF5555);

/// 窗口表面规格（宽、高、32bpp 通道格式）/ Target window surface specification.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct SurfaceSpec {
    pub width: i32,
    pub height: i32,
    pub format: PixelFormatSpec,
}

/// 第 4 层呈现后端抽象接口：将 `Engine` 与具体窗口库（SDL2 / winit+softbuffer 等）彻底解耦。
/// Layer 4 presentation backend trait decoupling `Engine` from SDL2.
pub trait Presenter {
    /// 查询当前窗口表面的像素尺寸与通道掩码规格 / Queries current window surface size & pixel format.
    fn surface_spec(&self) -> Result<SurfaceSpec, String>;

    /// 当调试红框刚被关闭且屏幕上仍残留上一帧红框时返回 `true`。
    /// Returns `true` when debug overlay was just disabled and old outlines still need erasing.
    fn needs_overlay_clear(&self, show_dirty_overlay: bool) -> bool;

    /// 在无重绘帧同步调试开关状态 / Syncs overlay toggle state on no-op frames.
    fn sync_overlay(&mut self, show_dirty_overlay: bool);

    /// 局部提交：将 `backbuffer` 中的 `dirty_rects` 呈现到窗口表面并通知 OS 合成器局部刷新。
    /// Partial present: blits `dirty_rects` from `backbuffer` and submits damage to the OS compositor.
    fn present_with_damage(
        &mut self,
        backbuffer: &Backbuffer,
        dirty_rects: &[Rect],
        show_dirty_overlay: bool,
    ) -> Result<(), String>;
}

/// 非侵入式调试叠加层：仅在 `SDL_WindowSurface` 上绘制红框，依靠 `Backbuffer` 还原旧红框边缘。
/// Non-intrusive debug overlay drawn strictly onto `SDL_WindowSurface`, never into `Backbuffer`.
struct DebugOverlay {
    prev_rects: Vec<Rect>,
    prev_enabled: bool,
}

impl DebugOverlay {
    fn new(enabled: bool) -> Self {
        Self {
            prev_rects: Vec::new(),
            prev_enabled: enabled,
        }
    }

    fn clear(&mut self) {
        self.prev_rects.clear();
    }

    fn sync_enabled(&mut self, enabled: bool) {
        self.prev_enabled = enabled;
    }

    fn needs_clear(&self, enabled: bool) -> bool {
        self.prev_enabled && !enabled && !self.prev_rects.is_empty()
    }

    /// 取出上一帧红框的 2px 边缘条带，以便从纯净 `Backbuffer` 还原像素。
    /// Drains 2px perimeter strips from previous outlines so clean pixels can be blitted back.
    fn take_restore_strips(
        &mut self,
        enabled: bool,
        has_ui_damage: bool,
        bounds: Rect,
    ) -> Vec<Rect> {
        let toggled_off = self.prev_enabled && !enabled;
        self.prev_enabled = enabled;
        if !has_ui_damage && !toggled_off {
            return Vec::new();
        }
        self.prev_rects
            .drain(..)
            .flat_map(|r| r.border_strips(DEBUG_BORDER_THICKNESS))
            .map(|s| s.intersect(bounds))
            .filter(|s| !s.is_empty())
            .collect()
    }

    fn draw_and_record(&mut self, canvas: &mut Canvas<'_>, dirty_rects: &[Rect], enabled: bool) {
        if enabled {
            for &dirty in dirty_rects {
                canvas.set_clip(dirty);
                canvas.stroke_rect(dirty, DEBUG_BORDER_THICKNESS, DEBUG_OUTLINE_COLOR);
            }
            self.prev_rects = dirty_rects.to_vec();
        } else {
            self.prev_rects.clear();
        }
    }
}

/// 跨帧持久保存的 SDL2 呈现器状态 / Cross-frame SDL2 presenter state.
pub struct SdlPresenter {
    overlay: DebugOverlay,
    last_surface_size: (u32, u32),
}

impl SdlPresenter {
    pub fn new(show_dirty_overlay: bool) -> Self {
        Self {
            overlay: DebugOverlay::new(show_dirty_overlay),
            last_surface_size: (0, 0),
        }
    }

    /// 绑定当前帧的 `Window` 与 `EventPump` 借用，生成单帧呈现视图。
    /// Binds `Window` and `EventPump` for the current frame; drops cleanly before `set_title` / `wait_event`.
    pub fn bind<'a>(
        &'a mut self,
        window: &'a Window,
        event_pump: &'a EventPump,
    ) -> SdlFramePresenter<'a> {
        SdlFramePresenter {
            state: self,
            window,
            event_pump,
        }
    }
}

/// 单帧 SDL2 呈现视图（实现 `Presenter` trait）/ Per-frame SDL2 presenter view implementing `Presenter`.
pub struct SdlFramePresenter<'a> {
    state: &'a mut SdlPresenter,
    window: &'a Window,
    event_pump: &'a EventPump,
}

impl Presenter for SdlFramePresenter<'_> {
    fn surface_spec(&self) -> Result<SurfaceSpec, String> {
        // 注意：故意不用 `SDL_Renderer`，而是直接取 `WindowSurfaceRef`，
        // 这样才能显式掌控 CPU 光栅化与 `SDL_UpdateWindowSurfaceRects` 局部提交。
        // Deliberately use `WindowSurfaceRef` instead of `SDL_Renderer` to keep CPU rasterization
        // and `SDL_UpdateWindowSurfaceRects` partial present completely explicit.
        let surface = self.window.surface(self.event_pump)?;
        let (w, h) = surface.size();
        let format = format_from_sdl(surface.pixel_format_enum())?;
        Ok(SurfaceSpec {
            width: w as i32,
            height: h as i32,
            format,
        })
    }

    fn needs_overlay_clear(&self, show_dirty_overlay: bool) -> bool {
        self.state.overlay.needs_clear(show_dirty_overlay)
    }

    fn sync_overlay(&mut self, show_dirty_overlay: bool) {
        self.state.overlay.sync_enabled(show_dirty_overlay);
    }

    fn present_with_damage(
        &mut self,
        backbuffer: &Backbuffer,
        dirty_rects: &[Rect],
        show_dirty_overlay: bool,
    ) -> Result<(), String> {
        let mut surface = self.window.surface(self.event_pump)?;
        let size = surface.size();
        if size != self.state.last_surface_size {
            self.state.last_surface_size = size;
            self.state.overlay.clear();
        }

        let surf_rect = Rect::new(0, 0, size.0 as i32, size.1 as i32);
        let pitch = surface.pitch() as usize;
        let fmt = format_from_sdl(surface.pixel_format_enum())?;

        let restore_strips = self.state.overlay.take_restore_strips(
            show_dirty_overlay,
            !dirty_rects.is_empty(),
            surf_rect,
        );

        surface.with_lock_mut(|dst_buf| {
            for &strip in &restore_strips {
                backbuffer.blit_rect(strip, dst_buf, pitch);
            }
            for &dirty in dirty_rects {
                backbuffer.blit_rect(dirty, dst_buf, pitch);
            }
            let mut win_canvas = Canvas::new(dst_buf, surf_rect.w, surf_rect.h, pitch, fmt);
            self.state
                .overlay
                .draw_and_record(&mut win_canvas, dirty_rects, show_dirty_overlay);
        });

        let sdl_rects: Vec<sdl2::rect::Rect> = restore_strips
            .iter()
            .chain(dirty_rects.iter())
            .filter_map(|&r| rect_to_sdl(r))
            .collect();
        if !sdl_rects.is_empty() {
            surface.update_window_rects(&sdl_rects)?;
        }

        Ok(())
    }
}

fn rect_to_sdl(r: Rect) -> Option<sdl2::rect::Rect> {
    if r.is_empty() {
        None
    } else {
        Some(sdl2::rect::Rect::new(r.x, r.y, r.w as u32, r.h as u32))
    }
}

fn format_from_sdl(fmt: PixelFormatEnum) -> Result<PixelFormatSpec, String> {
    let masks = fmt.into_masks()?;
    PixelFormatSpec::from_masks(
        masks.bpp as i32,
        masks.rmask,
        masks.gmask,
        masks.bmask,
        masks.amask,
    )
}
