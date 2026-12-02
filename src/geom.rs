//! 基础几何、色彩与 32bpp 像素格式（零外部依赖纯数学层）
//! Foundation Layer: Core 2D Geometry, Color & 32bpp Pixel Format Math (Zero Dependencies)

/// 窗口像素坐标系下的轴对齐整数矩形 / Axis-aligned integer rectangle in window pixel coordinates.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub const fn is_empty(self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub const fn right(self) -> i32 {
        self.x.saturating_add(self.w)
    }

    pub const fn bottom(self) -> i32 {
        self.y.saturating_add(self.h)
    }

    pub const fn area(self) -> i64 {
        if self.is_empty() {
            0
        } else {
            self.w as i64 * self.h as i64
        }
    }

    pub const fn contains_point(self, px: i32, py: i32) -> bool {
        !self.is_empty() && px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }

    pub fn intersect(self, other: Rect) -> Rect {
        if self.is_empty() || other.is_empty() {
            return Rect::default();
        }
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        if x1 > x0 && y1 > y0 {
            Rect::new(x0, y0, x1 - x0, y1 - y0)
        } else {
            Rect::default()
        }
    }

    pub fn intersects(self, other: Rect) -> bool {
        !self.intersect(other).is_empty()
    }

    /// 若 `self` 与 `other` 相交或间距不超过 `pad` 像素则返回 `true`。
    /// Returns true if `self` and `other` overlap or are within `pad` pixels of each other.
    pub fn overlaps_or_adjacent(self, other: Rect, pad: i32) -> bool {
        if self.is_empty() || other.is_empty() {
            return false;
        }
        self.inflate(pad).intersects(other)
    }

    pub fn union(self, other: Rect) -> Rect {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self.right().max(other.right());
        let y1 = self.bottom().max(other.bottom());
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    pub fn inflate(self, px: i32) -> Rect {
        if self.is_empty() {
            return Rect::default();
        }
        let w = self.w.saturating_add(px.saturating_mul(2));
        let h = self.h.saturating_add(px.saturating_mul(2));
        if w <= 0 || h <= 0 {
            Rect::default()
        } else {
            Rect::new(self.x.saturating_sub(px), self.y.saturating_sub(px), w, h)
        }
    }

    /// 从四边均匀内缩 `px` 像素 / Shrinks the rectangle evenly on all four sides by `px` pixels.
    pub fn inset(self, px: i32) -> Rect {
        self.inflate(-px)
    }

    /// 从左侧切出 `width` 宽度，返回由 `gap` 隔开的 `(left, remainder)`。
    /// Slices `width` pixels from the left edge, returning `(left, remainder)` separated by `gap`.
    pub fn split_left(self, width: i32, gap: i32) -> (Rect, Rect) {
        let left_w = width.clamp(0, self.w);
        let left = Rect::new(self.x, self.y, left_w, self.h);
        let rest_x = self.x + left_w + gap.max(0);
        let rest_w = (self.right() - rest_x).max(0);
        (left, Rect::new(rest_x, self.y, rest_w, self.h))
    }

    /// 从顶部切出 `height` 高度，返回由 `gap` 隔开的 `(top, remainder)`。
    /// Slices `height` pixels from the top edge, returning `(top, remainder)` separated by `gap`.
    pub fn split_top(self, height: i32, gap: i32) -> (Rect, Rect) {
        let top_h = height.clamp(0, self.h);
        let top = Rect::new(self.x, self.y, self.w, top_h);
        let rest_y = self.y + top_h + gap.max(0);
        let rest_h = (self.bottom() - rest_y).max(0);
        (top, Rect::new(self.x, rest_y, self.w, rest_h))
    }

    /// 返回由 `gap` 隔开的 `count` 等宽列中的第 `index` 列。
    /// Returns the `index`-th column out of `count` equal-width columns separated by `gap`.
    pub fn column(self, index: i32, count: i32, gap: i32) -> Rect {
        if count <= 0 || index < 0 || index >= count || self.is_empty() {
            return Rect::default();
        }
        let g = gap.max(0);
        let col_w = ((self.w - (count - 1) * g) / count).max(0);
        Rect::new(self.x + index * (col_w + g), self.y, col_w, self.h)
    }

    /// 返回宽度为 `thickness` 的最多 4 条互不重叠内边缘条带。
    /// Returns up to 4 non-overlapping inner edge strips of width `thickness`.
    pub fn border_strips(self, thickness: i32) -> [Rect; 4] {
        if self.is_empty() || thickness <= 0 {
            return [Rect::default(); 4];
        }
        let t = thickness.min(self.w / 2).min(self.h / 2).max(1);
        let inner_h = (self.h - 2 * t).max(0);
        [
            Rect::new(self.x, self.y, self.w, t),
            Rect::new(self.x, self.bottom() - t, self.w, t),
            Rect::new(self.x, self.y + t, t, inner_h),
            Rect::new(self.right() - t, self.y + t, t, inner_h),
        ]
    }
}

/// 8 位 sRGB 通道的 RGBA 颜色 / RGBA color in 8-bit sRGB channels.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn hex(rgb: u32) -> Self {
        Self {
            r: ((rgb >> 16) & 0xFF) as u8,
            g: ((rgb >> 8) & 0xFF) as u8,
            b: (rgb & 0xFF) as u8,
            a: 255,
        }
    }

    pub const fn lighten(self, delta: u8) -> Self {
        Self {
            r: self.r.saturating_add(delta),
            g: self.g.saturating_add(delta),
            b: self.b.saturating_add(delta),
            a: self.a,
        }
    }

    pub const fn darken(self, delta: u8) -> Self {
        Self {
            r: self.r.saturating_sub(delta),
            g: self.g.saturating_sub(delta),
            b: self.b.saturating_sub(delta),
            a: self.a,
        }
    }
}

/// 平台无关的 32 位像素通道掩码与位移描述 / Platform-agnostic 32-bit pixel channel masks & shifts.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct PixelFormatSpec {
    pub rmask: u32,
    pub gmask: u32,
    pub bmask: u32,
    pub amask: u32,
    pub rshift: u32,
    pub gshift: u32,
    pub bshift: u32,
    pub ashift: u32,
}

impl PixelFormatSpec {
    /// 标准 ARGB8888 布局（仅用于离屏单元测试）/ Standard ARGB8888 layout (useful for offscreen unit tests).
    #[cfg(test)]
    pub const fn argb8888() -> Self {
        Self {
            rmask: 0x00FF_0000,
            gmask: 0x0000_FF00,
            bmask: 0x0000_00FF,
            amask: 0xFF00_0000,
            rshift: 16,
            gshift: 8,
            bshift: 0,
            ashift: 24,
        }
    }

    /// 根据平台呈现层查询到的 32bpp 通道掩码计算位移。
    /// 注意：Windows DIB 表面常见格式为 `RGB888`（小端内存序 `[B, G, R, X]`），绝不能硬编码 RGBA 顺序。
    /// Builds channel shifts from 32bpp masks queried by the platform presenter (e.g. `[B, G, R, X]` on Windows).
    pub fn from_masks(
        bpp: i32,
        rmask: u32,
        gmask: u32,
        bmask: u32,
        amask: u32,
    ) -> Result<Self, String> {
        if bpp != 32 {
            return Err(format!(
                "unsupported surface bit depth {bpp} (expected 32bpp)"
            ));
        }
        Ok(Self {
            rmask,
            gmask,
            bmask,
            amask,
            rshift: rmask.trailing_zeros(),
            gshift: gmask.trailing_zeros(),
            bshift: bmask.trailing_zeros(),
            ashift: if amask == 0 {
                0
            } else {
                amask.trailing_zeros()
            },
        })
    }

    #[inline]
    pub fn pack(self, c: Color) -> u32 {
        let a_bits = if self.amask == 0 {
            0
        } else {
            ((c.a as u32) << self.ashift) & self.amask
        };
        (((c.r as u32) << self.rshift) & self.rmask)
            | (((c.g as u32) << self.gshift) & self.gmask)
            | (((c.b as u32) << self.bshift) & self.bmask)
            | a_bits
    }

    /// 标准整数 Source-Over Alpha 混合：`out = src * α + dst * (1 - α)`。
    /// Integer Source-Over alpha blending: `out = src * α + dst * (1 - α)`.
    #[inline]
    pub fn blend_over(self, dst_px: u32, src: Color) -> u32 {
        if src.a == 255 {
            return self.pack(src);
        }
        if src.a == 0 {
            return dst_px;
        }
        let dr = (dst_px & self.rmask) >> self.rshift;
        let dg = (dst_px & self.gmask) >> self.gshift;
        let db = (dst_px & self.bmask) >> self.bshift;

        let sa = src.a as u32;
        let inv_a = 255 - sa;

        let r = ((src.r as u32 * sa + dr * inv_a + 127) / 255) as u8;
        let g = ((src.g as u32 * sa + dg * inv_a + 127) / 255) as u8;
        let b = ((src.b as u32 * sa + db * inv_a + 127) / 255) as u8;
        self.pack(Color::rgb(r, g, b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_splits_and_inset() {
        let area = Rect::new(10, 20, 200, 100);
        assert_eq!(area.inset(5), Rect::new(15, 25, 190, 90));

        let (left, right) = area.split_left(60, 10);
        assert_eq!(left, Rect::new(10, 20, 60, 100));
        assert_eq!(right, Rect::new(80, 20, 130, 100));

        let (top, bottom) = area.split_top(30, 10);
        assert_eq!(top, Rect::new(10, 20, 200, 30));
        assert_eq!(bottom, Rect::new(10, 60, 200, 60));

        assert_eq!(area.column(0, 2, 20), Rect::new(10, 20, 90, 100));
        assert_eq!(area.column(1, 2, 20), Rect::new(120, 20, 90, 100));
    }

    #[test]
    fn color_lighten_and_darken_preserve_alpha() {
        let c = Color::rgba(240, 20, 100, 180);
        assert_eq!(c.lighten(30), Color::rgba(255, 50, 130, 180));
        assert_eq!(c.darken(30), Color::rgba(210, 0, 70, 180));
    }

    #[test]
    fn rect_border_strips_cover_only_edges() {
        let r = Rect::new(10, 20, 100, 50);
        let strips = r.border_strips(2);
        let total_area: i64 = strips.iter().map(|s| s.area()).sum();
        // 边框面积 = 100*50 - 96*46 = 584 / Perimeter area = 100*50 - 96*46 = 5000 - 4416 = 584
        assert_eq!(total_area, 584);
        assert!(strips.iter().all(|s| !s.intersects(r.inset(2))));
    }
}
