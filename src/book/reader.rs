use std::collections::BTreeMap;
use std::ops::{Deref, Range};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::book::count::Counts;
use crate::book::epub;
use crate::book::{Book, LoadedSpineItem, Source, Store};
use crate::display::{self, DisplayList, RectItem, Shape};
use crate::font::Fonts;
use crate::geom::Rect;
use crate::layout::query::{Caret, Hit, Index, View};
use crate::layout::{HostLayout, LaidPicture, Layout, lay_out, relayout};
use crate::settings::{FuriganaMode, Settings};
use crate::shape::{Role, ShapedParagraph, Shaper};
use crate::tree::Tree;

const BLUR_DOWNSCALE: f32 = 6.0;

pub struct IllustrationLocation {
    pub image: u32,
    pub path: String,
    pub counted: usize,
    pub page: usize,
    pub scroll: f32,
}

pub struct LaidSpineItem {
    spine_index: usize,
    tree: Tree,
    counts: Counts,
    layout: Layout,
    index: Index,
    revealed_readings: FxHashSet<u32>,
    marks: BTreeMap<u32, Vec<Mark>>,
    blurred_images: FxHashSet<u32>,
    blur_radius: f32,
    blurred_pixels: FxHashMap<u32, ((f32, f32, f32), image::RgbaImage)>,
    decoded_images: FxHashMap<u32, image::RgbaImage>,
    stale: bool,
}

#[derive(Clone, Default)]
pub struct Mark {
    pub range: Range<u32>,
    pub text_color: Option<[u8; 4]>,
    pub background: Option<[u8; 4]>,
    pub underline: Option<([u8; 4], f32)>,
}

#[derive(Debug, PartialEq)]
pub enum Link {
    Internal {
        spine: usize,
        fragment: Option<String>,
    },
    External(String),
}

pub struct Frame {
    pub background: [u8; 4],
    pub pages: Vec<(DisplayList, f32)>,
    pub spine_items: Vec<usize>,
    pub underlays: Vec<RectItem>,
    pub top: f32,
    pub clip: Option<Rect>,
}

struct Engine {
    book: Book,
    shaper: Shaper,
}

struct LayoutJob {
    spine_index: usize,
    settings: Settings,
    previous: Vec<Option<ShapedParagraph>>,
}

struct LayoutThread {
    jobs: Sender<LayoutJob>,
    laid: Receiver<LaidSpineItem>,
    pending: Vec<usize>,
}

pub struct FontsGuard<'a>(MutexGuard<'a, Engine>);

impl Deref for FontsGuard<'_> {
    type Target = Fonts;

    fn deref(&self) -> &Fonts {
        self.0.shaper.fonts()
    }
}

pub type LayoutListener = Arc<dyn Fn() + Send + Sync>;

pub struct Reader {
    engine: Arc<Mutex<Engine>>,
    spine: Vec<String>,
    layout_thread: Option<LayoutThread>,
    layout_listener: Option<LayoutListener>,
    settings: Settings,
    size: (f32, f32),
    background: [u8; 4],
    spine_index: usize,
    page: usize,
    position: u32,
    scroll_offset: f32,
    laid_spine_item: LaidSpineItem,
    neighbors: Vec<LaidSpineItem>,
}

fn lay_out_spine_item(
    book: &mut Book,
    shaper: &mut Shaper,
    settings: &Settings,
    spine_index: usize,
    previous: Vec<Option<ShapedParagraph>>,
) -> LaidSpineItem {
    let spine = book
        .load_spine_item(spine_index, &mut shaper.fonts)
        .unwrap_or_default();
    let layout = relayout(
        &spine.tree,
        shaper,
        settings,
        previous,
        HostLayout::default(),
    );
    let index = Index::new(&spine.tree, &layout, settings, &mut shaper.fonts);
    LaidSpineItem::new(spine_index, spine, layout, index)
}

fn start_layout_thread(
    engine: Arc<Mutex<Engine>>,
    listener: Option<LayoutListener>,
) -> LayoutThread {
    let (jobs, received_jobs) = channel::<LayoutJob>();
    let (sent_laid, laid) = channel();
    std::thread::spawn(move || {
        for job in received_jobs {
            let mut engine = engine.lock().unwrap();
            let Engine { book, shaper } = &mut *engine;
            let laid_spine_item =
                lay_out_spine_item(book, shaper, &job.settings, job.spine_index, job.previous);
            drop(engine);
            if sent_laid.send(laid_spine_item).is_err() {
                return;
            }
            if let Some(listener) = &listener {
                listener();
            }
        }
    });

    LayoutThread {
        jobs,
        laid,
        pending: Vec::new(),
    }
}

pub fn blur_image(pixels: &image::RgbaImage, size: (f32, f32), radius: f32) -> image::RgbaImage {
    let sigma = radius / BLUR_DOWNSCALE;
    let pad = (sigma * 3.0).ceil() as u32;
    let (width, height) = (
        ((size.0 / BLUR_DOWNSCALE).round() as u32).max(1),
        ((size.1 / BLUR_DOWNSCALE).round() as u32).max(1),
    );
    let mut premultiplied = pixels.clone();
    for pixel in premultiplied.pixels_mut() {
        for k in 0..3 {
            pixel[k] = ((pixel[k] as u32 * pixel[3] as u32 + 127) / 255) as u8;
        }
    }

    let small = image::imageops::resize(
        &premultiplied,
        width,
        height,
        image::imageops::FilterType::Triangle,
    );
    let mut canvas = image::RgbaImage::new(width + 2 * pad, height + 2 * pad);
    image::imageops::replace(&mut canvas, &small, pad as i64, pad as i64);

    let canvas = image::imageops::blur(&canvas, sigma);
    let mut out = image::imageops::crop_imm(&canvas, pad, pad, width, height).to_image();
    for pixel in out.pixels_mut() {
        for k in 0..3 {
            pixel[k] = (pixel[k] as u32 * 255)
                .checked_div(pixel[3] as u32)
                .unwrap_or(0)
                .min(255) as u8;
        }
    }

    out
}

impl LaidSpineItem {
    fn new(
        spine_index: usize,
        spine: LoadedSpineItem,
        layout: Layout,
        index: Index,
    ) -> LaidSpineItem {
        LaidSpineItem {
            spine_index,
            tree: spine.tree,
            counts: spine.counts,
            layout,
            index,
            revealed_readings: FxHashSet::default(),
            marks: BTreeMap::new(),
            blurred_images: FxHashSet::default(),
            blur_radius: 0.0,
            blurred_pixels: FxHashMap::default(),
            decoded_images: FxHashMap::default(),
            stale: false,
        }
    }

    pub fn spine_index(&self) -> usize {
        self.spine_index
    }

    pub fn tree(&self) -> &Tree {
        &self.tree
    }

    pub fn counts(&self) -> &Counts {
        &self.counts
    }

    pub fn index(&self) -> &Index {
        &self.index
    }

    pub fn page_offsets(&self) -> Vec<u32> {
        let end = self.tree.text.len() as u32;
        let page_count = self.index.page_count();

        (0..page_count)
            .map(|page| {
                (page..page_count)
                    .find_map(|page| self.index.first_offset_on(page))
                    .unwrap_or(end)
            })
            .collect()
    }

    pub fn pictures(&self) -> &[LaidPicture] {
        &self.layout.flow.pictures
    }

    #[cfg(feature = "tools")]
    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    pub fn revealed_readings(&self) -> &FxHashSet<u32> {
        &self.revealed_readings
    }

    pub fn set_revealed_readings(&mut self, revealed_readings: FxHashSet<u32>) {
        self.revealed_readings = revealed_readings;
    }

    #[cfg(feature = "tools")]
    pub fn marks(&self) -> &BTreeMap<u32, Vec<Mark>> {
        &self.marks
    }

    pub fn set_marks(&mut self, marks: BTreeMap<u32, Vec<Mark>>) {
        self.marks = marks;
    }

    pub fn is_blurred(&self, image: u32) -> bool {
        self.blurred_images.contains(&image)
    }

    pub fn set_blurred_images(&mut self, images: FxHashSet<u32>, radius: f32) {
        self.blurred_images = images;
        self.blur_radius = radius;
    }

    fn blurred_image(&mut self, book: &mut Book, image: u32) -> Option<&image::RgbaImage> {
        if !self.is_blurred(image) {
            return None;
        }

        let radius = self.blur_radius;
        let (width, height) = self
            .layout
            .flow
            .pictures
            .iter()
            .find(|picture| picture.image == image)
            .map(|picture| (picture.width, picture.height))?;
        let key = (width, height, radius);

        if self
            .blurred_pixels
            .get(&image)
            .is_none_or(|(cached, _)| *cached != key)
        {
            if !self.decoded_images.contains_key(&image) {
                let pixels = book.decoded_image(&self.tree, image, false)?.into_rgba8();
                self.decoded_images.insert(image, pixels);
            }

            self.blurred_pixels.insert(
                image,
                (
                    key,
                    blur_image(&self.decoded_images[&image], (width, height), radius),
                ),
            );
        }

        self.blurred_pixels.get(&image).map(|(_, pixels)| pixels)
    }
}

pub type SpineItemSummary = (usize, usize, String, Vec<(u32, String)>);

pub fn lay_out_book(
    path: PathBuf,
    settings: Settings,
    load_fonts: impl FnOnce() -> Fonts + Send + 'static,
    size: (f32, f32),
) -> Receiver<SpineItemSummary> {
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        let Ok(Reader {
            engine,
            settings,
            laid_spine_item,
            ..
        }) = Reader::open(&path, settings, load_fonts(), size)
        else {
            return;
        };
        let mut engine = engine.lock().unwrap();
        let Engine { book, shaper } = &mut *engine;
        let mut first = Some(laid_spine_item);

        for spine in 0..book.spine.len() {
            let laid_spine_item = first
                .take()
                .unwrap_or_else(|| lay_out_spine_item(book, shaper, &settings, spine, Vec::new()));
            if sender
                .send((
                    spine,
                    laid_spine_item.index.page_count(),
                    laid_spine_item.tree.text,
                    laid_spine_item.tree.hidden_text,
                ))
                .is_err()
            {
                return;
            }
        }
    });

    receiver
}

impl Reader {
    pub fn open(
        path: &Path,
        mut settings: Settings,
        fonts: Fonts,
        size: (f32, f32),
    ) -> Result<Reader, String> {
        settings.is_paired = settings.shows_spread(size);
        (settings.page_width, settings.page_height) = settings.page_size(size);

        let book = Book::open(path, &settings, Vec::new())?;
        Ok(Self::from_book(book, settings, fonts, size, 0))
    }

    pub fn from_documents(
        spine: Vec<String>,
        read: impl FnMut(&str) -> Option<Vec<u8>> + Send + 'static,
        mut settings: Settings,
        fonts: Fonts,
        size: (f32, f32),
        initial: usize,
    ) -> Result<Reader, String> {
        if initial >= spine.len() {
            return Err("the starting document is not in the spine".into());
        }
        settings.is_paired = settings.shows_spread(size);
        (settings.page_width, settings.page_height) = settings.page_size(size);
        let store = Store {
            source: Source::Documents(Box::new(read)),
            image_sizes: FxHashMap::default(),
            fonts: Default::default(),
        };
        let book = Book::new(store, spine, Vec::new(), &settings, Vec::new());
        Ok(Self::from_book(book, settings, fonts, size, initial))
    }

    fn from_book(
        mut book: Book,
        settings: Settings,
        fonts: Fonts,
        size: (f32, f32),
        initial: usize,
    ) -> Reader {
        let mut shaper = Shaper::new(fonts, settings.vertical_writing, settings.allows_hanging());
        let laid_spine_item =
            lay_out_spine_item(&mut book, &mut shaper, &settings, initial, Vec::new());
        let mut reader = Reader {
            spine: book.spine.clone(),
            engine: Arc::new(Mutex::new(Engine { book, shaper })),
            layout_thread: None,
            layout_listener: None,
            settings,
            size,
            background: [255, 255, 255, 255],
            spine_index: initial,
            page: 0,
            position: 0,
            scroll_offset: 0.0,
            laid_spine_item,
            neighbors: Vec::new(),
        };
        reader.align_to_spread();
        if reader.settings.continuous_mode {
            reader.fill_neighbors();
        }

        reader
    }

    pub fn spine_index(&self) -> usize {
        self.spine_index
    }

    pub fn page(&self) -> usize {
        self.page
    }

    pub fn position(&self) -> u32 {
        self.position
    }

    pub fn scroll_offset(&self) -> f32 {
        self.scroll_offset
    }

    pub fn size(&self) -> (f32, f32) {
        self.size
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    pub fn set_size(&mut self, size: (f32, f32)) {
        self.size = size;
    }

    pub fn set_background(&mut self, background: [u8; 4]) {
        self.background = background;
    }

    pub fn fonts(&self) -> FontsGuard<'_> {
        FontsGuard(self.engine.lock().unwrap())
    }

    pub fn laid_spine_item(&self) -> &LaidSpineItem {
        &self.laid_spine_item
    }

    pub fn neighbors(&self) -> &[LaidSpineItem] {
        &self.neighbors
    }

    pub fn laid_spine_items_mut(&mut self) -> impl Iterator<Item = &mut LaidSpineItem> {
        std::iter::once(&mut self.laid_spine_item).chain(self.neighbors.iter_mut())
    }

    pub fn is_paired(&self) -> bool {
        self.settings.is_paired
    }

    fn block_size(&self) -> f32 {
        if self.settings.vertical_writing {
            self.size.0
        } else {
            self.size.1
        }
    }

    fn inner_block_size(&self) -> f32 {
        let [_, _, bottom, left] = self.settings.insets();
        let end_inset = if self.settings.vertical_writing {
            left
        } else {
            bottom
        };

        self.block_size() - self.laid_spine_item.layout.origin - end_inset
    }

    pub fn laid_spine_item_in(&self, spine: usize) -> Option<&LaidSpineItem> {
        if spine == self.spine_index {
            Some(&self.laid_spine_item)
        } else {
            self.neighbors.iter().find(|laid_spine_item| {
                laid_spine_item.spine_index == spine && !laid_spine_item.stale
            })
        }
    }

    fn lay_out_neighbor(&mut self, spine_index: usize) {
        self.wait_for_layout(spine_index);

        match self
            .neighbors
            .iter()
            .position(|laid_spine_item| laid_spine_item.spine_index == spine_index)
        {
            Some(k) if self.neighbors[k].stale => {
                let previous = std::mem::take(&mut self.neighbors[k].layout.paragraphs);
                let LaidSpineItem {
                    tree,
                    layout,
                    index,
                    ..
                } = self.lay_out_with(spine_index, previous);
                let laid_spine_item = &mut self.neighbors[k];
                (
                    laid_spine_item.tree,
                    laid_spine_item.layout,
                    laid_spine_item.index,
                    laid_spine_item.stale,
                ) = (tree, layout, index, false);
            }
            Some(_) => {}
            None => {
                let laid_spine_item = self.lay_out_spine_item(spine_index);
                self.neighbors.push(laid_spine_item);
            }
        }
    }

    fn enter_spine_item(&mut self, spine: usize) {
        self.lay_out_neighbor(spine);
        let k = self
            .neighbors
            .iter()
            .position(|laid_spine_item| laid_spine_item.spine_index == spine)
            .unwrap();
        let previous = std::mem::replace(&mut self.laid_spine_item, self.neighbors.swap_remove(k));
        self.neighbors.push(previous);
        self.spine_index = spine;
    }

    fn fill_neighbors(&mut self) -> f32 {
        let (mut end, mut spine) = (self.laid_spine_item.layout.extent, self.spine_index + 1);
        while self.settings.continuous_mode
            && end < self.scroll_offset + self.inner_block_size()
            && spine < self.spine.len()
        {
            self.lay_out_neighbor(spine);
            end += self.laid_spine_item_in(spine).unwrap().layout.extent;
            spine += 1;
        }

        let near = self.spine_index.saturating_sub(1)..=spine.max(self.next_ahead());
        self.neighbors
            .retain(|laid_spine_item| near.contains(&laid_spine_item.spine_index));

        end
    }

    fn next_ahead(&self) -> usize {
        let visible_spine_items = self.visible_spine_items();
        let mut spine = self.spine_index + visible_spine_items.len();
        if !self.settings.continuous_mode {
            return spine;
        }

        let reach = self.scroll_offset + 2.0 * self.inner_block_size();
        let mut end: f32 = visible_spine_items
            .iter()
            .map(|(laid_spine_item, _)| laid_spine_item.layout.extent)
            .sum();
        while let (true, Some(laid_spine_item)) = (end < reach, self.laid_spine_item_in(spine)) {
            end += laid_spine_item.layout.extent;
            spine += 1;
        }

        spine
    }

    fn enter_spine_item_at_scroll(&mut self) {
        while self.scroll_offset < 0.0 && self.spine_index > 0 {
            self.enter_spine_item(self.spine_index - 1);
            self.scroll_offset += self.laid_spine_item.layout.extent;
        }

        while self.scroll_offset >= self.laid_spine_item.layout.extent
            && self.spine_index + 1 < self.spine.len()
        {
            self.scroll_offset -= self.laid_spine_item.layout.extent;
            self.enter_spine_item(self.spine_index + 1);
        }
    }

    fn set_scroll_offset(&mut self, scroll_offset: f32) {
        self.scroll_offset = scroll_offset;

        if self.settings.continuous_mode {
            self.enter_spine_item_at_scroll();

            let end = self.fill_neighbors();
            if end < self.scroll_offset + self.inner_block_size() {
                self.scroll_offset = end - self.inner_block_size();
                self.enter_spine_item_at_scroll();
            }

            self.scroll_offset = self.scroll_offset.max(0.0);
        }

        self.fill_neighbors();
    }

    fn scroll_to_line(&mut self, offset: u32) {
        let vertical_writing = self.settings.vertical_writing;
        let line_start = |line: Rect| if vertical_writing { self.size.0 - line.x - line.width } else { line.y } - self.laid_spine_item.layout.origin;
        let start = self
            .laid_spine_item
            .index
            .line_rect(offset)
            .map_or(self.scroll_offset, line_start);
        self.set_scroll_offset(start);
    }

    pub fn scroll_to(&mut self, scroll_offset: f32) {
        self.set_scroll_offset(scroll_offset);
        self.position = self.first_visible_offset();
    }

    fn visible_spine_items(&self) -> Vec<(&LaidSpineItem, f32)> {
        let mut spine_items = vec![(&self.laid_spine_item, 0.0)];
        let mut end = self.laid_spine_item.layout.extent;
        while let (true, Some(laid_spine_item)) = (
            self.settings.continuous_mode && end < self.scroll_offset + self.inner_block_size(),
            self.laid_spine_item_in(self.spine_index + spine_items.len()),
        ) {
            spine_items.push((laid_spine_item, end));
            end += laid_spine_item.layout.extent;
        }

        spine_items
    }

    fn laid_spine_item_at(&self, x: f32, y: f32) -> (&LaidSpineItem, View) {
        let block_position = self.scroll_offset - self.laid_spine_item.layout.origin
            + if self.settings.vertical_writing {
                self.size.0 - x
            } else {
                y
            };
        let visible_spine_items = self.visible_spine_items();
        let &(laid_spine_item, start) = visible_spine_items
            .iter()
            .rev()
            .find(|(_, start)| *start <= block_position)
            .unwrap_or(&visible_spine_items[0]);

        (laid_spine_item, self.view_at(start))
    }

    pub fn spine_item_at(&self, x: f32, y: f32) -> usize {
        self.laid_spine_item_at(x, y).0.spine_index
    }

    fn first_visible_offset_of(&self, laid_spine_item: &LaidSpineItem, start: f32) -> u32 {
        let (vertical_writing, edge) = (
            self.settings.vertical_writing,
            self.scroll_offset - start + laid_spine_item.layout.origin,
        );
        laid_spine_item
            .index
            .first_offset_where(0, |rect| {
                if vertical_writing {
                    rect.x < self.size.0 - edge - 0.01
                } else {
                    rect.y + rect.height > edge + 0.01
                }
            })
            .unwrap_or(0)
    }

    fn first_visible_offset(&self) -> u32 {
        let index = &self.laid_spine_item.index;

        if self.settings.continuous_mode {
            return self.first_visible_offset_of(&self.laid_spine_item, 0.0);
        }

        (self.page..index.page_count())
            .find_map(|page| index.first_offset_on(page))
            .unwrap_or(self.laid_spine_item.tree.text.len() as u32)
    }

    pub fn page_size(&self) -> (f32, f32) {
        self.settings.page_size(self.size)
    }

    pub fn page_area(&self) -> (f32, f32) {
        self.settings.page_area(self.size)
    }

    fn align_to_spread(&mut self) {
        if self.is_paired() {
            self.page -= self.page % 2;
        }
    }

    pub fn view(&self) -> View {
        self.view_at(0.0)
    }

    fn view_at(&self, start: f32) -> View {
        if self.settings.continuous_mode {
            return View::continuous(self.scroll_offset - start, self.settings.vertical_writing);
        }

        View::new(
            self.page,
            self.laid_spine_item.index.page_count(),
            self.page_size().0,
            self.is_paired(),
            self.settings.vertical_writing,
            self.laid_spine_item.tree.is_image_page,
            self.page_area().0,
        )
    }

    pub fn relayout(&mut self) {
        self.settings.is_paired = self.settings.shows_spread(self.size);
        (self.settings.page_width, self.settings.page_height) = self.page_size();

        self.layout_thread = None;
        for laid_spine_item in &mut self.neighbors {
            laid_spine_item.stale = true;
        }

        self.engine.lock().unwrap().book.restyle(&self.settings);

        let previous = std::mem::take(&mut self.laid_spine_item.layout.paragraphs);
        let LaidSpineItem {
            tree,
            layout,
            index,
            ..
        } = self.lay_out_with(self.spine_index, previous);

        (
            self.laid_spine_item.tree,
            self.laid_spine_item.layout,
            self.laid_spine_item.index,
        ) = (tree, layout, index);
        self.page = self.laid_spine_item.index.page_of(self.position);
        self.align_to_spread();

        if self.settings.continuous_mode {
            let spine_index = self.spine_index;
            self.scroll_to_line(self.position);

            if self.spine_index != spine_index {
                self.position = self.first_visible_offset();
            }
        }
    }

    pub fn resize(&mut self, width: f32, height: f32) {
        self.size = (width, height);
        self.relayout();
    }

    fn pages_per_turn(&self) -> usize {
        if self.is_paired() { 2 } else { 1 }
    }

    pub fn go_to_page(&mut self, spine: usize, page: Option<usize>) {
        if spine != self.spine_index {
            self.enter_spine_item(spine);
        }

        self.page = page
            .unwrap_or(self.laid_spine_item.index.page_count() - 1)
            .min(self.laid_spine_item.index.page_count() - 1);
        self.align_to_spread();
        self.set_scroll_offset(if self.settings.continuous_mode && page.is_none() {
            (self.laid_spine_item.layout.extent - self.inner_block_size()).max(0.0)
        } else {
            0.0
        });
        self.position = self.first_visible_offset();
    }

    pub fn go_to_laid_spine_item(&mut self, laid_spine_item: LaidSpineItem, page: usize) {
        let spine = laid_spine_item.spine_index;

        if spine == self.spine_index {
            self.laid_spine_item = laid_spine_item;
        } else {
            self.neighbors
                .retain(|neighbor| neighbor.spine_index != spine);
            self.neighbors.push(laid_spine_item);
        }

        self.go_to_page(spine, Some(page));
    }

    pub fn lay_out_next_neighbor(&mut self) -> bool {
        let near = [self.next_ahead(), self.spine_index.wrapping_sub(1)];
        let Some(&spine) = near
            .iter()
            .find(|&&k| k < self.spine.len() && self.laid_spine_item_in(k).is_none())
        else {
            return false;
        };

        self.lay_out_neighbor(spine);

        true
    }

    pub fn go_to_position(&mut self, spine: usize, offset: u32) {
        self.go_to_page(spine, Some(0));
        self.show_offset(offset);
        if self.spine_index == spine {
            self.position = offset;
        }
    }

    pub fn next_page(&mut self) {
        if self.page + self.pages_per_turn() < self.laid_spine_item.index.page_count() {
            self.go_to_page(self.spine_index, Some(self.page + self.pages_per_turn()));
        } else if self.spine_index + 1 < self.spine.len() {
            self.go_to_page(self.spine_index + 1, Some(0));
        }
    }

    pub fn previous_page(&mut self) {
        if self.page >= self.pages_per_turn() {
            self.go_to_page(self.spine_index, Some(self.page - self.pages_per_turn()));
        } else if self.spine_index > 0 {
            self.go_to_page(self.spine_index - 1, None);
        }
    }

    pub fn contents(&self) -> Vec<(String, usize, Option<String>)> {
        let toc = self.engine.lock().unwrap().book.toc.clone();
        if toc.is_empty() {
            return self
                .spine
                .iter()
                .enumerate()
                .map(|(k, name)| (name.clone(), k, None))
                .collect();
        }

        toc
    }

    pub fn spine_item_count(&self) -> usize {
        self.spine.len()
    }

    pub fn spine_item_path(&self, spine: usize) -> &str {
        &self.spine[spine]
    }

    pub fn spine_item_source(&mut self, spine: usize) -> Option<String> {
        self.engine
            .lock()
            .unwrap()
            .book
            .store
            .text(&self.spine[spine])
    }

    pub fn link_at(&self, x: f32, y: f32) -> Option<Link> {
        let (laid_spine_item, view) = self.laid_spine_item_at(x, y);
        let hit = laid_spine_item.index.view_hit_at(&view, x, y)?;
        let (_, href) = laid_spine_item
            .tree
            .links
            .iter()
            .find(|(range, _)| range.contains(&hit.range.start))?;

        if epub::is_external(href) {
            return Some(Link::External(href.clone()));
        }

        let (spine, fragment) = self.link_target(laid_spine_item.spine_index, href)?;

        Some(Link::Internal { spine, fragment })
    }

    pub fn follow_link(&mut self, link: &Link) -> bool {
        let Link::Internal { spine, fragment } = link else {
            return false;
        };

        self.go_to_anchor(*spine, fragment.as_deref());

        true
    }

    pub fn link_target(&self, spine: usize, href: &str) -> Option<(usize, Option<String>)> {
        epub::link_target(&self.spine, spine, href)
    }

    pub fn image_at(&self, x: f32, y: f32) -> Option<u32> {
        let (laid_spine_item, view) = self.laid_spine_item_at(x, y);
        let (page, x, y) = view.locate(x, y)?;
        let list = self.display_list(laid_spine_item, &view, page, 0.0);

        let illustrations: Vec<u32> = laid_spine_item.tree.illustrations().collect();

        list.images
            .iter()
            .filter(|item| illustrations.contains(&item.image))
            .find(|item| {
                item.x <= x && x < item.x + item.width && item.y <= y && y < item.y + item.height
            })
            .map(|item| item.image)
    }

    pub fn reveal_readings_at(&mut self, x: f32, y: f32) -> bool {
        if self.settings.furigana_mode != FuriganaMode::Toggle {
            return false;
        }

        let Some((spine_index, offset)) = self
            .hit_at(x, y)
            .map(|hit| (self.spine_item_at(x, y), hit.range.start))
        else {
            return false;
        };
        let laid_spine_item = if spine_index == self.spine_index {
            &mut self.laid_spine_item
        } else {
            self.neighbors
                .iter_mut()
                .find(|laid_spine_item| laid_spine_item.spine_index == spine_index)
                .unwrap()
        };
        let Some(paragraph) = laid_spine_item
            .tree
            .paragraphs
            .iter()
            .find(|paragraph| paragraph.text.contains(&offset))
        else {
            return false;
        };
        let rubies = &paragraph.rubies;
        let Some(k) = rubies.iter().position(|ruby| {
            ruby.base.contains(&offset)
                && !laid_spine_item.revealed_readings.contains(&ruby.base.start)
        }) else {
            return false;
        };
        let (mut first, mut last) = (k, k);
        while first > 0 && rubies[first - 1].base.end == rubies[first].base.start {
            first -= 1;
        }

        while last + 1 < rubies.len() && rubies[last + 1].base.start == rubies[last].base.end {
            last += 1;
        }

        laid_spine_item
            .revealed_readings
            .extend(rubies[first..=last].iter().map(|ruby| ruby.base.start));

        true
    }

    pub fn go_to_anchor(&mut self, spine: usize, fragment: Option<&str>) {
        self.go_to_page(spine, Some(0));

        if let Some(&(_, offset)) = fragment.and_then(|fragment| {
            self.laid_spine_item
                .tree
                .anchors
                .iter()
                .find(|(id, _)| id == fragment)
        }) {
            self.show_offset(offset);
        }
    }

    pub fn show_offset(&mut self, offset: u32) {
        let page = self.laid_spine_item.index.page_of(offset);
        self.go_to_page(self.spine_index, Some(page));

        if self.settings.continuous_mode {
            self.scroll_to_line(offset);
            self.position = self.first_visible_offset();
        }
    }

    pub fn spine_item_text(&self) -> &str {
        &self.laid_spine_item.tree.text
    }

    pub fn page_of(&self, offset: u32) -> usize {
        self.laid_spine_item.index.page_of(offset)
    }

    fn visible_range_of(&self, laid_spine_item: &LaidSpineItem, start: f32) -> Range<u32> {
        let index = &laid_spine_item.index;
        let end = self.page + self.view().pages.len();
        let (edge, origin) = (self.scroll_offset - start, laid_spine_item.layout.origin);
        let is_after = |rect: &Rect| {
            if self.settings.vertical_writing {
                rect.x + rect.width <= origin - edge
            } else {
                rect.y >= edge + self.size.1 - origin
            }
        };
        let next = if self.settings.continuous_mode {
            index.first_offset_where(0, is_after)
        } else {
            (end..index.page_count()).find_map(|page| index.first_offset_on(page))
        };
        let next = next.unwrap_or(laid_spine_item.tree.text.len() as u32);
        let first = if self.settings.continuous_mode {
            self.first_visible_offset_of(laid_spine_item, start)
        } else {
            self.first_visible_offset()
        };

        first.min(next)..next
    }

    pub fn visible_range(&self) -> Range<u32> {
        self.visible_range_of(&self.laid_spine_item, 0.0)
    }

    pub fn visible_range_in(&self, spine: usize) -> Option<Range<u32>> {
        self.visible_spine_items()
            .into_iter()
            .find(|(laid_spine_item, _)| laid_spine_item.spine_index == spine)
            .map(|(laid_spine_item, start)| self.visible_range_of(laid_spine_item, start))
    }

    pub fn text_rects(&self, range: Range<u32>) -> Vec<Rect> {
        self.laid_spine_item.index.view_rects(&self.view(), range)
    }

    pub fn text_rects_in(&self, spine: usize, range: Range<u32>) -> Vec<Rect> {
        self.visible_spine_items()
            .into_iter()
            .find(|(laid_spine_item, _)| laid_spine_item.spine_index == spine)
            .map_or(Vec::new(), |(laid_spine_item, start)| {
                laid_spine_item
                    .index
                    .view_rects(&self.view_at(start), range)
            })
    }

    pub fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        let (laid_spine_item, view) = self.laid_spine_item_at(x, y);
        laid_spine_item.index.view_hit_at(&view, x, y)
    }

    pub fn caret_at(&self, x: f32, y: f32) -> Option<Caret> {
        let (laid_spine_item, view) = self.laid_spine_item_at(x, y);
        laid_spine_item.index.view_caret_at(&view, x, y)
    }

    pub fn lay_out_spine_item(&mut self, spine: usize) -> LaidSpineItem {
        self.lay_out_with(spine, Vec::new())
    }

    fn lay_out_with(&self, spine: usize, previous: Vec<Option<ShapedParagraph>>) -> LaidSpineItem {
        let mut engine = self.engine.lock().unwrap();
        let Engine { book, shaper } = &mut *engine;
        lay_out_spine_item(book, shaper, &self.settings, spine, previous)
    }

    pub fn lay_out_neighbors_in_background(&mut self) {
        let wanted = [self.next_ahead(), self.spine_index.wrapping_sub(1)];
        for spine_index in wanted {
            let laid = self.laid_spine_item_in(spine_index).is_some();
            let pending = self
                .layout_thread
                .as_ref()
                .is_some_and(|thread| thread.pending.contains(&spine_index));
            if spine_index >= self.spine.len() || laid || pending {
                continue;
            }

            let previous = self
                .neighbors
                .iter_mut()
                .find(|laid_spine_item| laid_spine_item.spine_index == spine_index)
                .map(|laid_spine_item| std::mem::take(&mut laid_spine_item.layout.paragraphs))
                .unwrap_or_default();
            let job = LayoutJob {
                spine_index,
                settings: self.settings.clone(),
                previous,
            };
            let thread = self.layout_thread.get_or_insert_with(|| {
                start_layout_thread(self.engine.clone(), self.layout_listener.clone())
            });
            thread.jobs.send(job).unwrap();
            thread.pending.push(spine_index);
        }
    }

    pub fn set_layout_listener(&mut self, listener: LayoutListener) {
        self.layout_thread = None;
        self.layout_listener = Some(listener);
    }

    pub fn receive_laid_neighbors(&mut self) -> bool {
        let Some(thread) = &mut self.layout_thread else {
            return false;
        };

        let laid: Vec<LaidSpineItem> = thread.laid.try_iter().collect();
        for laid_spine_item in &laid {
            thread
                .pending
                .retain(|&spine| spine != laid_spine_item.spine_index);
        }

        let received = !laid.is_empty();
        for laid_spine_item in laid {
            self.adopt(laid_spine_item);
        }

        received
    }

    fn wait_for_layout(&mut self, spine_index: usize) {
        while let Some(thread) = &mut self.layout_thread
            && thread.pending.contains(&spine_index)
        {
            let laid_spine_item = thread.laid.recv().unwrap();
            thread
                .pending
                .retain(|&spine| spine != laid_spine_item.spine_index);
            self.adopt(laid_spine_item);
        }
    }

    fn adopt(&mut self, laid_spine_item: LaidSpineItem) {
        if laid_spine_item.spine_index == self.spine_index {
            return;
        }

        self.neighbors
            .retain(|neighbor| neighbor.spine_index != laid_spine_item.spine_index);
        self.neighbors.push(laid_spine_item);
    }

    fn illustration_locations<'a>(
        &'a self,
        item: &'a LaidSpineItem,
    ) -> impl Iterator<Item = IllustrationLocation> + 'a {
        item.pictures().iter().filter_map(|picture| {
            let image = item.tree.image(picture.image)?;
            if image.is_inline() {
                return None;
            }
            let start = if self.settings.vertical_writing {
                self.size.0 - picture.x - picture.width
            } else {
                picture.y
            };
            Some(IllustrationLocation {
                image: picture.image,
                path: image.path.clone(),
                counted: item.counts.count_before(image.offset),
                page: item.layout.page_of_picture(picture, &self.settings),
                scroll: start - item.layout.origin,
            })
        })
    }

    pub fn illustrations_in(&self, spine: usize) -> Vec<IllustrationLocation> {
        let layout;
        let item = match self.laid_spine_item_in(spine) {
            Some(item) => item,
            None => {
                layout = self.lay_out_with(spine, Vec::new());
                &layout
            }
        };
        self.illustration_locations(item).collect()
    }

    fn illustration(&self, spine: usize, image: u32) -> Option<IllustrationLocation> {
        self.illustration_locations(self.laid_spine_item_in(spine)?)
            .find(|location| location.image == image)
    }

    pub fn page_of_image(&self, image: u32) -> Option<usize> {
        Some(self.illustration(self.spine_index, image)?.page)
    }

    pub fn scroll_offset_of_image(&self, image: u32) -> Option<f32> {
        Some(self.illustration(self.spine_index, image)?.scroll)
    }

    pub fn show_image(&mut self, spine: usize, image: u32) -> bool {
        if spine != self.spine_index {
            self.lay_out_neighbor(spine);
        }
        let Some(location) = self.illustration(spine, image) else {
            return false;
        };
        if self.settings.continuous_mode {
            if spine != self.spine_index {
                self.enter_spine_item(spine);
            }
            self.scroll_to(location.scroll.max(0.0));
        } else {
            self.go_to_page(spine, Some(location.page));
        }
        true
    }

    pub fn image_bytes(&mut self, spine: usize, image: u32) -> Option<Vec<u8>> {
        let laid_spine_item = self
            .neighbors
            .iter()
            .find(|laid_spine_item| laid_spine_item.spine_index == spine)
            .unwrap_or(&self.laid_spine_item);
        self.engine
            .lock()
            .unwrap()
            .book
            .image_bytes(&laid_spine_item.tree, image)
    }

    pub fn decoded_image(
        &mut self,
        spine: usize,
        image: u32,
        grey: bool,
    ) -> Option<image::DynamicImage> {
        let laid_spine_item = self
            .neighbors
            .iter()
            .find(|laid_spine_item| laid_spine_item.spine_index == spine)
            .unwrap_or(&self.laid_spine_item);
        self.engine
            .lock()
            .unwrap()
            .book
            .decoded_image(&laid_spine_item.tree, image, grey)
    }

    pub fn blurred_image(&mut self, spine: usize, image: u32) -> Option<&image::RgbaImage> {
        let engine = self.engine.clone();
        let laid_spine_item = self
            .neighbors
            .iter_mut()
            .find(|laid_spine_item| laid_spine_item.spine_index == spine)
            .unwrap_or(&mut self.laid_spine_item);
        laid_spine_item.blurred_image(&mut engine.lock().unwrap().book, image)
    }

    pub fn lay_out_document(
        &mut self,
        spine_index: usize,
        name: &str,
        text: &str,
    ) -> LaidSpineItem {
        let mut engine = self.engine.lock().unwrap();
        let Engine { book, shaper } = &mut *engine;
        let spine = book
            .load_document(name, text, &mut shaper.fonts)
            .unwrap_or_default();
        let layout = lay_out(&spine.tree, shaper, &self.settings);
        let index = Index::new(&spine.tree, &layout, &self.settings, &mut shaper.fonts);
        LaidSpineItem::new(spine_index, spine, layout, index)
    }

    pub fn frame(&self) -> Frame {
        let mut spine_item_frames =
            self.visible_spine_items()
                .into_iter()
                .map(|(laid_spine_item, start)| {
                    self.spine_item_frame(laid_spine_item, &self.view_at(start), start)
                });
        let mut frame = spine_item_frames.next().unwrap();
        for spine_item_frame in spine_item_frames {
            frame.pages.extend(spine_item_frame.pages);
            frame.spine_items.extend(spine_item_frame.spine_items);
            frame.underlays.extend(spine_item_frame.underlays);
        }

        frame
    }

    fn display_list(
        &self,
        laid_spine_item: &LaidSpineItem,
        view: &View,
        page: usize,
        spine_item_start: f32,
    ) -> DisplayList {
        if self.settings.continuous_mode {
            let start = if self.settings.vertical_writing {
                view.pages[0].1
            } else {
                -view.top
            };
            return display::range(
                &laid_spine_item.tree,
                &laid_spine_item.layout,
                &self.settings,
                start + laid_spine_item.layout.origin,
                self.inner_block_size(),
                spine_item_start,
            );
        }

        display::page(
            &laid_spine_item.tree,
            &laid_spine_item.layout,
            &self.settings,
            page,
        )
    }

    pub fn frame_of(&self, laid_spine_item: &LaidSpineItem, view: &View) -> Frame {
        self.spine_item_frame(laid_spine_item, view, 0.0)
    }

    fn spine_item_frame(
        &self,
        laid_spine_item: &LaidSpineItem,
        view: &View,
        spine_item_start: f32,
    ) -> Frame {
        let vertical_writing = self.settings.vertical_writing;
        let (dx, dy) = if vertical_writing {
            (spine_item_start, 0.0)
        } else {
            (0.0, spine_item_start)
        };
        let pages = view
            .pages
            .iter()
            .map(|&(page, x)| {
                let mut list = self.display_list(laid_spine_item, view, page, spine_item_start);
                display::apply_furigana(
                    &mut list,
                    &laid_spine_item.tree,
                    self.settings.furigana_mode,
                    &laid_spine_item.revealed_readings,
                    self.settings.vertical_writing,
                );
                for item in &mut list.images {
                    item.is_blurred = laid_spine_item.is_blurred(item.image);
                    item.is_gaiji = laid_spine_item.tree.images[item.image as usize].is_gaiji;
                }

                for (range, color) in laid_spine_item
                    .marks
                    .values()
                    .flatten()
                    .filter_map(|mark| Some((&mark.range, mark.text_color?)))
                {
                    for glyph in list.glyphs.iter_mut().filter(|glyph| {
                        glyph.role != Role::Ruby && range.contains(&glyph.text.start)
                    }) {
                        glyph.color = color;
                    }
                }

                (list, x + dx)
            })
            .collect();
        let mut underlays = Vec::new();
        let rect_item = |rect: Rect, color| RectItem {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
            color,
            shape: Shape::Rect,
        };

        for mark in laid_spine_item.marks.values().flatten() {
            let rects = laid_spine_item.index.view_rects(view, mark.range.clone());

            if let Some(color) = mark.background {
                underlays.extend(rects.iter().map(|&rect| rect_item(rect, color)));
            }

            if let Some((color, width)) = mark.underline {
                underlays.extend(rects.iter().map(|rect| match vertical_writing {
                    true => RectItem {
                        x: rect.x + rect.width,
                        y: rect.y,
                        width,
                        height: rect.height,
                        color,
                        shape: Shape::Rect,
                    },
                    false => RectItem {
                        x: rect.x,
                        y: rect.y + rect.height,
                        width: rect.width,
                        height: width,
                        color,
                        shape: Shape::Rect,
                    },
                }));
            }
        }

        let origin = laid_spine_item.layout.origin;
        let [_, _, bottom, left] = self.settings.insets();
        let clip = self
            .settings
            .continuous_mode
            .then_some(match vertical_writing {
                true => Rect {
                    x: left,
                    y: 0.0,
                    width: self.size.0 - left - origin,
                    height: self.size.1,
                },
                false => Rect {
                    x: 0.0,
                    y: origin,
                    width: self.size.0,
                    height: self.size.1 - origin - bottom,
                },
            });

        Frame {
            background: self.background,
            pages,
            spine_items: vec![laid_spine_item.spine_index; view.pages.len()],
            underlays,
            top: view.top - dy,
            clip,
        }
    }
}
