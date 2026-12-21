#![allow(clippy::missing_safety_doc)]

use std::ffi::{CStr, c_char};

use crate::display::GlyphItem;
use crate::font::Fonts;
use crate::geom::Rect;
use crate::layout::query::Caret;
use crate::sentence::{self, Scan};
use crate::shape::Role;

#[cfg(feature = "books")]
pub mod epub;
#[cfg(feature = "popup")]
pub mod popup;
#[cfg(feature = "popup")]
mod popup_record;
#[cfg(feature = "books")]
pub mod reader;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct HoshikuzuRange {
    pub start: u32,
    pub end: u32,
}

#[repr(C)]
pub struct HoshikuzuText {
    pub bytes: *const u8,
    pub length: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct HoshikuzuRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[repr(C)]
#[derive(Default)]
pub struct HoshikuzuGlyphItem {
    pub face: u8,
    pub id: u32,
    pub size: f32,
    pub x: f32,
    pub y: f32,
    pub x_scale: f32,
    pub sideways: bool,
    pub vertical: bool,
    pub color: [u8; 4],
    pub text: HoshikuzuRange,
    pub is_ruby: bool,
}

#[repr(C)]
pub struct HoshikuzuFace {
    pub bytes: *const u8,
    pub length: usize,
    pub index: u32,
    pub has_weight: bool,
    pub weight: f32,
    pub is_emboldened: bool,
    pub postscript_name: HoshikuzuText,
}

#[repr(C)]
pub struct HoshikuzuCaret {
    pub offset: u32,
    pub is_line_end: bool,
}

unsafe fn text_in<'a>(text: *const c_char) -> Option<&'a str> {
    (!text.is_null()).then(|| unsafe { CStr::from_ptr(text) }.to_str().unwrap())
}

unsafe fn slice_in<'a, T>(items: *const T, count: usize) -> &'a [T] {
    match count {
        0 => &[],
        _ => unsafe { std::slice::from_raw_parts(items, count) },
    }
}

fn text_out(text: Option<&str>) -> HoshikuzuText {
    match text {
        Some(text) => HoshikuzuText {
            bytes: text.as_ptr(),
            length: text.len(),
        },
        None => HoshikuzuText {
            bytes: std::ptr::null(),
            length: 0,
        },
    }
}

fn rect_out(rect: Rect) -> HoshikuzuRect {
    HoshikuzuRect {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
    }
}

fn caret_out(caret: Caret) -> HoshikuzuCaret {
    HoshikuzuCaret {
        offset: caret.offset,
        is_line_end: caret.is_line_end,
    }
}

fn glyph_item_out(item: &GlyphItem, x: f32, y: f32) -> HoshikuzuGlyphItem {
    HoshikuzuGlyphItem {
        face: item.face,
        id: item.id,
        size: item.size,
        x: item.x + x,
        y: item.y + y,
        x_scale: item.x_scale,
        sideways: item.sideways,
        vertical: item.vertical,
        color: item.color,
        text: HoshikuzuRange {
            start: item.text.start,
            end: item.text.end,
        },
        is_ruby: item.role == Role::Ruby,
    }
}

#[repr(C)]
pub struct HoshikuzuScan {
    pub found: bool,
    pub word: HoshikuzuText,
    pub sentence: HoshikuzuText,
    pub cloze_offset: usize,
}

thread_local! {
    static SCAN: std::cell::RefCell<Option<Scan>> = const { std::cell::RefCell::new(None) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_scan(
    before: *const c_char,
    after: *const c_char,
    scan_length: usize,
    scan_non_japanese_text: bool,
) -> HoshikuzuScan {
    let (before, after) = unsafe { (text_in(before).unwrap(), text_in(after).unwrap()) };
    SCAN.with_borrow_mut(|kept| {
        *kept = sentence::scan(before, after, scan_length, scan_non_japanese_text);
        match kept {
            Some(scan) => HoshikuzuScan {
                found: true,
                word: text_out(Some(&scan.word)),
                sentence: text_out(Some(&scan.sentence)),
                cloze_offset: scan.cloze_offset,
            },
            None => HoshikuzuScan {
                found: false,
                word: text_out(None),
                sentence: text_out(None),
                cloze_offset: 0,
            },
        }
    })
}

fn face_out(fonts: &Fonts, face: u8) -> HoshikuzuFace {
    let face = &fonts.faces[face as usize];
    let bytes: &[u8] = (*face.bytes).as_ref();

    HoshikuzuFace {
        bytes: bytes.as_ptr(),
        length: bytes.len(),
        index: face.index,
        has_weight: face.weight.is_some(),
        weight: face.weight.unwrap_or_default(),
        is_emboldened: face.is_emboldened,
        postscript_name: text_out(face.postscript_name.as_deref()),
    }
}
