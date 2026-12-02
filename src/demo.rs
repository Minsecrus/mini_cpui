//! 示例应用层 / Userland Demo Application
//!
//! 这一层完全不知道「脏矩形、Backbuffer、像素或 SDL2」的存在。
//! 业务代码每帧只需用即时模式 API 描述「界面长什么样」并响应交互；
//! 下层引擎会自动对比前后帧指令、推导脏区并局部重绘。
//!
//! This layer has zero knowledge of dirty rects, pixels, or SDL2.
//! Application code simply describes *what* the UI looks like each frame;
//! the engine derives dirty regions automatically via display-list diffing.

use crate::geom::Rect;
use crate::ui::{ColumnLayout, Ui, theme};

/// 应用业务状态 / Application state owned by userland code.
pub struct AppState {
    pub show_dirty_overlay: bool,
    pub force_full_redraw: bool,
    pub counter: i32,
    pub box_x_ratio: f32,
    pub tile_toggled: [bool; 48],
    pub selected_item: Option<usize>,
    pub scroll_offset: i32,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            show_dirty_overlay: true,
            force_full_redraw: false,
            counter: 0,
            box_x_ratio: 0.25,
            tile_toggled: [false; 48],
            selected_item: None,
            scroll_offset: 0,
        }
    }
}

/// 每帧即时模式 UI 构建入口 / Per-frame immediate-mode UI builder.
pub fn build_ui(ui: &mut Ui<'_>, state: &mut AppState, win_rect: Rect) {
    let content = win_rect.inset(20);
    let left_w = 360.min((content.w - 180).max(220));
    let (left_col, right_col) = content.split_left(left_w, 18);
    let (ctrl_rect, scroll_rect) = left_col.split_top(300, 16);

    build_controls_panel(ui, state, ctrl_rect);
    build_scroll_panel(ui, state, scroll_rect);
    build_tile_grid(ui, state, right_col);
}

/// 左侧控制面板：展示局部控件脏区更新，以及滑块移动方块时的「旧位置+新位置」无残影重绘。
/// Left controls panel: demonstrates local widget invalidation and ghost-free
/// `old_rect + new_rect` invalidation when moving the green box.
fn build_controls_panel(ui: &mut Ui<'_>, state: &mut AppState, rect: Rect) {
    ui.panel(rect, theme::PANEL_BG, theme::PANEL_BORDER);

    let mut col = ColumnLayout::new(rect.inset(16), 8);
    let title_row = col.take(18);
    ui.text(
        title_row.x,
        title_row.y,
        "mini_cpui (SDL2 + Rust)",
        2,
        theme::TEXT_PRIMARY,
    );

    let count_row = col.take(18);
    ui.text(
        count_row.x,
        count_row.y,
        format!("Counter: {}", state.counter),
        2,
        theme::TEXT_ACCENT,
    );

    let btn_row = col.take(32);
    if ui.button("dec", btn_row.column(0, 3, 10), "-1", None) {
        state.counter -= 1;
    }
    if ui.button(
        "inc",
        btn_row.column(1, 3, 10),
        "+1",
        Some(theme::ACCENT_BUTTON),
    ) {
        state.counter += 1;
    }
    if ui.button("reset", btn_row.column(2, 3, 10), "Reset", None) {
        state.counter = 0;
    }

    col.space(4);
    ui.checkbox(
        "show_dirty",
        col.take(24),
        "Show Dirty Rects (F1)",
        &mut state.show_dirty_overlay,
    );
    ui.checkbox(
        "force_full",
        col.take(24),
        "Force Full Redraw (F2)",
        &mut state.force_full_redraw,
    );

    col.space(4);
    ui.slider(
        "box_slider",
        col.take(46),
        "Box Position",
        &mut state.box_x_ratio,
        0.0,
        1.0,
    );

    // 可移动方块轨道：拖动滑块时，旧位置与新位置都会被自动标记为脏区，因此不会留下残影。
    // Movable box track: both old and new bounds are dirtied automatically to prevent ghost trails.
    let track = col.take(52);
    ui.rounded_rect(track, 6, theme::SURFACE_DARK);
    ui.stroke_rect(track, 1, theme::SURFACE_BORDER);
    ui.fill_rect(
        Rect::new(
            track.x + 12,
            track.y + track.h / 2 - 1,
            (track.w - 24).max(0),
            2,
        ),
        theme::TRACK_BG,
    );

    let box_w = 42;
    let box_h = 36;
    let travel = (track.w - box_w - 16).max(0);
    let box_x = track.x + 8 + ((travel as f32) * state.box_x_ratio).round() as i32;
    let box_y = track.y + (track.h - box_h) / 2;
    ui.rounded_rect(Rect::new(box_x, box_y, box_w, box_h), 6, theme::SUCCESS);
}

/// 左侧滚动列表：展示裁剪栈 `clip_stack` 与脏区矩形求交的双重裁剪效果。
/// Left scroll list: demonstrates nested `clip_stack ∩ dirty_rect` clipping.
fn build_scroll_panel(ui: &mut Ui<'_>, state: &mut AppState, rect: Rect) {
    const ROW_H: i32 = 34;
    const ROW_GAP: i32 = 6;
    const ITEM_COUNT: i32 = 20;
    let content_h = ITEM_COUNT * (ROW_H + ROW_GAP) - ROW_GAP;

    ui.scroll_area(
        rect,
        &mut state.scroll_offset,
        content_h,
        |ui, inner, offset| {
            for idx in 0..ITEM_COUNT {
                let y = inner.y + idx * (ROW_H + ROW_GAP) - offset;
                let row_rect = Rect::new(inner.x, y, inner.w, ROW_H);
                if !row_rect.intersects(inner) {
                    continue;
                }
                let selected = state.selected_item == Some(idx as usize);
                let accent = selected.then_some(theme::ACCENT_SELECTED);
                let label = format!("Scroll Item #{:02}", idx + 1);
                if ui.button(("scroll_item", idx), row_rect, &label, accent) {
                    state.selected_item = Some(idx as usize);
                }
            }
        },
    );
}

/// 右侧 6×8 网格：展示「粗剔除 (Broad-phase Culling)」——悬停单个格子时，其余 90%+ 指令被直接跳过。
/// Right 6x8 tile grid: showcases broad-phase command culling and <2% pixel redraw on hover.
fn build_tile_grid(ui: &mut Ui<'_>, state: &mut AppState, rect: Rect) {
    ui.panel(rect, theme::PANEL_BG, theme::PANEL_BORDER);

    let inner = rect.inset(16);
    let (header, grid_area) = inner.split_top(24, 8);
    ui.text(
        header.x,
        header.y,
        "6x8 Tile Grid (Hover/Click)",
        2,
        theme::TEXT_PRIMARY,
    );

    const COLS: i32 = 8;
    const ROWS: i32 = 6;
    const GAP: i32 = 8;
    let cell_w = ((grid_area.w - (COLS - 1) * GAP) / COLS).max(12);
    let cell_h = ((grid_area.h - (ROWS - 1) * GAP) / ROWS).max(12);

    for r in 0..ROWS {
        for c in 0..COLS {
            let idx = (r * COLS + c) as usize;
            let tile_rect = Rect::new(
                grid_area.x + c * (cell_w + GAP),
                grid_area.y + r * (cell_h + GAP),
                cell_w,
                cell_h,
            );
            let accent = Some(if state.tile_toggled[idx] {
                theme::WARNING
            } else {
                theme::TILE_BG
            });
            let label = format!("{:02}", idx + 1);
            if ui.button(("tile", idx), tile_rect, &label, accent) {
                state.tile_toggled[idx] = !state.tile_toggled[idx];
            }
        }
    }
}
