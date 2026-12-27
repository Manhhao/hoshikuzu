use std::collections::BTreeMap;
use std::ffi::c_char;
use std::ops::Range;
use std::path::Path;

use super::{
    HoshikuzuCaret, HoshikuzuFace, HoshikuzuGlyphItem, HoshikuzuRange, HoshikuzuRect,
    HoshikuzuText, caret_out, face_out, glyph_item_out, rect_out, slice_in, text_in, text_out,
};
use crate::book::chapter_text;
use crate::book::count::{self, Counts};
use crate::book::reader::{Frame, LaidSpineItem, Link, Mark, Reader};
use crate::display::{ImageItem, RectItem, Shape};
use crate::font::Fonts;
use crate::geom::Rect;
use crate::settings::{FuriganaMode, Settings};

#[repr(C)]
pub enum HoshikuzuFuriganaMode {
    Off,
    Dimmed,
    Toggle,
    Hidden,
}

#[repr(C)]
pub struct HoshikuzuSettings {
    pub vertical_writing: bool,
    pub font_size: f32,
    pub horizontal_padding: f32,
    pub vertical_padding: f32,
    pub margin: [f32; 4],
    pub allow_spread: bool,
    pub spread_gap: f32,
    pub max_width: f32,
    pub max_height: f32,
    pub text_color: [u8; 4],
    pub user_css: *const c_char,
    pub furigana_mode: HoshikuzuFuriganaMode,
    pub split_paragraphs: bool,
    pub sentences_per_paragraph: usize,
    pub split_dialogue: bool,
    pub center_text: bool,
    pub continuous_mode: bool,
    pub spread_min_characters: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct HoshikuzuInsets {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct HoshikuzuPageArea {
    pub x: f32,
    pub width: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub enum HoshikuzuShape {
    Rect,
    Disc,
    Circle,
}

#[repr(C)]
pub struct HoshikuzuRectItem {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub color: [u8; 4],
    pub shape: HoshikuzuShape,
}

#[repr(C)]
pub struct HoshikuzuImageItem {
    pub spine: usize,
    pub image: u32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub is_blurred: bool,
    pub is_gaiji: bool,
}

#[repr(C)]
pub struct HoshikuzuFrame {
    pub rects: *const HoshikuzuRectItem,
    pub rect_count: usize,
    pub images: *const HoshikuzuImageItem,
    pub image_count: usize,
    pub underlays: *const HoshikuzuRectItem,
    pub underlay_count: usize,
    pub glyphs: *const HoshikuzuGlyphItem,
    pub glyph_count: usize,
    pub has_clip: bool,
    pub clip: HoshikuzuRect,
}

#[repr(C)]
pub struct HoshikuzuHit {
    pub range: HoshikuzuRange,
    pub rect: HoshikuzuRect,
}

#[repr(C)]
pub struct HoshikuzuMark {
    pub layer: u32,
    pub range: HoshikuzuRange,
    pub has_text_color: bool,
    pub text_color: [u8; 4],
    pub has_background: bool,
    pub background: [u8; 4],
    pub has_underline: bool,
    pub underline: [u8; 4],
    pub underline_width: f32,
}

#[derive(Default)]
struct FrameArrays {
    rects: Vec<HoshikuzuRectItem>,
    images: Vec<HoshikuzuImageItem>,
    underlays: Vec<HoshikuzuRectItem>,
    glyphs: Vec<HoshikuzuGlyphItem>,
}

pub struct HoshikuzuReader {
    reader: Reader,
    frame: FrameArrays,
    rects: Vec<HoshikuzuRect>,
    image_bytes: Vec<u8>,
    laid_spine_items: Vec<usize>,
    illustrations: Vec<u32>,
    revealed_readings: Vec<u32>,
    measured_spine_item: Option<LaidSpineItem>,
    page_offsets: Vec<u32>,
    text: String,
}

fn rect_item_out(item: &RectItem, x: f32, y: f32) -> HoshikuzuRectItem {
    HoshikuzuRectItem {
        x: item.x + x,
        y: item.y + y,
        width: item.width,
        height: item.height,
        color: item.color,
        shape: match item.shape {
            Shape::Rect => HoshikuzuShape::Rect,
            Shape::Disc => HoshikuzuShape::Disc,
            Shape::Circle => HoshikuzuShape::Circle,
        },
    }
}

fn image_item_out(item: &ImageItem, spine: usize, x: f32, y: f32) -> HoshikuzuImageItem {
    HoshikuzuImageItem {
        spine,
        image: item.image,
        x: item.x + x,
        y: item.y + y,
        width: item.width,
        height: item.height,
        is_blurred: item.is_blurred,
        is_gaiji: item.is_gaiji,
    }
}

fn settings_in(settings: &HoshikuzuSettings) -> Settings {
    Settings {
        vertical_writing: settings.vertical_writing,
        font_size: settings.font_size,
        horizontal_padding: settings.horizontal_padding,
        vertical_padding: settings.vertical_padding,
        margin: settings.margin,
        allow_spread: settings.allow_spread,
        spread_gap: settings.spread_gap,
        max_width: settings.max_width,
        max_height: settings.max_height,
        text_color: settings.text_color,
        user_css: unsafe { text_in(settings.user_css) }
            .unwrap_or_default()
            .to_string(),
        furigana_mode: match settings.furigana_mode {
            HoshikuzuFuriganaMode::Off => FuriganaMode::Off,
            HoshikuzuFuriganaMode::Dimmed => FuriganaMode::Dimmed,
            HoshikuzuFuriganaMode::Toggle => FuriganaMode::Toggle,
            HoshikuzuFuriganaMode::Hidden => FuriganaMode::Hidden,
        },
        split_paragraphs: settings.split_paragraphs,
        sentences_per_paragraph: settings.sentences_per_paragraph,
        split_dialogue: settings.split_dialogue,
        center_text: settings.center_text,
        continuous_mode: settings.continuous_mode,
        spread_min_characters: settings.spread_min_characters,
        ..Settings::default()
    }
}

fn mark_in(mark: &HoshikuzuMark) -> Mark {
    Mark {
        range: mark.range.start..mark.range.end,
        text_color: mark.has_text_color.then_some(mark.text_color),
        background: mark.has_background.then_some(mark.background),
        underline: mark
            .has_underline
            .then_some((mark.underline, mark.underline_width)),
    }
}

fn fill_frame(arrays: &mut FrameArrays, frame: &Frame) {
    arrays.rects.clear();
    arrays.images.clear();
    arrays.underlays.clear();
    arrays.glyphs.clear();

    for ((list, x), &spine) in frame.pages.iter().zip(&frame.spine_items) {
        let (x, y) = (*x, frame.top);
        arrays
            .rects
            .extend(list.rects.iter().map(|rect| rect_item_out(rect, x, y)));
        arrays.images.extend(
            list.images
                .iter()
                .map(|item| image_item_out(item, spine, x, y)),
        );
        arrays
            .glyphs
            .extend(list.glyphs.iter().map(|glyph| glyph_item_out(glyph, x, y)));
    }

    arrays.underlays.extend(
        frame
            .underlays
            .iter()
            .map(|rect| rect_item_out(rect, 0.0, 0.0)),
    );
}

fn find_laid_spine_item(reader: &HoshikuzuReader, spine: usize) -> Option<&LaidSpineItem> {
    reader.reader.laid_spine_item_in(spine).or_else(|| {
        reader
            .measured_spine_item
            .as_ref()
            .filter(|laid_spine_item| laid_spine_item.spine_index() == spine)
    })
}

fn keep_text(reader: &mut HoshikuzuReader, text: String) -> HoshikuzuText {
    reader.text = text;
    text_out(Some(&reader.text))
}

fn find_laid_spine_item_mut(reader: &mut Reader, spine: usize) -> Option<&mut LaidSpineItem> {
    reader
        .laid_spine_items_mut()
        .find(|laid_spine_item| laid_spine_item.spine_index() == spine)
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_settings_default() -> HoshikuzuSettings {
    let settings = Settings::default();

    HoshikuzuSettings {
        vertical_writing: settings.vertical_writing,
        font_size: settings.font_size,
        horizontal_padding: settings.horizontal_padding,
        vertical_padding: settings.vertical_padding,
        margin: settings.margin,
        allow_spread: settings.allow_spread,
        spread_gap: settings.spread_gap,
        max_width: settings.max_width,
        max_height: settings.max_height,
        text_color: settings.text_color,
        user_css: std::ptr::null(),
        furigana_mode: HoshikuzuFuriganaMode::Off,
        split_paragraphs: settings.split_paragraphs,
        sentences_per_paragraph: settings.sentences_per_paragraph,
        split_dialogue: settings.split_dialogue,
        center_text: settings.center_text,
        continuous_mode: settings.continuous_mode,
        spread_min_characters: settings.spread_min_characters,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_open(
    path: *const c_char,
    settings: *const HoshikuzuSettings,
    font_name: *const c_char,
    font_paths: *const *const c_char,
    font_path_count: usize,
    width: f32,
    height: f32,
) -> *mut HoshikuzuReader {
    let path = unsafe { text_in(path) }.unwrap();
    let settings = settings_in(unsafe { &*settings });

    let mut fonts = Fonts::system();
    if let Some(name) = unsafe { text_in(font_name) } {
        for &font_path in unsafe { slice_in(font_paths, font_path_count) } {
            fonts.add_font(name, unsafe { text_in(font_path) }.unwrap());
        }
    }

    let Ok(reader) = Reader::open(Path::new(path), settings, fonts, (width, height)) else {
        return std::ptr::null_mut();
    };

    Box::into_raw(Box::new(HoshikuzuReader {
        reader,
        frame: FrameArrays::default(),
        rects: Vec::new(),
        image_bytes: Vec::new(),
        laid_spine_items: Vec::new(),
        illustrations: Vec::new(),
        revealed_readings: Vec::new(),
        measured_spine_item: None,
        page_offsets: Vec::new(),
        text: String::new(),
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_free(reader: *mut HoshikuzuReader) {
    drop(unsafe { Box::from_raw(reader) });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_set_settings(
    reader: &mut HoshikuzuReader,
    settings: *const HoshikuzuSettings,
) {
    let (page_width, page_height) = (
        reader.reader.settings().page_width,
        reader.reader.settings().page_height,
    );

    *reader.reader.settings_mut() = Settings {
        page_width,
        page_height,
        ..settings_in(unsafe { &*settings })
    };
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_set_size(reader: &mut HoshikuzuReader, width: f32, height: f32) {
    reader.reader.set_size((width, height));
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_relayout(reader: &mut HoshikuzuReader) {
    reader.measured_spine_item = None;
    reader.reader.relayout();
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_go_to_page(
    reader: &mut HoshikuzuReader,
    spine: usize,
    page: usize,
    is_last: bool,
) {
    reader.reader.go_to_page(spine, (!is_last).then_some(page));
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_go_to_position(
    reader: &mut HoshikuzuReader,
    spine: usize,
    offset: u32,
) {
    reader.reader.go_to_position(spine, offset);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_go_to_anchor(
    reader: &mut HoshikuzuReader,
    spine: usize,
    fragment: *const c_char,
) {
    reader
        .reader
        .go_to_anchor(spine, unsafe { text_in(fragment) });
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_next_page(reader: &mut HoshikuzuReader) {
    reader.reader.next_page();
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_previous_page(reader: &mut HoshikuzuReader) {
    reader.reader.previous_page();
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_scroll_to(reader: &mut HoshikuzuReader, offset: f32) {
    reader.reader.scroll_to(offset);
}

struct LayoutContext {
    context: *mut std::ffi::c_void,
    notify: extern "C" fn(*mut std::ffi::c_void),
    release: extern "C" fn(*mut std::ffi::c_void),
}

unsafe impl Send for LayoutContext {}
unsafe impl Sync for LayoutContext {}

impl LayoutContext {
    fn notify(&self) {
        (self.notify)(self.context);
    }
}

impl Drop for LayoutContext {
    fn drop(&mut self) {
        (self.release)(self.context);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_set_layout_listener(
    reader: &mut HoshikuzuReader,
    context: *mut std::ffi::c_void,
    notify: extern "C" fn(*mut std::ffi::c_void),
    release: extern "C" fn(*mut std::ffi::c_void),
) {
    let context = LayoutContext {
        context,
        notify,
        release,
    };
    reader
        .reader
        .set_layout_listener(std::sync::Arc::new(move || context.notify()));
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_lay_out_neighbors_in_background(reader: &mut HoshikuzuReader) {
    reader.reader.lay_out_neighbors_in_background();
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_receive_laid_neighbors(reader: &mut HoshikuzuReader) -> bool {
    reader.reader.receive_laid_neighbors()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_spine_index(reader: &HoshikuzuReader) -> usize {
    reader.reader.spine_index()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_page(reader: &HoshikuzuReader) -> usize {
    reader.reader.page()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_page_count(reader: &HoshikuzuReader) -> usize {
    reader.reader.laid_spine_item().index().page_count()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_position(reader: &HoshikuzuReader) -> u32 {
    reader.reader.position()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_scroll_offset(reader: &HoshikuzuReader) -> f32 {
    reader.reader.scroll_offset()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_is_paired(reader: &HoshikuzuReader) -> bool {
    reader.reader.is_paired()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_page_area(reader: &HoshikuzuReader) -> HoshikuzuPageArea {
    let (x, width) = reader.reader.page_area();
    HoshikuzuPageArea { x, width }
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_insets(reader: &HoshikuzuReader) -> HoshikuzuInsets {
    let [top, right, bottom, left] = reader.reader.settings().insets();
    HoshikuzuInsets {
        top,
        right,
        bottom,
        left,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_spine_item_text(
    reader: &HoshikuzuReader,
    spine: usize,
) -> HoshikuzuText {
    text_out(
        find_laid_spine_item(reader, spine)
            .map(|laid_spine_item| laid_spine_item.tree().text.as_str()),
    )
}

fn spine_item_counts(reader: &mut HoshikuzuReader, spine: usize) -> &Counts {
    if find_laid_spine_item(reader, spine).is_none() {
        reader.measured_spine_item = Some(reader.reader.lay_out_spine_item(spine));
    }

    find_laid_spine_item(reader, spine).unwrap().counts()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_character_count(
    reader: &mut HoshikuzuReader,
    spine: usize,
) -> usize {
    spine_item_counts(reader, spine).total()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_count_before(
    reader: &mut HoshikuzuReader,
    spine: usize,
    offset: u32,
) -> usize {
    spine_item_counts(reader, spine).count_before(offset)
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_offset_of_count(
    reader: &mut HoshikuzuReader,
    spine: usize,
    count: usize,
) -> u32 {
    spine_item_counts(reader, spine).offset_of(count)
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_source_offset(
    reader: &mut HoshikuzuReader,
    spine: usize,
    range: HoshikuzuRange,
) -> usize {
    let counts = spine_item_counts(reader, spine);
    let characters = counts.count_before(range.start);
    let laid_spine_item = find_laid_spine_item(reader, spine).unwrap();
    let selected = laid_spine_item
        .index()
        .anchor_text(laid_spine_item.tree(), range.start..range.end);
    let source = reader.reader.spine_item_source(spine).unwrap_or_default();

    chapter_text::source_offset(&source, characters, &selected)
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_is_counted(scalar: u32) -> bool {
    char::from_u32(scalar).is_some_and(count::is_counted)
}

thread_local! {
    static TEXT: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_counted_text(html: *const c_char) -> HoshikuzuText {
    let html = unsafe { text_in(html) }.unwrap();
    keep_on_thread(chapter_text::counted_text(html))
}

fn keep_on_thread(text: String) -> HoshikuzuText {
    TEXT.with_borrow_mut(|kept| {
        *kept = text;
        text_out(Some(kept))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_page_offsets(
    reader: &mut HoshikuzuReader,
    spine: usize,
    count: *mut usize,
) -> *const u32 {
    if find_laid_spine_item(reader, spine).is_none() {
        reader.measured_spine_item = Some(reader.reader.lay_out_spine_item(spine));
    }

    reader.page_offsets = find_laid_spine_item(reader, spine).unwrap().page_offsets();

    unsafe { *count = reader.page_offsets.len() };
    reader.page_offsets.as_ptr()
}

/// Text for existing position-based selections and highlights.
#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_text(
    reader: &mut HoshikuzuReader,
    spine: usize,
    range: HoshikuzuRange,
) -> HoshikuzuText {
    let text = find_laid_spine_item(reader, spine)
        .map(|laid_spine_item| {
            laid_spine_item
                .index()
                .anchor_text(laid_spine_item.tree(), range.start..range.end)
        })
        .unwrap_or_default();
    keep_text(reader, text)
}

/// Text for the clipboard, including alternate text for inline gaiji.
#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_copy_text(
    reader: &mut HoshikuzuReader,
    spine: usize,
    range: HoshikuzuRange,
) -> HoshikuzuText {
    let text = find_laid_spine_item(reader, spine)
        .map(|laid_spine_item| {
            laid_spine_item
                .index()
                .text(laid_spine_item.tree(), range.start..range.end)
        })
        .unwrap_or_default();
    keep_text(reader, text)
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_furigana(
    reader: &mut HoshikuzuReader,
    spine: usize,
    range: HoshikuzuRange,
) -> HoshikuzuText {
    let text = find_laid_spine_item(reader, spine)
        .map(|laid_spine_item| laid_spine_item.tree().furigana(range.start..range.end))
        .unwrap_or_default();
    keep_text(reader, text)
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_text_before(
    reader: &mut HoshikuzuReader,
    spine: usize,
    offset: u32,
) -> HoshikuzuText {
    let text = find_laid_spine_item(reader, spine)
        .map(|laid_spine_item| {
            laid_spine_item
                .index()
                .text_before(laid_spine_item.tree(), offset)
        })
        .unwrap_or_default();
    keep_text(reader, text)
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_text_from(
    reader: &mut HoshikuzuReader,
    spine: usize,
    offset: u32,
) -> HoshikuzuText {
    let text = find_laid_spine_item(reader, spine)
        .map(|laid_spine_item| {
            laid_spine_item
                .index()
                .text_from(laid_spine_item.tree(), offset)
        })
        .unwrap_or_default();
    keep_text(reader, text)
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_paragraph_at(
    reader: &HoshikuzuReader,
    spine: usize,
    offset: u32,
) -> HoshikuzuRange {
    let Range { start, end } = find_laid_spine_item(reader, spine)
        .map(|laid_spine_item| laid_spine_item.index().paragraph_at(offset))
        .unwrap_or_default();

    HoshikuzuRange { start, end }
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_image_path(
    reader: &HoshikuzuReader,
    spine: usize,
    image: u32,
) -> HoshikuzuText {
    text_out(
        find_laid_spine_item(reader, spine)
            .and_then(|laid_spine_item| laid_spine_item.tree().image(image))
            .map(|image| image.path.as_str()),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_image_alt(
    reader: &HoshikuzuReader,
    spine: usize,
    image: u32,
) -> HoshikuzuText {
    text_out(
        find_laid_spine_item(reader, spine)
            .and_then(|item| item.tree().image(image))
            .and_then(|image| image.alt.as_deref()),
    )
}

#[repr(C)]
pub enum HoshikuzuLinkKind {
    None,
    Internal,
    External,
}

#[repr(C)]
pub struct HoshikuzuLink {
    pub kind: HoshikuzuLinkKind,
    pub spine: usize,
    pub fragment: HoshikuzuText,
    pub url: HoshikuzuText,
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_spine_item_at(
    reader: &HoshikuzuReader,
    x: f32,
    y: f32,
) -> usize {
    reader.reader.spine_item_at(x, y)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_page_of_image(
    reader: &HoshikuzuReader,
    image: u32,
    page: *mut usize,
) -> bool {
    let Some(found) = reader.reader.page_of_image(image) else {
        return false;
    };

    unsafe { *page = found };
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_scroll_offset_of_image(
    reader: &HoshikuzuReader,
    image: u32,
    offset: *mut f32,
) -> bool {
    let Some(found) = reader.reader.scroll_offset_of_image(image) else {
        return false;
    };

    unsafe { *offset = found };
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_show_offset(reader: &mut HoshikuzuReader, offset: u32) {
    reader.reader.show_offset(offset);
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_frame(reader: &mut HoshikuzuReader) -> HoshikuzuFrame {
    let frame = reader.reader.frame();
    fill_frame(&mut reader.frame, &frame);
    let arrays = &reader.frame;

    HoshikuzuFrame {
        rects: arrays.rects.as_ptr(),
        rect_count: arrays.rects.len(),
        images: arrays.images.as_ptr(),
        image_count: arrays.images.len(),
        underlays: arrays.underlays.as_ptr(),
        underlay_count: arrays.underlays.len(),
        glyphs: arrays.glyphs.as_ptr(),
        glyph_count: arrays.glyphs.len(),
        has_clip: frame.clip.is_some(),
        clip: rect_out(frame.clip.unwrap_or(Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        })),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_face_count(reader: &HoshikuzuReader) -> usize {
    reader.reader.fonts().faces.len()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_face(reader: &HoshikuzuReader, face: u8) -> HoshikuzuFace {
    face_out(&reader.reader.fonts(), face)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_image_bytes(
    reader: &mut HoshikuzuReader,
    spine: usize,
    image: u32,
    length: *mut usize,
) -> *const u8 {
    reader.image_bytes = reader.reader.image_bytes(spine, image).unwrap_or_default();

    unsafe { *length = reader.image_bytes.len() };
    reader.image_bytes.as_ptr()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_laid_spine_items(
    reader: &mut HoshikuzuReader,
    count: *mut usize,
) -> *const usize {
    reader.laid_spine_items = reader
        .reader
        .laid_spine_items_mut()
        .map(|laid_spine_item| laid_spine_item.spine_index())
        .collect();

    unsafe { *count = reader.laid_spine_items.len() };
    reader.laid_spine_items.as_ptr()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_illustrations(
    reader: &mut HoshikuzuReader,
    spine: usize,
    count: *mut usize,
) -> *const u32 {
    reader.illustrations = find_laid_spine_item_mut(&mut reader.reader, spine)
        .map(|laid_spine_item| laid_spine_item.tree().illustrations().collect())
        .unwrap_or_default();

    unsafe { *count = reader.illustrations.len() };
    reader.illustrations.as_ptr()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_set_marks(
    reader: &mut HoshikuzuReader,
    spine: usize,
    marks: *const HoshikuzuMark,
    count: usize,
) {
    let mut layers: BTreeMap<u32, Vec<Mark>> = BTreeMap::new();
    for mark in unsafe { slice_in(marks, count) } {
        layers.entry(mark.layer).or_default().push(mark_in(mark));
    }

    if let Some(laid_spine_item) = find_laid_spine_item_mut(&mut reader.reader, spine) {
        laid_spine_item.set_marks(layers);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_set_blurred_images(
    reader: &mut HoshikuzuReader,
    spine: usize,
    images: *const u32,
    count: usize,
    radius: f32,
) {
    let images = unsafe { slice_in(images, count) }.iter().copied().collect();

    if let Some(laid_spine_item) = find_laid_spine_item_mut(&mut reader.reader, spine) {
        laid_spine_item.set_blurred_images(images, radius);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_revealed_readings(
    reader: &mut HoshikuzuReader,
    spine: usize,
    count: *mut usize,
) -> *const u32 {
    reader.revealed_readings = find_laid_spine_item_mut(&mut reader.reader, spine)
        .map(|laid_spine_item| {
            laid_spine_item
                .revealed_readings()
                .iter()
                .copied()
                .collect()
        })
        .unwrap_or_default();
    reader.revealed_readings.sort_unstable();

    unsafe { *count = reader.revealed_readings.len() };
    reader.revealed_readings.as_ptr()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_set_revealed_readings(
    reader: &mut HoshikuzuReader,
    spine: usize,
    readings: *const u32,
    count: usize,
) {
    let revealed_readings = unsafe { slice_in(readings, count) }
        .iter()
        .copied()
        .collect();

    if let Some(laid_spine_item) = find_laid_spine_item_mut(&mut reader.reader, spine) {
        laid_spine_item.set_revealed_readings(revealed_readings);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_hit_at(
    reader: &HoshikuzuReader,
    x: f32,
    y: f32,
    hit: *mut HoshikuzuHit,
) -> bool {
    let Some(found) = reader.reader.hit_at(x, y) else {
        return false;
    };

    unsafe {
        *hit = HoshikuzuHit {
            range: HoshikuzuRange {
                start: found.range.start,
                end: found.range.end,
            },
            rect: rect_out(found.rect),
        }
    };
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_caret_at(
    reader: &HoshikuzuReader,
    x: f32,
    y: f32,
    caret: *mut HoshikuzuCaret,
) -> bool {
    let Some(found) = reader.reader.caret_at(x, y) else {
        return false;
    };

    unsafe { *caret = caret_out(found) };
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_link_at(
    reader: &mut HoshikuzuReader,
    x: f32,
    y: f32,
) -> HoshikuzuLink {
    match reader.reader.link_at(x, y) {
        None => HoshikuzuLink {
            kind: HoshikuzuLinkKind::None,
            spine: 0,
            fragment: text_out(None),
            url: text_out(None),
        },
        Some(Link::Internal { spine, fragment }) => HoshikuzuLink {
            kind: HoshikuzuLinkKind::Internal,
            spine,
            fragment: fragment.map_or(text_out(None), |fragment| keep_text(reader, fragment)),
            url: text_out(None),
        },
        Some(Link::External(url)) => HoshikuzuLink {
            kind: HoshikuzuLinkKind::External,
            spine: 0,
            fragment: text_out(None),
            url: keep_text(reader, url),
        },
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_image_at(
    reader: &HoshikuzuReader,
    x: f32,
    y: f32,
    image: *mut u32,
) -> bool {
    let Some(found) = reader.reader.image_at(x, y) else {
        return false;
    };

    unsafe { *image = found };
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_reveal_readings_at(
    reader: &mut HoshikuzuReader,
    x: f32,
    y: f32,
) -> bool {
    reader.reader.reveal_readings_at(x, y)
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_reader_visible_range(reader: &HoshikuzuReader) -> HoshikuzuRange {
    let Range { start, end } = reader.reader.visible_range();

    HoshikuzuRange { start, end }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_reader_text_rects(
    reader: &mut HoshikuzuReader,
    spine: usize,
    range: HoshikuzuRange,
    count: *mut usize,
) -> *const HoshikuzuRect {
    reader.rects = reader
        .reader
        .text_rects_in(spine, range.start..range.end)
        .into_iter()
        .map(rect_out)
        .collect();

    unsafe { *count = reader.rects.len() };
    reader.rects.as_ptr()
}
