use super::reader::Frame;
use crate::geom::Rect;
use crate::shape::Role;

// Match the em box used by the text range index.
const ASCENT: f32 = 0.88;

struct Reading {
    spine: usize,
    base: f32,
    start: f32,
    end: f32,
    low: f32,
    high: f32,
}

/// Visible readings in view coordinates, independent of the lifetime of
/// the frame. Hidden readings have already been removed from the display list.
pub struct RubyBounds {
    vertical: bool,
    readings: Vec<Reading>,
}

impl RubyBounds {
    /// Build once per frame using the reader's writing direction.
    pub fn new(frame: &Frame, vertical: bool) -> Self {
        let mut readings = Vec::new();
        for ((list, left), &spine) in frame.pages.iter().zip(&frame.spine_items) {
            // Each unit emits its base before its annotations. The base
            // center distinguishes readings on adjacent rows or columns.
            let mut base = None;
            for glyph in &list.glyphs {
                if glyph.vertical != vertical {
                    continue;
                }
                if glyph.role == Role::Base {
                    base = Some(if vertical {
                        glyph.x + left + glyph.size * 0.5
                    } else {
                        glyph.y + frame.top - glyph.size * (ASCENT - 0.5)
                    });
                } else if glyph.role == Role::Ruby
                    && let Some(base) = base
                {
                    let x = glyph.x + left;
                    let y = glyph.y + frame.top - glyph.size * ASCENT;
                    let (start, advance, low) = if vertical {
                        (y, glyph.size, x)
                    } else {
                        (x, glyph.size * glyph.x_scale, y)
                    };
                    readings.push(Reading {
                        spine,
                        base,
                        start,
                        end: start + advance,
                        low,
                        high: low + glyph.size,
                    });
                }
            }
        }
        Self { vertical, readings }
    }

    /// Expand one hit or text fragment across the line, preserving its
    /// inline extent. Apply separately to each fragment of a wrapped range.
    pub fn include(&self, spine: usize, mut rect: Rect) -> Rect {
        let (start, end, low, high) = if self.vertical {
            (rect.y, rect.y + rect.height, rect.x, rect.x + rect.width)
        } else {
            (rect.x, rect.x + rect.width, rect.y, rect.y + rect.height)
        };
        let (mut min, mut max) = (low, high);
        for reading in &self.readings {
            if reading.spine == spine
                && (low..=high).contains(&reading.base)
                && reading.start < end
                && reading.end > start
            {
                min = min.min(reading.low);
                max = max.max(reading.high);
            }
        }
        if min == low && max == high {
            return rect;
        }
        if self.vertical {
            rect.x = min;
            rect.width = max - min;
        } else {
            rect.y = min;
            rect.height = max - min;
        }
        rect
    }
}
