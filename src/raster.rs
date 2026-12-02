//! 第 3b 层（细裁剪）：狭义无状态 CPU 光栅器与纯净离屏缓冲
//! Layer 3b (Fine Clipping): Narrow Stateless CPU Rasterizer & Pure Offscreen Backbuffer
//!
//! 狭义光栅器（类似 Skia / Cairo）本质只是一支“戴着 `clip` 镣铐的无状态画笔”：
//! 它只依赖 `geom` 与 `font8x8`，对上层 UI 控件、`DisplayList`、脏区调度和 SDL2 一无所知。
//! Like Skia or Cairo, this narrow rasterizer is a stateless brush locked to `Canvas::clip`:
//! it depends only on `geom` and `font8x8`, knowing nothing about `DisplayList`, widgets, or SDL2.

use crate::font8x8;
use crate::geom::{Color, PixelFormatSpec, Rect};

/// 纯净的离屏 32bpp UI 像素缓冲（与窗口展示表面隔离，不混入任何调试红框）。
/// Pure retained offscreen 32bpp UI pixel buffer, isolated from presentation debug overlays.
#[derive(Default)]
pub struct Backbuffer {
    pixels: Vec<u8>,
    width: i32,
    height: i32,
    pitch: usize,
    fmt: PixelFormatSpec,
}

impl Backbuffer {
    pub fn new() -> Self {
        Self::default()
    }

    /// 当尺寸或像素格式变化时重建缓冲，若重新分配则返回 `true`。
    /// Resizes the backbuffer when dimensions or pixel format change. Returns `true` if reallocated.
    pub fn ensure_size(&mut self, width: i32, height: i32, fmt: PixelFormatSpec) -> bool {
        let w = width.max(0);
        let h = height.max(0);
        if self.width == w && self.height == h && self.fmt == fmt {
            return false;
        }
        self.width = w;
        self.height = h;
        self.pitch = (w as usize) * 4;
        self.fmt = fmt;
        self.pixels.clear();
        self.pixels.resize(self.pitch * (h as usize), 0);
        true
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    pub fn canvas(&mut self) -> Canvas<'_> {
        Canvas::new(
            &mut self.pixels,
            self.width,
            self.height,
            self.pitch,
            self.fmt,
        )
    }

    /// 按行 stride 安全拷贝 `rect` 区域像素到目标展示缓冲。
    /// Stride-safe row-by-row copy of `rect` pixels into the destination presentation buffer.
    pub fn blit_rect(&self, rect: Rect, dst_buf: &mut [u8], dst_pitch: usize) {
        let r = rect.intersect(self.bounds());
        if r.is_empty() {
            return;
        }
        let row_bytes = (r.w as usize) * 4;
        let x_bytes = (r.x as usize) * 4;
        for y in r.y..r.bottom() {
            let src_start = (y as usize) * self.pitch + x_bytes;
            let dst_start = (y as usize) * dst_pitch + x_bytes;
            if src_start + row_bytes > self.pixels.len() || dst_start + row_bytes > dst_buf.len() {
                continue;
            }
            dst_buf[dst_start..dst_start + row_bytes]
                .copy_from_slice(&self.pixels[src_start..src_start + row_bytes]);
        }
    }
}

/// 借用 32bpp 像素缓冲的短期绘图视图，所有像素写入严格受限于 `clip`。
/// Short-lived 32bpp drawing view; every pixel write is strictly clamped to `clip`.
pub struct Canvas<'a> {
    buf: &'a mut [u8],
    width: i32,
    height: i32,
    pitch: usize,
    fmt: PixelFormatSpec,
    clip: Rect,
    pub pixels_written: u64,
}

impl<'a> Canvas<'a> {
    pub fn new(
        buf: &'a mut [u8],
        width: i32,
        height: i32,
        pitch: usize,
        fmt: PixelFormatSpec,
    ) -> Self {
        let surface_bounds = Rect::new(0, 0, width, height);
        Self {
            buf,
            width,
            height,
            pitch,
            fmt,
            clip: surface_bounds,
            pixels_written: 0,
        }
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    pub fn set_clip(&mut self, clip: Rect) {
        self.clip = clip.intersect(self.bounds());
    }

    #[inline]
    fn write_pixel_unchecked(&mut self, x: i32, y: i32, color: Color) {
        let offset = (y as usize) * self.pitch + (x as usize) * 4;
        if offset + 4 > self.buf.len() {
            return;
        }
        let px_bytes = &mut self.buf[offset..offset + 4];
        let out = if color.a == 255 {
            self.fmt.pack(color)
        } else {
            let dst = u32::from_ne_bytes([px_bytes[0], px_bytes[1], px_bytes[2], px_bytes[3]]);
            self.fmt.blend_over(dst, color)
        };
        px_bytes.copy_from_slice(&out.to_ne_bytes());
        self.pixels_written += 1;
    }

    pub fn fill_rect(&mut self, rect: Rect, color: Color) {
        if color.a == 0 {
            return;
        }
        let d = rect.intersect(self.clip);
        if d.is_empty() {
            return;
        }

        if color.a == 255 {
            let packed = self.fmt.pack(color).to_ne_bytes();
            for y in d.y..d.bottom() {
                let row_start = (y as usize) * self.pitch + (d.x as usize) * 4;
                let row_end = row_start + (d.w as usize) * 4;
                if row_end > self.buf.len() {
                    continue;
                }
                for chunk in self.buf[row_start..row_end].chunks_exact_mut(4) {
                    chunk.copy_from_slice(&packed);
                }
            }
            self.pixels_written += d.area() as u64;
        } else {
            for y in d.y..d.bottom() {
                for x in d.x..d.right() {
                    self.write_pixel_unchecked(x, y, color);
                }
            }
        }
    }

    pub fn stroke_rect(&mut self, rect: Rect, thickness: i32, color: Color) {
        if rect.is_empty() || thickness <= 0 || color.a == 0 {
            return;
        }
        for strip in rect.border_strips(thickness) {
            self.fill_rect(strip, color);
        }
    }

    pub fn fill_rounded_rect(&mut self, rect: Rect, radius: i32, color: Color) {
        if rect.is_empty() || color.a == 0 {
            return;
        }
        let r = radius.clamp(0, rect.w.min(rect.h) / 2);
        if r <= 0 {
            self.fill_rect(rect, color);
            return;
        }
        let d = rect.intersect(self.clip);
        if d.is_empty() {
            return;
        }

        // 先用快速矩形填充绘制无圆角的中间三条带，只对 4 个圆角象限逐像素计算 SDF 抗锯齿覆盖率。
        // Fast-fill the 3 non-corner interior bands, and only compute analytical AA on the 4 corner quadrants.
        let inner_w = rect.w - 2 * r;
        if inner_w > 0 {
            self.fill_rect(Rect::new(rect.x + r, rect.y, inner_w, r), color);
            self.fill_rect(Rect::new(rect.x + r, rect.bottom() - r, inner_w, r), color);
        }
        let mid_h = rect.h - 2 * r;
        if mid_h > 0 {
            self.fill_rect(Rect::new(rect.x, rect.y + r, rect.w, mid_h), color);
        }

        // 四个圆角象限采用 1px 解析抗锯齿 / Four corner quadrants with 1px analytical anti-aliasing.
        let corners = [
            // (圆角区域, 圆心 X, 圆心 Y) / (corner_region, circle_center_x, circle_center_y)
            (
                Rect::new(rect.x, rect.y, r, r),
                (rect.x + r) as f32,
                (rect.y + r) as f32,
            ),
            (
                Rect::new(rect.right() - r, rect.y, r, r),
                (rect.right() - r) as f32,
                (rect.y + r) as f32,
            ),
            (
                Rect::new(rect.x, rect.bottom() - r, r, r),
                (rect.x + r) as f32,
                (rect.bottom() - r) as f32,
            ),
            (
                Rect::new(rect.right() - r, rect.bottom() - r, r, r),
                (rect.right() - r) as f32,
                (rect.bottom() - r) as f32,
            ),
        ];

        let rf = r as f32;
        for (region, cx, cy) in corners {
            let clipped = region.intersect(self.clip);
            if clipped.is_empty() {
                continue;
            }
            for y in clipped.y..clipped.bottom() {
                let dy = (y as f32 + 0.5) - cy;
                for x in clipped.x..clipped.right() {
                    let dx = (x as f32 + 0.5) - cx;
                    let dist = (dx * dx + dy * dy).sqrt();
                    let cov = (rf - dist + 0.5).clamp(0.0, 1.0);
                    if cov <= 0.0 {
                        continue;
                    }
                    let eff_a = ((color.a as f32) * cov).round() as u8;
                    if eff_a > 0 {
                        let px_color = Color::rgba(color.r, color.g, color.b, eff_a);
                        self.write_pixel_unchecked(x, y, px_color);
                    }
                }
            }
        }
    }

    pub fn draw_text(&mut self, x: i32, y: i32, text: &str, scale: i32, color: Color) {
        if text.is_empty() || color.a == 0 {
            return;
        }
        let s = scale.max(1);
        let glyph_h = 8 * s;

        let mut cursor_x = x;
        for ch in text.chars() {
            let (rows, m) = font8x8::glyph_metrics(ch);
            if m.width > 0 {
                let glyph_rect = Rect::new(cursor_x, y, (m.width as i32) * s, glyph_h);
                if glyph_rect.intersects(self.clip) {
                    for (row_idx, &bits) in rows.iter().enumerate() {
                        if bits == 0 {
                            continue;
                        }
                        for col_idx in m.left_col..(m.left_col + m.width) {
                            // `0x80` (`0b1000_0000`) 逐列右移，依次检测第 0..8 列像素是否为 1。
                            // Shift `0x80` (`0b1000_0000`) right by `col_idx` to test each pixel left-to-right.
                            if (bits & (0x80 >> col_idx)) != 0 {
                                let px_rect = Rect::new(
                                    cursor_x + ((col_idx - m.left_col) as i32) * s,
                                    y + (row_idx as i32) * s,
                                    s,
                                    s,
                                );
                                self.fill_rect(px_rect, color);
                            }
                        }
                    }
                }
            }
            cursor_x += (m.advance as i32) * s;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_pixel(buf: &[u8], pitch: usize, x: i32, y: i32) -> u32 {
        let off = (y as usize) * pitch + (x as usize) * 4;
        u32::from_ne_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
    }

    #[test]
    fn fine_clip_never_writes_outside_clip_rect() {
        let w = 32;
        let h = 32;
        let pitch = (w as usize) * 4;
        let fmt = PixelFormatSpec::argb8888();
        let mut buf = vec![0u8; pitch * (h as usize)];

        let mut canvas = Canvas::new(&mut buf, w, h, pitch, fmt);
        let clip = Rect::new(8, 10, 10, 12);
        canvas.set_clip(clip);
        canvas.fill_rect(Rect::new(0, 0, w, h), Color::rgb(200, 100, 50));

        assert_eq!(canvas.pixels_written, 120);
        let expected = fmt.pack(Color::rgb(200, 100, 50));
        for y in 0..h {
            for x in 0..w {
                let px = read_pixel(&buf, pitch, x, y);
                if clip.contains_point(x, y) {
                    assert_eq!(px, expected, "pixel inside clip ({x}, {y}) mismatch");
                } else {
                    assert_eq!(px, 0, "pixel outside clip ({x}, {y}) was modified");
                }
            }
        }
    }

    #[test]
    fn rounded_rect_and_text_respect_clip_bounds() {
        let w = 48;
        let h = 32;
        let pitch = (w as usize) * 4;
        let fmt = PixelFormatSpec::argb8888();
        let mut buf = vec![0u8; pitch * (h as usize)];

        let mut canvas = Canvas::new(&mut buf, w, h, pitch, fmt);
        let clip = Rect::new(10, 6, 20, 16);
        canvas.set_clip(clip);
        canvas.fill_rounded_rect(Rect::new(4, 2, 36, 28), 6, Color::rgb(64, 180, 255));
        canvas.draw_text(2, 8, "HELLO", 2, Color::rgb(255, 255, 255));

        for y in 0..h {
            for x in 0..w {
                if !clip.contains_point(x, y) {
                    assert_eq!(
                        read_pixel(&buf, pitch, x, y),
                        0,
                        "pixel ({x}, {y}) leaked outside clip"
                    );
                }
            }
        }
    }

    #[test]
    fn backbuffer_blit_rect_copies_only_target_region() {
        let fmt = PixelFormatSpec::argb8888();
        let mut bb = Backbuffer::new();
        assert!(bb.ensure_size(16, 12, fmt));
        assert!(!bb.ensure_size(16, 12, fmt));

        {
            let mut canvas = bb.canvas();
            canvas.fill_rect(Rect::new(0, 0, 16, 12), Color::rgb(12, 34, 56));
        }

        // 使用带填充步长的目标 pitch 验证行跨距处理 / Use a padded destination pitch to verify stride handling.
        let dst_pitch = 20 * 4;
        let mut dst = vec![0u8; dst_pitch * 12];
        let dirty = Rect::new(4, 3, 6, 5);
        bb.blit_rect(dirty, &mut dst, dst_pitch);

        let expected = fmt.pack(Color::rgb(12, 34, 56));
        for y in 0..12 {
            for x in 0..16 {
                let px = read_pixel(&dst, dst_pitch, x, y);
                if dirty.contains_point(x, y) {
                    assert_eq!(px, expected, "dirty pixel ({x}, {y}) not blitted");
                } else {
                    assert_eq!(px, 0, "clean pixel ({x}, {y}) overwritten");
                }
            }
        }
    }
}
