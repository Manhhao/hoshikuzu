//! Pixel-aligned text decorations. Inputs and results use layout coordinates.

use crate::geom::Rect;

/// A line and an outline made with the same stroke share their bottom
/// (horizontal writing) or right (vertical writing) edge.
pub struct Stroke {
    vertical: bool,
    scale: f32,
    pixels: f32,
}

impl Stroke {
    /// Use a positive device scale (1 for pixel coordinates). The width is
    /// in layout units and rounds once to at least one physical pixel.
    pub fn new(vertical: bool, scale: f32, width: f32) -> Self {
        Self {
            vertical,
            scale,
            pixels: (width * scale).round().max(1.0),
        }
    }

    fn edges(&self, rect: Rect) -> [f32; 4] {
        [rect.x, rect.y, rect.x + rect.width, rect.y + rect.height]
            .map(|v| (v * self.scale).round())
    }

    fn strip(&self, x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            x: x / self.scale,
            y: y / self.scale,
            width: width / self.scale,
            height: height / self.scale,
        }
    }

    /// A single strip just outside the text fragment.
    pub fn underline(&self, rect: Rect) -> Rect {
        let [left, top, right, bottom] = self.edges(rect);
        if self.vertical {
            self.strip(right, top, self.pixels, bottom - top)
        } else {
            self.strip(left, bottom, right - left, self.pixels)
        }
    }

    /// Outline one range in reading order. Leave the ends at line breaks
    /// open, keeping the outer edges inside the page.
    pub fn outline(&self, rects: &[Rect], size: (f32, f32)) -> Vec<Rect> {
        let width = (size.0 * self.scale).round();
        let height = (size.1 * self.scale).round();
        let stroke = self.pixels;
        let mut strips = Vec::new();
        for (i, &rect) in rects.iter().enumerate() {
            let [left, top, right, bottom] = self.edges(rect);
            if left >= right || top >= bottom {
                continue;
            }
            let left = (left - stroke).max(0.0);
            let top = (top - stroke).max(0.0);
            let right = (right + stroke).min(width);
            let bottom = (bottom + stroke).min(height);
            if left >= right || top >= bottom {
                continue;
            }
            let w = right - left;
            let h = bottom - top;
            let dx = stroke.min(w);
            let dy = stroke.min(h);
            if !self.vertical || i == 0 {
                strips.push(self.strip(left, top, w, dy));
            }
            if !self.vertical || i + 1 == rects.len() {
                strips.push(self.strip(left, bottom - dy, w, dy));
            }
            if self.vertical || i == 0 {
                strips.push(self.strip(left, top, dx, h));
            }
            if self.vertical || i + 1 == rects.len() {
                strips.push(self.strip(right - dx, top, dx, h));
            }
        }
        strips
    }
}
