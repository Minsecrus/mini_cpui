//! mini_cpui 入口 & 事件驱动主循环 / Entry Point & Event-Driven Main Loop
//!
//! ── 四步 Dirty-Rect 渲染管线归属总览 / The 4-Step Dirty-Rect Pipeline ──────────
//!   第 1 步 · 标记脏区 / Step 1 · Invalidate & Diff  ── 归「UI 框架层」
//!     - `ui.rs` (1a)           : `Ui`, `InputState`, `UiPersist`, `WidgetId`, `ColumnLayout`, `theme`
//!                                即时模式控件声明、裁剪栈 `clip_stack`、命中测试，向指令表录图元
//!     - `display_list.rs` (1b) : `DisplayList`, `DrawCmd`, `CmdKind`, `diff_display_lists`
//!                                比对前后两帧指令表，自动上报变动控件的新/旧包围盒
//!
//!   第 2 步 · 合并脏区 / Step 2 · Damage Coalescing  ── 归「合成调度层」
//!     - `damage.rs`            : `DamageTracker` (`add`, `finalize`)
//!                                不动点合并重叠/邻近矩形；超 16 个矩形或 >65% 面积止损退化全屏
//!
//!   第 3 步 · 裁剪重绘 / Step 3 · Clipped Redraw     ──「UI 粗剔除 + 狭义光栅器细裁剪」联手
//!     - `display_list.rs` (3a) : `DisplayList::paint_clipped` —— 画家顺序清背景 + AABB 粗剔除
//!                                （不相交指令直接跳过，连命令都不发给光栅器）
//!     - `raster.rs` (3b)       : `Canvas`, `Backbuffer` —— 狭义无状态画笔（零 UI 概念），
//!                                将像素写入严格夹在 `dirty ∩ cmd.clip` 之内
//!
//!   第 4 步 · 局部提交 / Step 4 · Partial Present    ──「窗口呈现后端 + OS 合成器」联手
//!     - `presenter.rs`         : `Presenter` trait, `SdlPresenter`, `DebugOverlay`
//!                                将 `Backbuffer` 脏区拷贝到 `SDL_WindowSurface`（可选叠加调试红框），
//!                                调用 `update_window_rects` 把脏矩形列表交给 OS 合成器局部刷新桌面
//!
//! ── 模块依赖等级（自底向上严格单向，可直接核对各文件 `use` 头）/ Dependency Hierarchy ──
//!   Level 0 基础层（零依赖）  : `geom.rs`, `font8x8.rs`
//!   Level 1 独立核心原语      : `damage.rs` (仅依赖 geom), `raster.rs` (仅依赖 geom + font8x8)
//!   Level 2 UI 指令与控件     : `display_list.rs` (geom + raster), `ui.rs` (geom + font8x8 + display_list)
//!   Level 3 平台呈现后端      : `presenter.rs` (sdl2 + geom + raster)
//!   Level 4 广义渲染引擎总装  : `engine.rs` (串联 1→2→3→4 步，零 `sdl2` 依赖！)
//!   Level 5 业务应用与系统入口: `demo.rs` (仅依赖 geom + ui), `main.rs` (SDL2 窗口与事件驱动循环)

mod damage;
mod demo;
mod display_list;
mod engine;
mod font8x8;
mod geom;
mod presenter;
mod raster;
mod ui;

use sdl2::event::{Event, WindowEvent};
use sdl2::keyboard::Keycode;
use sdl2::mouse::MouseButton;

use crate::demo::{AppState, build_ui};
use crate::engine::{Engine, FrameStats, RenderOptions};
use crate::geom::Rect;
use crate::presenter::SdlPresenter;
use crate::ui::{InputState, theme};

fn handle_sdl_event(
    event: &Event,
    input: &mut InputState,
    state: &mut AppState,
    engine: &mut Engine,
    running: &mut bool,
) {
    match *event {
        Event::Quit { .. } => *running = false,
        // 窗口暴露或尺寸变化时，OS 表面可能失效或重建，必须标记全屏脏区。
        // OS surface contents may be invalidated or recreated on expose/resize -> full damage.
        Event::Window {
            win_event:
                WindowEvent::Exposed | WindowEvent::Resized(..) | WindowEvent::SizeChanged(..),
            ..
        } => engine.mark_full_damage(),
        Event::KeyDown {
            keycode: Some(key),
            repeat: false,
            ..
        } => match key {
            Keycode::Escape => *running = false,
            Keycode::F1 => state.show_dirty_overlay = !state.show_dirty_overlay,
            Keycode::F2 => state.force_full_redraw = !state.force_full_redraw,
            _ => {}
        },
        Event::MouseMotion { x, y, .. } => {
            input.mouse_x = x;
            input.mouse_y = y;
        }
        Event::MouseButtonDown {
            mouse_btn: MouseButton::Left,
            x,
            y,
            ..
        } => {
            input.mouse_x = x;
            input.mouse_y = y;
            input.mouse_down = true;
            input.mouse_pressed = true;
        }
        Event::MouseButtonUp {
            mouse_btn: MouseButton::Left,
            x,
            y,
            ..
        } => {
            input.mouse_x = x;
            input.mouse_y = y;
            input.mouse_down = false;
            input.mouse_released = true;
        }
        Event::MouseWheel { y, .. } => input.scroll_y += y,
        _ => {}
    }
}

fn format_window_title(state: &AppState, stats: &FrameStats) -> String {
    let mode = if state.force_full_redraw {
        "FULL"
    } else {
        "DIRTY"
    };
    let overlay = if state.show_dirty_overlay {
        "ON"
    } else {
        "OFF"
    };
    format!(
        "mini_cpui | Mode: {mode} (F2) | Rects: {} | Area: {:.1}% | Drawn: {}/{} | Px: {} | {:.2}ms | Overlay: {overlay} (F1)",
        stats.dirty_rects,
        stats.area_pct,
        stats.cmds_drawn,
        stats.cmds_tested,
        stats.pixels_written,
        stats.elapsed_ms,
    )
}

fn main() -> Result<(), String> {
    let sdl_context = sdl2::init()?;
    let video = sdl_context.video()?;
    let mut window = video
        .window("mini_cpui", 960, 640)
        .position_centered()
        .resizable()
        .build()
        .map_err(|e| e.to_string())?;
    let mut event_pump = sdl_context.event_pump()?;

    let mut state = AppState::default();
    let mut input = InputState::default();
    let mut engine = Engine::new();
    let mut presenter = SdlPresenter::new(state.show_dirty_overlay);

    let mut running = true;
    let mut first_frame = true;

    while running {
        if !first_frame {
            // 事件驱动休眠：无事件时 `wait_event()` 阻塞挂起，实现空闲 0% CPU 占用。
            // Event-driven idle: `wait_event()` sleeps at 0% CPU when there is no input.
            let first_ev = event_pump.wait_event();
            handle_sdl_event(&first_ev, &mut input, &mut state, &mut engine, &mut running);

            // 事件合并 (Event Coalescing)：一次排空队列里堆积的输入（如高频鼠标移动），避免逐事件重绘。
            // Drain queued events in one batch so rapid mouse motions coalesce into a single frame.
            for ev in event_pump.poll_iter() {
                handle_sdl_event(&ev, &mut input, &mut state, &mut engine, &mut running);
            }
            if !running {
                break;
            }
        }
        first_frame = false;

        let (win_w, win_h) = window.size();
        input.window_rect = Rect::new(0, 0, win_w as i32, win_h as i32);

        let stats = {
            let mut frame_presenter = presenter.bind(&window, &event_pump);
            engine.render_frame(&mut frame_presenter, &input, |ui, win_rect| {
                build_ui(ui, &mut state, win_rect);
                RenderOptions {
                    clear_color: theme::BG,
                    show_dirty_overlay: state.show_dirty_overlay,
                    force_full_redraw: state.force_full_redraw,
                }
            })?
        };
        if let Some(stats) = stats {
            let _ = window.set_title(&format_window_title(&state, &stats));
        }

        input.end_frame();
    }

    Ok(())
}
