use std::ffi::c_char;
use std::path::Path;

use super::{HoshikuzuText, text_in, text_out};
use crate::book::epub::{Epub, SpineItemInfo};
use crate::book::search::SearchResult;
use crate::book::{Book, LoadedSpineItem};
use crate::font::Fonts;
use crate::settings::Settings;

pub struct HoshikuzuEpub {
    book: Book,
    fonts: Option<Fonts>,
    spine_item: Option<(usize, LoadedSpineItem)>,
    bytes: Vec<u8>,
    text: String,
    spine_item_info: Option<SpineItemInfo>,
    search_results: Vec<SearchResult>,
    image_positions: Vec<usize>,
}

impl HoshikuzuEpub {
    fn epub(&self) -> &Epub {
        self.book.epub().unwrap()
    }

    fn epub_mut(&mut self) -> &mut Epub {
        self.book.epub_mut().unwrap()
    }
}

fn spine_item<'a>(
    kept: &'a mut Option<(usize, LoadedSpineItem)>,
    book: &mut Book,
    fonts: &mut Option<Fonts>,
    spine: usize,
) -> &'a LoadedSpineItem {
    kept.take_if(|(kept, _)| *kept != spine);

    &kept
        .get_or_insert_with(|| {
            let fonts = fonts.get_or_insert_with(Fonts::system);
            let loaded = book.load_spine_item(spine, fonts);

            (spine, loaded.unwrap_or_default())
        })
        .1
}

#[repr(C)]
pub struct HoshikuzuSearchResult {
    pub spine: usize,
    pub character: usize,
    pub prefix: HoshikuzuText,
    pub matched: HoshikuzuText,
    pub suffix: HoshikuzuText,
    pub length: usize,
}

#[repr(C)]
pub struct HoshikuzuSpineItemInfo {
    pub characters: usize,
    pub has_fragments: bool,
    pub fragment_count: usize,
    pub image_count: usize,
}

#[repr(C)]
pub struct HoshikuzuFragment {
    pub name: HoshikuzuText,
    pub characters: usize,
}

#[repr(C)]
pub struct HoshikuzuResource {
    pub id: HoshikuzuText,
    pub href: HoshikuzuText,
    pub path: HoshikuzuText,
    pub media_type: HoshikuzuText,
    pub properties: HoshikuzuText,
}

#[repr(C)]
pub struct HoshikuzuSpineItem {
    pub resource: usize,
    pub is_linear: bool,
}

#[repr(C)]
pub struct HoshikuzuContentsEntry {
    pub label: HoshikuzuText,
    pub depth: usize,
    pub has_spine: bool,
    pub spine: usize,
    pub fragment: HoshikuzuText,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_epub_open(path: *const c_char) -> *mut HoshikuzuEpub {
    let path = unsafe { text_in(path) }.unwrap();
    let Ok(epub) = Epub::open(Path::new(path)) else {
        return std::ptr::null_mut();
    };

    Box::into_raw(Box::new(HoshikuzuEpub {
        book: Book::from_epub(epub, &Settings::default(), Vec::new()),
        fonts: None,
        spine_item: None,
        bytes: Vec::new(),
        text: String::new(),
        spine_item_info: None,
        search_results: Vec::new(),
        image_positions: Vec::new(),
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_epub_free(epub: *mut HoshikuzuEpub) {
    drop(unsafe { Box::from_raw(epub) });
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_epub_directory(epub: &HoshikuzuEpub) -> HoshikuzuText {
    text_out(Some(&epub.epub().package.directory))
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_epub_title(epub: &HoshikuzuEpub) -> HoshikuzuText {
    text_out(epub.epub().package.title.as_deref())
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_epub_author(epub: &HoshikuzuEpub) -> HoshikuzuText {
    text_out(epub.epub().package.author.as_deref())
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_epub_cover_id(epub: &HoshikuzuEpub) -> HoshikuzuText {
    text_out(epub.epub().package.cover_id.as_deref())
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_epub_resource_count(epub: &HoshikuzuEpub) -> usize {
    epub.epub().package.resources.len()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_epub_resource(epub: &HoshikuzuEpub, index: usize) -> HoshikuzuResource {
    let resource = &epub.epub().package.resources[index];

    HoshikuzuResource {
        id: text_out(Some(&resource.id)),
        href: text_out(Some(&resource.href)),
        path: text_out(Some(&resource.path)),
        media_type: text_out(Some(&resource.media_type)),
        properties: text_out(Some(&resource.properties)),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_epub_spine_item_count(epub: &HoshikuzuEpub) -> usize {
    epub.epub().package.spine_items.len()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_epub_spine_item(
    epub: &HoshikuzuEpub,
    index: usize,
) -> HoshikuzuSpineItem {
    let item = &epub.epub().package.spine_items[index];

    HoshikuzuSpineItem {
        resource: item.resource,
        is_linear: item.is_linear,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_epub_contents_count(epub: &HoshikuzuEpub) -> usize {
    epub.epub().package.contents.len()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_epub_contents_entry(
    epub: &HoshikuzuEpub,
    index: usize,
) -> HoshikuzuContentsEntry {
    let entry = &epub.epub().package.contents[index];

    HoshikuzuContentsEntry {
        label: text_out(Some(&entry.label)),
        depth: entry.depth,
        has_spine: entry.spine.is_some(),
        spine: entry.spine.unwrap_or_default(),
        fragment: text_out(entry.fragment.as_deref()),
    }
}

#[repr(C)]
pub struct HoshikuzuGuideEntry {
    pub kind: HoshikuzuText,
    pub has_spine: bool,
    pub spine: usize,
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_epub_guide_count(epub: &HoshikuzuEpub) -> usize {
    epub.epub().package.guide.len()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_epub_guide_entry(
    epub: &HoshikuzuEpub,
    index: usize,
) -> HoshikuzuGuideEntry {
    let entry = &epub.epub().package.guide[index];

    HoshikuzuGuideEntry {
        kind: text_out(Some(&entry.kind)),
        has_spine: entry.spine.is_some(),
        spine: entry.spine.unwrap_or_default(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_epub_read(
    epub: &mut HoshikuzuEpub,
    path: *const c_char,
    length: *mut usize,
) -> *const u8 {
    let path = unsafe { text_in(path) }.unwrap();
    let Some(bytes) = epub.epub_mut().read(path) else {
        return std::ptr::null();
    };

    epub.bytes = bytes;
    unsafe { *length = epub.bytes.len() };
    epub.bytes.as_ptr()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_epub_text(
    epub: &mut HoshikuzuEpub,
    path: *const c_char,
) -> HoshikuzuText {
    let path = unsafe { text_in(path) }.unwrap();
    let Some(text) = epub.epub_mut().text(path) else {
        return text_out(None);
    };

    epub.text = text;
    text_out(Some(&epub.text))
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_epub_spine_item_info(
    epub: &mut HoshikuzuEpub,
    spine: usize,
) -> HoshikuzuSpineItemInfo {
    let spine_item = spine_item(&mut epub.spine_item, &mut epub.book, &mut epub.fonts, spine);
    let info = epub
        .spine_item_info
        .insert(epub.book.epub().unwrap().spine_item_info(spine, spine_item));

    HoshikuzuSpineItemInfo {
        characters: info.characters,
        has_fragments: info.fragments.is_some(),
        fragment_count: info.fragments.as_ref().map_or(0, Vec::len),
        image_count: info.images.len(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_epub_spine_item_fragment(
    epub: &HoshikuzuEpub,
    index: usize,
) -> HoshikuzuFragment {
    let (name, characters) = &epub
        .spine_item_info
        .as_ref()
        .unwrap()
        .fragments
        .as_ref()
        .unwrap()[index];

    HoshikuzuFragment {
        name: text_out(Some(name)),
        characters: *characters,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_epub_spine_item_image(
    epub: &HoshikuzuEpub,
    index: usize,
) -> HoshikuzuText {
    text_out(Some(&epub.spine_item_info.as_ref().unwrap().images[index]))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_epub_search(
    epub: &mut HoshikuzuEpub,
    query: *const c_char,
    limit: usize,
) -> usize {
    let query = unsafe { text_in(query) }.unwrap();
    let fonts = epub.fonts.get_or_insert_with(Fonts::system);
    epub.search_results = epub.book.search(query, limit, fonts);
    epub.search_results.len()
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_epub_search_result(
    epub: &HoshikuzuEpub,
    index: usize,
) -> HoshikuzuSearchResult {
    let result = &epub.search_results[index];

    HoshikuzuSearchResult {
        spine: result.spine,
        character: result.character,
        prefix: text_out(Some(&result.prefix)),
        matched: text_out(Some(&result.matched)),
        suffix: text_out(Some(&result.suffix)),
        length: result.length,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn hoshikuzu_epub_readable_lines(
    epub: &mut HoshikuzuEpub,
    spine: usize,
    block_break: u32,
) -> HoshikuzuText {
    epub.text = spine_item(&mut epub.spine_item, &mut epub.book, &mut epub.fonts, spine)
        .tree
        .readable_lines(char::from_u32(block_break).unwrap());
    text_out(Some(&epub.text))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hoshikuzu_epub_image_positions(
    epub: &mut HoshikuzuEpub,
    spine: usize,
    count: *mut usize,
) -> *const usize {
    epub.image_positions =
        spine_item(&mut epub.spine_item, &mut epub.book, &mut epub.fonts, spine).image_positions();
    unsafe { *count = epub.image_positions.len() };
    epub.image_positions.as_ptr()
}
