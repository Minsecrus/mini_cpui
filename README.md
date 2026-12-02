# mini_cpui

一个面向教学的 **Rust + SDL2**（纯 CPU 软件光栅化，不使用 `SDL_Renderer` / GPU）极简即时模式 UI 框架原型，完整展示「**UI 框架 → 狭义光栅器 → 窗口呈现后端 / OS 合成器**」是如何接力完成 Dirty Rect（脏矩形局部重绘）的。

## 四步管线与模块归属（零跨层泄漏）

打开任意源码文件检查顶部的 `use` 声明，即可直接验证下表的单向依赖边界（全工程仅 `main.rs` 与 `presenter.rs` 接触 `sdl2`）：

| 管线环节 / 层级 | 源码文件 | 允许依赖 (`use`) | 核心职责 |
| :--- | :--- | :--- | :--- |
| **基础层 (Level 0)** | [src/geom.rs](src/geom.rs)、[src/font8x8.rs](src/font8x8.rs) | *(零依赖)* | `Rect` 几何切片、`Color`、`PixelFormatSpec` 32bpp 掩码运算、内置 8×8 点阵字库。 |
| **第 2 步：合并脏区** | [src/damage.rs](src/damage.rs) | `geom` | 合成调度层 `DamageTracker`：不动点合并重叠/邻近脏矩形；超 16 个矩形或 >65% 面积时退化为全屏重绘。 |
| **第 3b 步：狭义光栅器（细裁剪）** | [src/raster.rs](src/raster.rs) | `geom`, `font8x8` | 无状态画笔 `Canvas` + 纯净离屏缓冲 `Backbuffer`：对 UI 控件与指令一无所知，只负责在 `clip` 框内画像素。 |
| **第 1b & 3a 步：指令 Diff 与粗剔除** | [src/display_list.rs](src/display_list.rs) | `geom`, `raster` | `diff_display_lists` 对比前后帧自动推导新/旧脏区；`DisplayList::paint_clipped` 做 AABB **粗剔除**（不相交指令直接跳过，不发给 `Canvas`）。 |
| **第 1a 步：即时模式 UI 框架** | [src/ui.rs](src/ui.rs) | `geom`, `font8x8`, `display_list` | `Ui` 控件 API（`button` / `checkbox` / `slider` / `scroll_area`）、`clip_stack` 嵌套裁剪与命中测试。 |
| **第 4 步：窗口呈现后端（局部提交）** | [src/presenter.rs](src/presenter.rs) | `sdl2`, `geom`, `raster` | `Presenter` 抽象接口与 `SdlPresenter`：将 `Backbuffer` 脏区拷贝至 `SDL_WindowSurface`，非侵入式叠加 `DebugOverlay` 红框后调用 `update_window_rects` 提交给 OS 合成器。 |
| **广义渲染引擎总装** | [src/engine.rs](src/engine.rs) | 内部模块（**零 `sdl2` 依赖**） | `Engine::render_frame`：纯粹按 `1 → 2 → 3 → 4` 顺序串联四步流水线，可配合 `MockPresenter` 无窗口运行单元测试。 |
| **应用层 & 系统入口** | [src/demo.rs](src/demo.rs)、[src/main.rs](src/main.rs) | `demo` 仅依赖 `geom` + `ui` | `demo.rs` 编写纯业务界面；`main.rs` 负责 `wait_event()` 0% CPU 休眠与 `poll_iter()` 输入事件合并。 |

## 推荐阅读顺序 / Suggested Reading Order

1. [src/main.rs](src/main.rs)：先看文件头的四步总览与 `wait_event` 事件驱动主循环。
2. [src/demo.rs](src/demo.rs)：体验业务层如何在完全不知道“脏矩形”的情况下声明 UI。
3. [src/engine.rs](src/engine.rs)：只需 50 行即可看清广义渲染引擎如何把 1 → 2 → 3 → 4 步组装起来。
4. [src/ui.rs](src/ui.rs) → [src/display_list.rs](src/display_list.rs)：看即时模式如何录指令、做帧间 Diff（1b）以及做粗剔除（3a）。
5. [src/damage.rs](src/damage.rs)：看脏区不动点合并与全屏止损退化（第 2 步）。
6. [src/raster.rs](src/raster.rs) → [src/geom.rs](src/geom.rs) / [src/font8x8.rs](src/font8x8.rs)：看无状态光栅器如何锁死 `clip` 细裁剪画像素（第 3b 步）。
7. [src/presenter.rs](src/presenter.rs)：看离屏缓冲如何与调试框分离，并通过 `SDL_UpdateWindowSurfaceRects` 局部提交给操作系统（第 4 步）。

## 交互说明

- **F1 / `Show Dirty Rects`**：开关脏区红色高亮框（默认开启，可直观看到每次交互仅重绘极小区域）。
- **F2 / `Force Full Redraw`**：切换「脏区局部重绘 (`DIRTY`)」与「全屏重绘 (`FULL`)」，对比窗口标题栏中的重绘面积占比与耗时。
- **右侧 6×8 网格**：鼠标快速划过或点击方格，观察粗剔除与 <5% 局部重绘。
- **`Box Position` 滑块**：拖动滑块移动绿色方块，观察 `old_rect + new_rect` 双脏区消除残影。
- **左侧滚动列表**：在列表区滚轮滚动，观察容器 `clip_stack` 与脏区矩形的双重裁剪交集。

## 编译与运行

```bash
cargo test
cargo run
```

> **Windows 构建提示**：本项目使用 `sdl2` 的 `bundled` + `static-link` 特性从源码编译 SDL2。若系统 `PATH` 中存在较旧的第三方 `cmake`，请将 `CMAKE` 环境变量指向新版 CMake 或 Visual Studio 自带的 `cmake.exe` 后再构建，例如：
>
> ```powershell
> $env:CMAKE = "<VS安装目录>\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe"
> cargo run
> ```
