use std::ffi::{CString, c_char};

use crate::paint::GlyphRaster;
#[cfg(feature = "anki")]
use crate::popup::anki::{Card, FieldContext, card_content};
use crate::popup::commands::{Files, apply_layer_opacity};
use crate::popup::popup_shaper;
use crate::popup::render;
use crate::popup::{
    CollapseMode, KanjiResult, LookupResult, Popup, PopupAction, PopupDefaults, PopupDocument,
    PopupEntry, PopupLink, PopupSettings,
};
use crate::shape::Shaper;

use super::popup_record;
use super::{
    HoshikuzuCaret, HoshikuzuFace, HoshikuzuGlyphItem, HoshikuzuRange, HoshikuzuRect,
    HoshikuzuText, caret_out, face_out, rect_out, slice_in, text_in, text_out,
};

pub type HoshikuzuReadFile =
    extern "C" fn(dictionary: *const c_char, path: *const c_char, bytes: *mut HoshikuzuBytes);

pub struct HoshikuzuBytes(Vec<u8>);

#[derive(Clone, Copy)]
struct MediaFiles(HoshikuzuReadFile);

impl Files for MediaFiles {
    fn read(&self, dictionary: &str, path: &str) -> Option<Vec<u8>> {
        let (dictionary, path) = (CString::new(dictionary).ok()?, CString::new(path).ok()?);
        let mut bytes = HoshikuzuBytes(Vec::new());
        (self.0)(dictionary.as_ptr(), path.as_ptr(), &mut bytes);

        Some(bytes.0).filter(|bytes| !bytes.is_empty())
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub enum HoshikuzuSegmentKind {
    Move,
    Line,
    Quad,
    Cubic,
    Close,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct HoshikuzuSegment {
    pub kind: HoshikuzuSegmentKind,
    pub points: [f32; 6],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub enum HoshikuzuPopupCommandKind {
    #[default]
    Fill,
    Path,
    Glyph,
    Picture,
    PushClip,
    PopClip,
    Image,
}

#[repr(C)]
pub struct HoshikuzuPopupCommand {
    pub kind: HoshikuzuPopupCommandKind,
    pub rect: HoshikuzuRect,
    pub radii: [f32; 4],
    pub color: [u8; 4],
    pub segments: *const HoshikuzuSegment,
    pub segment_count: usize,
    pub even_odd: bool,
    pub glyph: HoshikuzuGlyphItem,
    pub pixels: *const u8,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub dictionary: HoshikuzuText,
    pub path: HoshikuzuText,
    pub clip: HoshikuzuRect,
    pub pixelated: bool,
    pub scroll_offset: f32,
    pub max_scroll_offset: f32,
}

impl Default for HoshikuzuPopupCommand {
    fn default() -> HoshikuzuPopupCommand {
        HoshikuzuPopupCommand {
            kind: HoshikuzuPopupCommandKind::Fill,
            rect: HoshikuzuRect::default(),
            radii: [0.0; 4],
            color: [0; 4],
            segments: std::ptr::null(),
            segment_count: 0,
            even_odd: false,
            glyph: HoshikuzuGlyphItem::default(),
            pixels: std::ptr::null(),
            pixel_width: 0,
            pixel_height: 0,
            dictionary: text_out(None),
            path: text_out(None),
            clip: HoshikuzuRect::default(),
            pixelated: false,
            scroll_offset: 0.0,
            max_scroll_offset: 0.0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub enum HoshikuzuButtonKind {
    Mine,
    Note,
    Audio,
}

#[repr(C)]
pub struct HoshikuzuButtonSlot {
    pub kind: HoshikuzuButtonKind,
    pub slot_index: usize,
    pub rect: HoshikuzuRect,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub enum HoshikuzuMiningState {
    Unknown,
    Fresh,
    Duplicate,
    Failed,
}

#[repr(C)]
pub enum HoshikuzuPopupAction {
    None,
    Changed,
    Kanji,
    Lookup,
    Open,
    Description,
    Text,
}

#[repr(C)]
pub struct HoshikuzuPopupTap {
    pub action: HoshikuzuPopupAction,
    pub text: HoshikuzuText,
}

#[repr(C)]
pub struct HoshikuzuPopupScan {
    pub text: HoshikuzuText,
    pub text_before: HoshikuzuText,
    pub rect: HoshikuzuRect,
}

pub struct HoshikuzuPopup {
    popup: Popup,
    shaper: Shaper,
    raster: Box<dyn GlyphRaster>,
    files: MediaFiles,
    scale: f32,
}

struct RecordedEntry {
    commands: Vec<HoshikuzuPopupCommand>,
    _paths: Vec<Vec<HoshikuzuSegment>>,
    _pictures: Vec<Vec<u8>>,
    _image_files: Vec<(String, String)>,
    slots: Vec<HoshikuzuButtonSlot>,
}

pub struct HoshikuzuPopupEntry {
    content: PopupEntry,
    recorded: RecordedEntry,
    scan: Option<(usize, u32, String)>,
    text_before: String,
    text: String,
    rects: Vec<HoshikuzuRect>,
}

fn record_entry(popup: &mut HoshikuzuPopup, entry: &PopupEntry) -> RecordedEntry {
    let HoshikuzuPopup {
        popup,
        shaper,
        raster,
        files,
        scale,
        ..
    } = popup;

    let commands = apply_layer_opacity(
        entry.draw_commands(popup, (0.0, 0.0)),
        shaper.fonts_mut(),
        *scale,
    );

    let recorded = popup_record::record(&commands, shaper, files, *scale, Some(raster.as_mut()));

    let slots = entry
        .button_slots()
        .into_iter()
        .filter_map(|slot| {
            let kind = match slot.kind.as_str() {
                "mine" => HoshikuzuButtonKind::Mine,
                "note" => HoshikuzuButtonKind::Note,
                "audio" => HoshikuzuButtonKind::Audio,
                _ => return None,
            };
            Some(HoshikuzuButtonSlot {
                kind,
                slot_index: slot.slot_index.unwrap_or_default(),
                rect: rect_out(slot.rect),
            })
        })
        .collect();

    RecordedEntry {
        commands: recorded.commands,
        _paths: recorded.paths,
        _pictures: recorded.pictures,
        _image_files: recorded.image_files,
        slots,
    }
}

fn update_entry(
    popup: &mut HoshikuzuPopup,
    entry: &mut HoshikuzuPopupEntry,
    change: impl FnOnce(&mut PopupDocument, &Popup) -> bool,
) {
    if entry
        .content
        .update(&popup.popup, &mut popup.shaper, change)
    {
        entry.recorded = record_entry(popup, &entry.content);
    }
}

fn entry_out(popup: &mut HoshikuzuPopup, entry: PopupEntry) -> *mut HoshikuzuPopupEntry {
    Box::into_raw(Box::new(HoshikuzuPopupEntry {
        recorded: record_entry(popup, &entry),
        content: entry,
        scan: None,
        text_before: String::new(),
        text: String::new(),
        rects: Vec::new(),
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_new(
    scale: f32,
    family: *const c_char,
    kanji_family: *const c_char,
    size: f32,
    dark: bool,
    compact_glossaries: bool,
    read: HoshikuzuReadFile,
) -> *mut HoshikuzuPopup {
    let defaults = PopupDefaults {
        family: unsafe { text_in(family) }.unwrap().into(),
        kanji_family: unsafe { text_in(kanji_family) }.unwrap_or_default().into(),
        size,
        dark,
        compact_glossaries,
    };
    let shaper = popup_shaper();
    let raster = render::raster(true);
    let mut popup = Popup::new((1.0, 600.0), scale, &defaults);
    popup.set_files(Box::new(MediaFiles(read)));

    Box::into_raw(Box::new(HoshikuzuPopup {
        popup,
        shaper,
        raster,
        files: MediaFiles(read),
        scale,
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_free(popup: *mut HoshikuzuPopup) {
    drop(unsafe { Box::from_raw(popup) });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_bytes_set(
    bytes: &mut HoshikuzuBytes,
    data: *const u8,
    length: usize,
) {
    bytes.0 = unsafe { super::slice_in(data, length) }.to_vec();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_add_icon(
    popup: &mut HoshikuzuPopup,
    name: *const c_char,
    image: *const u8,
    length: usize,
) {
    let image = unsafe { super::slice_in(image, length) };

    popup
        .popup
        .add_icon(unsafe { text_in(name) }.unwrap(), image);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_add_font(
    popup: &mut HoshikuzuPopup,
    name: *const c_char,
    path: *const c_char,
) {
    let (name, path) = unsafe { (text_in(name).unwrap(), text_in(path).unwrap()) };
    popup.shaper.fonts_mut().add_font(name, path);
}

#[repr(C)]
pub enum HoshikuzuCollapseMode {
    ExpandAll,
    CollapseAll,
    Custom,
}

#[repr(C)]
pub struct HoshikuzuPopupSettings {
    pub collapse_mode: HoshikuzuCollapseMode,
    pub collapsed_dictionaries: *const *const c_char,
    pub collapsed_dictionary_count: usize,
    pub expand_first_dictionary: bool,
    pub compact_glossaries: bool,
    pub show_expression_tags: bool,
    pub harmonic_frequency: bool,
    pub deduplicate_pitch_accents: bool,
    pub compact_pitch_accents: bool,
    pub custom_css: *const c_char,
    pub card_format_count: usize,
    pub has_audio_sources: bool,
    pub two_column_layout: bool,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_set_settings(
    popup: &mut HoshikuzuPopup,
    settings: &HoshikuzuPopupSettings,
) {
    let collapsed_dictionaries = unsafe {
        slice_in(
            settings.collapsed_dictionaries,
            settings.collapsed_dictionary_count,
        )
    }
    .iter()
    .map(|&name| unsafe { text_in(name) }.unwrap().to_string())
    .collect();

    popup.popup.set_settings(PopupSettings {
        collapse_mode: match settings.collapse_mode {
            HoshikuzuCollapseMode::ExpandAll => CollapseMode::ExpandAll,
            HoshikuzuCollapseMode::CollapseAll => CollapseMode::CollapseAll,
            HoshikuzuCollapseMode::Custom => CollapseMode::Custom,
        },
        collapsed_dictionaries,
        expand_first_dictionary: settings.expand_first_dictionary,
        compact_glossaries: settings.compact_glossaries,
        show_expression_tags: settings.show_expression_tags,
        harmonic_frequency: settings.harmonic_frequency,
        deduplicate_pitch_accents: settings.deduplicate_pitch_accents,
        compact_pitch_accents: settings.compact_pitch_accents,
        custom_css: unsafe { text_in(settings.custom_css) }.unwrap().to_string(),
        card_format_count: settings.card_format_count,
        has_audio_sources: settings.has_audio_sources,
        two_column_layout: settings.two_column_layout,
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_add_dictionary_css(
    popup: &mut HoshikuzuPopup,
    name: *const c_char,
    css: *const c_char,
) {
    let (name, css) = unsafe { (text_in(name).unwrap(), text_in(css).unwrap()) };
    popup.popup.add_dictionary_css(name, css);
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_popup_set_viewport(
    popup: &mut HoshikuzuPopup,
    width: f32,
    height: f32,
) -> bool {
    popup.popup.set_viewport((width, height))
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_popup_set_dark(popup: &mut HoshikuzuPopup, dark: bool) {
    popup.popup.set_dark(dark);
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_popup_flush_stylesheets(popup: &mut HoshikuzuPopup) {
    popup.popup.flush_stylesheets();
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_popup_warm_up_caches(popup: &mut HoshikuzuPopup) {
    popup.popup.warm_up_caches(&mut popup.shaper);
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_popup_face_count(popup: &HoshikuzuPopup) -> usize {
    popup.shaper.fonts().faces.len()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_popup_face(popup: &HoshikuzuPopup, face: u8) -> HoshikuzuFace {
    face_out(popup.shaper.fonts(), face)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_entry_open(
    popup: &mut HoshikuzuPopup,
    json: *const c_char,
    index: usize,
    width: f32,
) -> *mut HoshikuzuPopupEntry {
    let json = unsafe { text_in(json) }.unwrap();
    let Ok(entry) = serde_json::from_str::<LookupResult>(json) else {
        return std::ptr::null_mut();
    };

    let laid = PopupEntry::open(&popup.popup, &mut popup.shaper, &entry, index, width);
    entry_out(popup, laid)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_kanji_open(
    popup: &mut HoshikuzuPopup,
    json: *const c_char,
    width: f32,
) -> *mut HoshikuzuPopupEntry {
    let json = unsafe { text_in(json) }.unwrap();
    let Ok(kanji) = serde_json::from_str::<KanjiResult>(json) else {
        return std::ptr::null_mut();
    };

    let laid = PopupEntry::open_kanji(&popup.popup, &mut popup.shaper, &kanji, width);
    entry_out(popup, laid)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_entry_free(entry: *mut HoshikuzuPopupEntry) {
    drop(unsafe { Box::from_raw(entry) });
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_popup_entry_height(entry: &HoshikuzuPopupEntry) -> f32 {
    entry.content.height()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_popup_entry_set_width(
    popup: &mut HoshikuzuPopup,
    entry: &mut HoshikuzuPopupEntry,
    width: f32,
    needs_restyle: bool,
) {
    entry
        .content
        .set_width(&popup.popup, &mut popup.shaper, width, needs_restyle);
    entry.recorded = record_entry(popup, &entry.content);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_entry_commands(
    entry: &HoshikuzuPopupEntry,
    count: *mut usize,
) -> *const HoshikuzuPopupCommand {
    unsafe { *count = entry.recorded.commands.len() };
    entry.recorded.commands.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_popup_entry_scroll_term(entry: &mut HoshikuzuPopupEntry, offset: f32) {
    entry.content.scroll_term(offset);
    for command in &mut entry.recorded.commands {
        if command.max_scroll_offset > 0.0 {
            command.scroll_offset = offset.clamp(0.0, command.max_scroll_offset);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_entry_slots(
    entry: &HoshikuzuPopupEntry,
    count: *mut usize,
) -> *const HoshikuzuButtonSlot {
    unsafe { *count = entry.recorded.slots.len() };
    entry.recorded.slots.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_popup_entry_tap(
    popup: &mut HoshikuzuPopup,
    entry: &mut HoshikuzuPopupEntry,
    x: f32,
    y: f32,
) -> HoshikuzuPopupTap {
    let Some(action) = entry.content.action_at(x, y) else {
        return HoshikuzuPopupTap {
            action: HoshikuzuPopupAction::None,
            text: text_out(None),
        };
    };

    let (action, text) = match action {
        PopupAction::Kanji(character) => (HoshikuzuPopupAction::Kanji, character.to_string()),
        PopupAction::Toggle(element) => {
            entry
                .content
                .toggle(&popup.popup, &mut popup.shaper, &[element]);
            entry.recorded = record_entry(popup, &entry.content);
            (HoshikuzuPopupAction::Changed, String::new())
        }
        PopupAction::Description(text) => (HoshikuzuPopupAction::Description, text),
        PopupAction::Link(PopupLink::Lookup(query)) => (HoshikuzuPopupAction::Lookup, query),
        PopupAction::Link(PopupLink::Open(url)) => (HoshikuzuPopupAction::Open, url),
        PopupAction::Text(_) => (HoshikuzuPopupAction::Text, String::new()),
        PopupAction::None => (HoshikuzuPopupAction::None, String::new()),
    };

    entry.text = text;
    HoshikuzuPopupTap {
        action,
        text: text_out(Some(&entry.text)),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_entry_toggled(
    entry: &HoshikuzuPopupEntry,
    count: *mut usize,
) -> *const usize {
    let toggled = entry.content.toggled();
    unsafe { *count = toggled.len() };
    toggled.as_ptr()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_entry_toggle(
    popup: &mut HoshikuzuPopup,
    entry: &mut HoshikuzuPopupEntry,
    elements: *const usize,
    count: usize,
) {
    let elements = unsafe { slice_in(elements, count) };
    entry
        .content
        .toggle(&popup.popup, &mut popup.shaper, elements);
    entry.recorded = record_entry(popup, &entry.content);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_entry_scan(
    entry: &mut HoshikuzuPopupEntry,
    x: f32,
    y: f32,
    scan: *mut HoshikuzuPopupScan,
) -> bool {
    let Some(text) = entry.content.hit_at(x, y).and_then(|hit| hit.text) else {
        return false;
    };

    let found = entry.content.scan(&text);
    entry.scan = Some((text.run, text.range.start, found.text));
    entry.text_before = found.text_before;

    let (_, _, text) = entry.scan.as_ref().unwrap();
    unsafe {
        *scan = HoshikuzuPopupScan {
            text: text_out(Some(text)),
            text_before: text_out(Some(&entry.text_before)),
            rect: rect_out(found.rect),
        }
    };
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_entry_highlight_rects(
    entry: &mut HoshikuzuPopupEntry,
    character_count: usize,
    count: *mut usize,
) -> *const HoshikuzuRect {
    entry.rects = match &entry.scan {
        Some((run, start, text)) => {
            let length: usize = text.chars().take(character_count).map(char::len_utf8).sum();
            let rects = entry.content.rects(*run, *start..*start + length as u32);
            rects.into_iter().map(rect_out).collect()
        }
        None => Vec::new(),
    };

    unsafe { *count = entry.rects.len() };
    entry.rects.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_popup_entry_text(entry: &HoshikuzuPopupEntry) -> HoshikuzuText {
    text_out(Some(entry.content.selectable_text()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_entry_caret_at(
    entry: &HoshikuzuPopupEntry,
    x: f32,
    y: f32,
    caret: *mut HoshikuzuCaret,
) -> bool {
    let Some(found) = entry.content.caret_at(x, y) else {
        return false;
    };

    unsafe { *caret = caret_out(found) };
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_entry_text_rects(
    entry: &mut HoshikuzuPopupEntry,
    range: HoshikuzuRange,
    count: *mut usize,
) -> *const HoshikuzuRect {
    let rects = entry.content.text_rects(range.start..range.end);
    entry.rects = rects.into_iter().map(rect_out).collect();

    unsafe { *count = entry.rects.len() };
    entry.rects.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_popup_entry_is_selectable_at(
    entry: &HoshikuzuPopupEntry,
    x: f32,
    y: f32,
) -> bool {
    entry.content.is_selectable_at(x, y)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_entry_select_dictionary(
    popup: &mut HoshikuzuPopup,
    entry: &mut HoshikuzuPopupEntry,
    x: f32,
    y: f32,
    name: *mut HoshikuzuText,
) -> bool {
    if !entry
        .content
        .select_dictionary(&popup.popup, &mut popup.shaper, x, y)
    {
        return false;
    }
    entry.recorded = record_entry(popup, &entry.content);
    entry.text = entry
        .content
        .selected_dictionary()
        .unwrap_or_default()
        .into();
    unsafe { *name = text_out(Some(&entry.text)) };
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_popup_entry_set_mining_states(
    popup: &mut HoshikuzuPopup,
    entry: &mut HoshikuzuPopupEntry,
    states: *const HoshikuzuMiningState,
    valid_format_flags: *const bool,
    count: usize,
    allow_dupes: bool,
    disable_show_notes: bool,
) {
    let (states, valid_format_flags) = unsafe {
        (
            super::slice_in(states, count),
            super::slice_in(valid_format_flags, count),
        )
    };
    let slots: Vec<(usize, String, usize)> = entry
        .content
        .document
        .elements_with_class("button-slot")
        .filter_map(|id| {
            let kind = entry
                .content
                .document
                .attribute(id, "data-kind")?
                .to_string();
            let slot_index = entry
                .content
                .document
                .attribute(id, "data-slot-index")?
                .parse::<usize>()
                .ok()
                .filter(|&slot_index| slot_index < count)?;
            Some((id, kind, slot_index))
        })
        .collect();

    update_entry(popup, entry, |document, popup| {
        let mut changed = false;
        for (id, kind, slot_index) in slots {
            let (state, is_duplicate) = (
                states[slot_index],
                states[slot_index] == HoshikuzuMiningState::Duplicate,
            );
            match kind.as_str() {
                "mine" => {
                    let state_name = match state {
                        HoshikuzuMiningState::Duplicate => "duplicate",
                        HoshikuzuMiningState::Failed => "error",
                        _ => "default",
                    };
                    let enabled = state != HoshikuzuMiningState::Failed
                        && valid_format_flags[slot_index]
                        && (!is_duplicate || allow_dupes);
                    changed |= document.set_attribute(popup, id, "data-state", Some(state_name));
                    changed |= document.set_attribute(
                        popup,
                        id,
                        "data-enabled",
                        Some(&enabled.to_string()),
                    );
                }
                "note" => {
                    let hidden = (!is_duplicate || disable_show_notes).then_some("");
                    changed |= document.attribute(id, "hidden").is_some() != hidden.is_some();
                    changed |= document.set_attribute(popup, id, "hidden", hidden);
                }
                _ => {}
            }
        }
        changed
    });
}

#[cfg(feature = "anki")]
pub struct HoshikuzuAnkiFields {
    context: FieldContext,
    text: String,
}

#[cfg(feature = "anki")]
#[repr(C)]
pub struct HoshikuzuDictionaryMedia {
    pub dictionary: HoshikuzuText,
    pub path: HoshikuzuText,
    pub filename: HoshikuzuText,
}

#[cfg(feature = "anki")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_anki_fields_new(
    card: *const c_char,
    context: *const c_char,
    read: HoshikuzuReadFile,
) -> *mut HoshikuzuAnkiFields {
    let card: Card = serde_json::from_str(unsafe { text_in(card) }.unwrap()).unwrap();
    let mut context: FieldContext =
        serde_json::from_str(unsafe { text_in(context) }.unwrap()).unwrap();
    context.card = card_content(card, Some(&MediaFiles(read)));

    Box::into_raw(Box::new(HoshikuzuAnkiFields {
        context,
        text: String::new(),
    }))
}

#[cfg(feature = "anki")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_anki_fields_fill(
    fields: &mut HoshikuzuAnkiFields,
    template: *const c_char,
) -> HoshikuzuText {
    fields.text = fields.context.fill(unsafe { text_in(template) }.unwrap());
    text_out(Some(&fields.text))
}

#[cfg(feature = "anki")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_anki_fields_tags(
    fields: &mut HoshikuzuAnkiFields,
    template: *const c_char,
) -> HoshikuzuText {
    fields.text = fields.context.tags(unsafe { text_in(template) }.unwrap());
    text_out(Some(&fields.text))
}

#[cfg(feature = "anki")]
#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_anki_fields_media_count(fields: &HoshikuzuAnkiFields) -> usize {
    fields.context.card.media.len()
}

#[cfg(feature = "anki")]
#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_anki_fields_media(
    fields: &HoshikuzuAnkiFields,
    index: usize,
) -> HoshikuzuDictionaryMedia {
    let media = &fields.context.card.media[index];
    HoshikuzuDictionaryMedia {
        dictionary: text_out(Some(&media.dictionary)),
        path: text_out(Some(&media.path)),
        filename: text_out(Some(&media.filename)),
    }
}

#[cfg(feature = "anki")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_anki_fields_free(fields: *mut HoshikuzuAnkiFields) {
    drop(unsafe { Box::from_raw(fields) });
}
