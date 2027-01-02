use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, Weak};

use fontique::{
    Attributes, Blob, Collection, CollectionOptions, FontInfoOverride, FontStyle, FontWeight,
    QueryFamily, QueryStatus, SourceCache, SourceKind, Synthesis,
};
use rustc_hash::FxHashMap;
use skrifa::font::glyph::bitmap::Pixels;
use skrifa::{DrawMemory, Font, GlyphId, PathSink, ScalerFont, Tag};
use tiny_skia_path::PathBuilder;

use crate::platform::{
    self, ADJUSTED_ASCENT_FAMILIES, GOTHIC, MINCHO, MONOSPACE, PRIMARY_NAME_ID, SYSTEM_UI,
    cascade_families, postscript_family, system_fallback, system_font,
};

pub type FaceId = u8;
pub type FontBytes = Arc<dyn AsRef<[u8]> + Send + Sync>;

static SOURCES: LazyLock<SourceCache> = LazyLock::new(SourceCache::new_shared);
static SYSTEM_FONTS: LazyLock<Collection> =
    LazyLock::new(|| Collection::new(CollectionOptions::default()));
static MAPPED_FILES: LazyLock<Mutex<FxHashMap<String, Weak<memmap2::Mmap>>>> =
    LazyLock::new(Mutex::default);

struct Sink(PathBuilder);

impl PathSink for Sink {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0.quad_to(cx0, cy0, x, y);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.cubic_to(cx0, cy0, cx1, cy1, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

fn ideographic_bottom(data: &[u8], index: u32) -> Option<f32> {
    use skrifa::raw::TableProvider;
    let axis = skrifa::FontRef::from_index(data, index)
        .ok()?
        .base()
        .ok()?
        .horiz_axis()?
        .ok()?;
    let baseline_index = axis
        .base_tag_list()?
        .ok()?
        .baseline_tags()
        .iter()
        .position(|tag| tag.get() == Tag::new(b"ideo"))?;
    let scripts = axis.base_script_list().ok()?;
    let records = scripts.base_script_records();
    let record = records
        .iter()
        .find(|record| record.base_script_tag() == Tag::new(b"hani"))
        .or(records.first())?;
    let coord = record
        .base_script(scripts.offset_data())
        .ok()?
        .base_values()?
        .ok()?
        .base_coords()
        .get(baseline_index)
        .ok()?;
    Some(coord.coordinate() as f32)
}

fn is_hiragino(data: &[u8], index: u32) -> bool {
    skrifa::FontRef::from_index(data, index).is_ok_and(|font| {
        skrifa::MetadataProvider::localized_strings(&font, skrifa::string::StringId::FAMILY_NAME)
            .english_or_first()
            .is_some_and(|name| name.to_string().starts_with("Hiragino"))
    })
}

fn family_index(data: &[u8], family: &str) -> Option<u32> {
    (0..)
        .map_while(|index| skrifa::FontRef::from_index(data, index).ok())
        .position(|font| {
            skrifa::MetadataProvider::localized_strings(
                &font,
                skrifa::string::StringId::FAMILY_NAME,
            )
            .english_or_first()
            .is_some_and(|name| name.to_string().eq_ignore_ascii_case(family))
        })
        .map(|index| index as u32)
}

#[cfg(feature = "woff")]
fn decode_woff(bytes: &[u8]) -> Option<Blob<u8>> {
    let options = otf_fonts_woff::Options::new().max_size(64 * 1024 * 1024);
    let sfnt = otf_fonts_woff::decode_with(bytes, &options).ok()?;
    Some(Blob::new(Arc::new(sfnt)))
}

#[cfg(feature = "books")]
pub(crate) fn font_data(bytes: Vec<u8>) -> Option<Blob<u8>> {
    #[cfg(feature = "woff")]
    if otf_fonts_woff::format(&bytes).is_some() {
        return decode_woff(&bytes);
    }
    skrifa::FontRef::from_index(&bytes, 0).ok()?;
    Some(Blob::new(Arc::new(bytes)))
}

fn map_file(path: &str) -> Option<Blob<u8>> {
    let mut files = MAPPED_FILES.lock().unwrap();
    let file = match files.get(path).and_then(Weak::upgrade) {
        Some(file) => file,
        None => {
            let file =
                Arc::new(unsafe { memmap2::Mmap::map(&std::fs::File::open(path).ok()?).ok()? });
            files.insert(path.to_string(), Arc::downgrade(&file));
            file
        }
    };

    Some(Blob::new(file))
}

pub fn outline(face: &Face, id: u32) -> Option<tiny_skia_path::Path> {
    outline_with(face, id, PathBuilder::new())
}

fn outline_with(face: &Face, id: u32, builder: PathBuilder) -> Option<tiny_skia_path::Path> {
    let Some(outline) = face.scaler.outline(GlyphId::new(id)) else {
        return platform::outline(face, id);
    };

    let mut sink = Sink(builder);
    outline.draw(DrawMemory::Scratch, &mut sink).ok()?;

    sink.0.finish()
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub struct FontAxis {
    pub tag: [u8; 4],
    bits: u32,
}

impl FontAxis {
    pub fn value(&self) -> f32 {
        f32::from_bits(self.bits)
    }
}

pub struct Face {
    pub bytes: FontBytes,
    pub path: Option<Arc<Path>>,
    pub index: u32,
    pub font: Font,
    pub scaler: ScalerFont,
    pub upem: f32,
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
    pub x_height: f32,
    pub ideographic_bottom: f32,
    pub is_emboldened: bool,
    pub weight: Option<f32>,
    pub axes: Arc<[FontAxis]>,
    pub adjusts_ascent: bool,
    pub is_hiragino: bool,
    pub is_cjk: bool,
    pub postscript_name: Option<Box<str>>,
    #[cfg(target_vendor = "apple")]
    pub(crate) tracks_size: bool,
    primary_name: Box<str>,
}

impl Clone for Face {
    fn clone(&self) -> Face {
        Face {
            bytes: self.bytes.clone(),
            path: self.path.clone(),
            axes: self.axes.clone(),
            scaler: ScalerFont::unhinted(self.font.clone(), None),
            font: self.font.clone(),
            postscript_name: self.postscript_name.clone(),
            primary_name: self.primary_name.clone(),
            ..*self
        }
    }
}

impl Face {
    pub fn ascent_px(&self, px: f32) -> f32 {
        self.ascent * px
            + if self.adjusts_ascent {
                ((self.ascent - self.descent) * px * 0.15).round()
            } else {
                0.0
            }
    }

    fn uses_min_descent(&self, px: f32) -> bool {
        self.is_hiragino && -self.descent * px < MIN_DESCENT && self.line_gap * px >= MIN_DESCENT
    }

    pub fn height(&self, px: f32) -> f32 {
        let descent = -self.descent * px;
        self.ascent_px(px)
            + if self.uses_min_descent(px) {
                MIN_DESCENT
            } else {
                descent
            }
    }

    pub fn normal_line_height(&self, px: f32) -> f32 {
        let descent = -self.descent * px;
        let (descent, gap) = if self.uses_min_descent(px) {
            (MIN_DESCENT, self.line_gap * px - (MIN_DESCENT - descent))
        } else {
            (descent, self.line_gap * px)
        };

        self.ascent_px(px).round() + descent.round() + gap.round()
    }

    pub fn line_spacing(&self, px: f32) -> f32 {
        self.ascent_px(px).round() + (-self.descent * px).round() + (self.line_gap * px).round()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FaceRequest {
    weight: u16,
    italic: bool,
}

impl FaceRequest {
    fn regular(weight: u16) -> Self {
        Self {
            weight,
            italic: false,
        }
    }
}

type FallbackFaces = FxHashMap<(FaceId, FaceRequest, char, bool), Option<FaceId>>;
type RecentStack = (Arc<[Box<str>]>, FaceRequest, u16);

struct FontRevision(u64);

impl FontRevision {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl Clone for FontRevision {
    fn clone(&self) -> Self {
        Self::new()
    }
}

#[derive(Clone)]
pub struct Fonts {
    pub faces: Vec<Face>,
    revision: FontRevision,
    stacks: Vec<Vec<FaceId>>,
    stack_requests: Vec<FaceRequest>,
    stack_faces: FxHashMap<(u16, char, bool), FaceId>,
    face_cache: Box<[(u32, u16, FaceId); 512]>,
    fallbacks: FxHashMap<Box<str>, FallbackFaces>,
    bounds_em: FxHashMap<(FaceId, u32), Option<[f32; 4]>>,
    bounds: FxHashMap<(FaceId, u32), Option<tiny_skia_path::Rect>>,
    outline_builder: PathBuilder,
    stack_ids: FxHashMap<FaceRequest, FxHashMap<Vec<Box<str>>, u16>>,
    recent_stacks: [Option<RecentStack>; 4],
    recent_stack_cursor: usize,
    loaded_faces: FxHashMap<(String, FaceRequest, Option<String>), Option<FaceId>>,
    collection: Collection,
    sources: SourceCache,
    blobs: FxHashMap<u64, FontBytes>,
    paths: FxHashMap<u64, Arc<Path>>,
    pub(crate) instances: FxHashMap<u64, Vec<([u8; 4], f32)>>,
    #[cfg(any(feature = "books", feature = "popup"))]
    pub(crate) svg: crate::svg::SvgFonts,
    mincho: &'static str,
    gothic: &'static str,
    pub(crate) has_system_fonts: bool,
    registered: Vec<String>,
}

const MIN_DESCENT: f32 = 3.0;

impl Fonts {
    pub fn system() -> Fonts {
        Fonts {
            has_system_fonts: true,
            ..Fonts::from_collection(SYSTEM_FONTS.clone(), MINCHO, GOTHIC)
        }
    }

    pub fn from_files(paths: &[String], mincho: &'static str, gothic: &'static str) -> Fonts {
        let options = CollectionOptions {
            shared: false,
            system_fonts: false,
        };
        let mut fonts = Fonts::from_collection(Collection::new(options), mincho, gothic);

        for path in paths {
            fonts.add_file(path);
        }

        fonts
    }

    fn map_font(&mut self, path: &str) -> Option<Blob<u8>> {
        let blob = map_file(path)?;
        #[cfg(feature = "woff")]
        if otf_fonts_woff::format(blob.as_ref()).is_some() {
            return decode_woff(blob.as_ref());
        }
        self.paths.insert(blob.id(), Path::new(path).into());
        Some(blob)
    }

    pub fn add_file(&mut self, path: &str) {
        let Some(file) = self.map_font(path) else {
            return;
        };
        self.register_file(file);
    }

    pub fn add_font_data(&mut self, data: FontBytes) {
        self.register_file(Blob::new(data));
    }

    fn register_file(&mut self, file: Blob<u8>) {
        #[cfg(any(feature = "books", feature = "popup"))]
        self.svg.add(&file, None);
        let families = self.collection.register_fonts(file, None);
        for (id, _) in families {
            if let Some(name) = self.collection.family_name(id) {
                let name = name.to_lowercase();
                self.remember_family(name);
            }
        }
    }

    #[cfg(feature = "books")]
    pub(crate) fn local_family(&mut self, name: &str, weight: u16) -> Option<Box<str>> {
        let family = name.to_lowercase();
        self.load_face(&family, FaceRequest::regular(weight), None)?;
        Some(family.into())
    }

    #[cfg(feature = "books")]
    pub(crate) fn register_resource(&mut self, file: Blob<u8>) -> Option<Box<str>> {
        let family = format!("-embedded-{}", file.id());
        if self.collection.family_id(&family).is_none() {
            let info = FontInfoOverride {
                family_name: Some(&family),
                ..Default::default()
            };
            if self.collection.register_fonts(file, Some(info)).is_empty() {
                return None;
            }
        }
        Some(family.into())
    }

    pub fn add_font(&mut self, name: &str, path: &str) {
        self.add_font_instance(name, path, &[]);
    }

    pub fn add_font_instance(&mut self, name: &str, path: &str, axes: &[([u8; 4], f32)]) {
        let Some(file) = self.map_font(path) else {
            return;
        };
        if !axes.is_empty() {
            self.instances.insert(file.id(), axes.to_vec());
        }
        #[cfg(any(feature = "books", feature = "popup"))]
        self.svg.add(&file, Some(name));
        self.collection.register_fonts(
            file,
            Some(FontInfoOverride {
                family_name: Some(name),
                ..Default::default()
            }),
        );
        self.remember_family(name.to_lowercase());
    }

    fn from_collection(
        collection: Collection,
        mincho: &'static str,
        gothic: &'static str,
    ) -> Fonts {
        Fonts {
            faces: Vec::new(),
            revision: FontRevision::new(),
            stacks: Vec::new(),
            stack_requests: Vec::new(),
            stack_faces: FxHashMap::default(),
            face_cache: Box::new([(u32::MAX, 0, 0); 512]),
            fallbacks: FxHashMap::default(),
            bounds_em: FxHashMap::default(),
            bounds: FxHashMap::default(),
            outline_builder: PathBuilder::new(),
            stack_ids: FxHashMap::default(),
            recent_stacks: [None, None, None, None],
            recent_stack_cursor: 0,
            loaded_faces: FxHashMap::default(),
            collection,
            sources: SOURCES.clone(),
            blobs: FxHashMap::default(),
            paths: FxHashMap::default(),
            instances: FxHashMap::default(),
            mincho,
            gothic,
            has_system_fonts: false,
            registered: Vec::new(),
            #[cfg(any(feature = "books", feature = "popup"))]
            svg: Default::default(),
        }
    }

    pub fn mincho(&self) -> &'static str {
        self.mincho
    }

    pub fn gothic(&self) -> &'static str {
        self.gothic
    }

    fn remember_family(&mut self, name: String) {
        self.loaded_faces
            .retain(|(family, _, _), _| *family != name);
        self.invalidate_stacks();
        if !self.registered.contains(&name) {
            self.registered.push(name);
        }
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision.0
    }

    fn invalidate_stacks(&mut self) {
        self.stack_ids.clear();
        self.recent_stacks = [None, None, None, None];
        self.fallbacks.clear();
        self.revision = FontRevision::new();
    }

    fn registered_face(
        &mut self,
        ch: char,
        is_emoji: bool,
        request: FaceRequest,
    ) -> Option<FaceId> {
        (0..self.registered.len()).find_map(|k| {
            let family = self.registered[k].clone();
            let face = self.load_face(&family, request, None)?;
            self.suits(face, ch, is_emoji).then_some(face)
        })
    }

    fn load_face(
        &mut self,
        family: &str,
        request: FaceRequest,
        postscript_name: Option<String>,
    ) -> Option<FaceId> {
        let key = (family.to_string(), request, postscript_name.clone());
        if let Some(face) = self.loaded_faces.get(&key) {
            return *face;
        }

        let face = self.resolve_face(family, request, postscript_name);
        self.loaded_faces.insert(key, face);
        face
    }

    fn resolve_face(
        &mut self,
        family: &str,
        request: FaceRequest,
        mut postscript_name: Option<String>,
    ) -> Option<FaceId> {
        let weight = request.weight;
        let mut found = self.matched_font(family, request);
        if request.italic {
            if found.is_none()
                && self.has_system_fonts
                && self.collection.family_id(family).is_none()
                && let Some(name) = postscript_family(family)
            {
                found = self.matched_font(&name, request);
            }
            return match found {
                Some((blob, index, synthesis)) => {
                    self.add_face(blob, index, family, weight, None, synthesis)
                }
                None => self.load_face(family, FaceRequest::regular(weight), postscript_name),
            };
        }
        if found.is_none()
            && self.has_system_fonts
            && let Some((path, regular_name)) = system_font(family)
        {
            let file = self.map_font(&path)?;
            found = family_index(file.as_ref(), family)
                .map(|index| (file, index, Synthesis::default()));
            postscript_name = postscript_name.or(Some(regular_name));
        }

        if let Some(font_name) = found.is_none().then(|| postscript_family(family)).flatten() {
            let info = self.collection.family_by_name(&font_name);
            let postscript_match = info.iter().flat_map(|info| info.fonts()).find_map(|font| {
                let blob = font.load(Some(&mut self.sources))?;
                if let SourceKind::Path(path) = font.source().kind() {
                    self.paths.insert(blob.id(), path.clone());
                }
                let font_ref = skrifa::FontRef::from_index(blob.as_ref(), font.index()).ok()?;
                let name = skrifa::MetadataProvider::localized_strings(
                    &font_ref,
                    skrifa::string::StringId::POSTSCRIPT_NAME,
                )
                .english_or_first()?
                .to_string();
                name.eq_ignore_ascii_case(family)
                    .then(|| (blob, font.index(), font.weight().value()))
            });

            match postscript_match {
                Some((_, _, face_weight)) if weight >= 600 && face_weight < 600.0 => {
                    return self.load_face(&font_name.to_lowercase(), request, postscript_name);
                }
                Some((blob, index, _)) => found = Some((blob, index, Synthesis::default())),
                None => {}
            }
        }

        let (blob, index, synthesis) = found?;
        self.add_face(blob, index, family, weight, postscript_name, synthesis)
    }

    fn matched_font(
        &mut self,
        family: &str,
        request: FaceRequest,
    ) -> Option<(Blob<u8>, u32, Synthesis)> {
        let mut query = self.collection.query(&mut self.sources);
        query.set_families([QueryFamily::Named(family)]);
        query.set_attributes(Attributes {
            weight: FontWeight::new(request.weight as f32),
            style: if request.italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
            ..Default::default()
        });

        let mut found = None;
        query.matches_with(|font| {
            found = Some((font.blob.clone(), font.index, font.family, font.synthesis));
            QueryStatus::Stop
        });
        drop(query);

        let (blob, index, (family, position), synthesis) = found?;
        let info = self.collection.family(family)?;
        let font = info.fonts().get(position)?;
        if request.italic
            && !font.has_italic_axis()
            && !font.has_slant_axis()
            && (font.style() == FontStyle::Normal || info.fonts().len() == 1)
        {
            return None;
        }
        if let SourceKind::Path(path) = font.source().kind() {
            self.paths.insert(blob.id(), path.clone());
        }
        Some((blob, index, synthesis))
    }

    fn add_face(
        &mut self,
        blob: Blob<u8>,
        index: u32,
        family: &str,
        weight: u16,
        postscript_name: Option<String>,
        synthesis: Synthesis,
    ) -> Option<FaceId> {
        let id = FaceId::try_from(self.faces.len()).ok()?;
        let bytes = self
            .blobs
            .entry(blob.id())
            .or_insert_with(|| Arc::new(blob.clone()))
            .clone();
        #[cfg(target_vendor = "apple")]
        let (index, tracks_size) = if self.has_system_fonts {
            platform::static_tracking((*bytes).as_ref(), index, postscript_name.as_deref(), weight)
        } else {
            (index, false)
        };
        let font = Font::new(bytes.clone(), index)?;

        let settings = self
            .instances
            .get(&blob.id())
            .map_or(&[][..], Vec::as_slice);
        let axes: Arc<[FontAxis]> = font
            .axes()
            .iter()
            .filter_map(|axis| {
                let tag = axis.tag().into_bytes();
                let value = settings
                    .iter()
                    .find(|(key, value)| *key == tag && value.is_finite())
                    .map(|(_, value)| *value)
                    .or_else(|| (tag == *b"wght").then_some(weight as f32))
                    .or_else(|| {
                        synthesis.variation_settings().find_map(|(axis, value)| {
                            (matches!(&tag, b"ital" | b"slnt") && axis.to_bytes() == tag)
                                .then_some(value)
                        })
                    })?;
                let value = value.clamp(axis.min_value(), axis.max_value());
                Some(FontAxis {
                    tag,
                    bits: value.to_bits(),
                })
            })
            .collect();
        let variable_weight = axes
            .iter()
            .find(|axis| axis.tag == *b"wght")
            .map(FontAxis::value);
        let face_weight =
            variable_weight.unwrap_or_else(|| font.default_attributes().weight.value());
        let font = if axes.is_empty() {
            font
        } else {
            font.instance_builder()
                .variations(axes.iter().map(|axis| (Tag::new(&axis.tag), axis.value())))
                .build()
        };

        let metrics = font.metrics();
        let upem = metrics.units_per_em as f32;
        let line = metrics.hhea_line?;

        let adjusts_ascent = self.has_system_fonts && ADJUSTED_ASCENT_FAMILIES.contains(&family);
        let ascent = line.ascender.to_f32() / upem;
        let descent = line.descender.to_f32() / upem;
        let line_gap = line.line_gap.to_f32() / upem;
        let ideographic_bottom = ideographic_bottom((*bytes).as_ref(), index)
            .map_or(-0.12, |ideographic_bottom| ideographic_bottom / upem);
        let is_hiragino = is_hiragino((*bytes).as_ref(), index);
        let is_cjk = font.charmap().map_unicode('あ').is_some();
        let primary_name = font
            .names()
            .get(PRIMARY_NAME_ID)
            .and_then(|name| name.english_or_first())
            .map(|name| name.name().to_string())
            .unwrap_or_default()
            .into_boxed_str();

        self.faces.push(Face {
            path: self.paths.get(&blob.id()).cloned(),
            bytes,
            index,
            scaler: ScalerFont::unhinted(font.clone(), None),
            upem,
            ascent,
            descent,
            line_gap,
            x_height: metrics
                .x_height
                .map_or(0.0, |x_height| x_height.to_f32() / upem),
            ideographic_bottom,
            is_emboldened: weight >= 600 && face_weight < 600.0,
            weight: variable_weight,
            #[cfg(target_vendor = "apple")]
            tracks_size,
            axes,
            adjusts_ascent,
            is_hiragino,
            is_cjk,
            postscript_name: postscript_name.map(Into::into),
            primary_name,
            font,
        });

        Some(id)
    }

    pub(crate) fn stack_for(&mut self, style: &crate::style::Style) -> u16 {
        self.stack_id_arc(&style.family, style.weight, style.italic)
    }

    pub(crate) fn stack_id_arc(
        &mut self,
        family: &Arc<[Box<str>]>,
        weight: u16,
        italic: bool,
    ) -> u16 {
        let request = FaceRequest { weight, italic };
        for slot in &self.recent_stacks {
            if let Some((cached_family, cached_request, stack)) = slot
                && *cached_request == request
                && Arc::ptr_eq(cached_family, family)
            {
                return *stack;
            }
        }

        let stack = self.request_stack(family, request);
        let slot = self.recent_stack_cursor;
        self.recent_stack_cursor = (slot + 1) & 3;
        self.recent_stacks[slot] = Some((Arc::clone(family), request, stack));
        stack
    }

    pub fn stack_id(&mut self, family: &[Box<str>], weight: u16) -> u16 {
        self.request_stack(family, FaceRequest::regular(weight))
    }

    fn request_stack(&mut self, family: &[Box<str>], request: FaceRequest) -> u16 {
        let weight = request.weight;
        if let Some(&stack) = self.stack_ids.get(&request).and_then(|ids| ids.get(family)) {
            return stack;
        }

        let mut names: Vec<String> = Vec::new();
        for name in family {
            match &**name {
                "serif" | "-webkit-standard" => names.push(self.mincho.to_string()),
                "sans-serif" => names.push(self.gothic.to_string()),
                "system-ui" | "-apple-system" => {
                    names.extend([SYSTEM_UI.to_string(), self.gothic.to_string()])
                }
                "monospace" => names.push(MONOSPACE.to_string()),
                other => names.push(other.to_string()),
            }
        }
        let mut faces = Vec::new();
        for name in names {
            if let Some(face) = self.load_face(&name, request, None)
                && !faces.contains(&face)
            {
                faces.push(face);
            }
        }
        if faces.is_empty() {
            let mincho = self.mincho;
            faces.extend(self.load_face(mincho, request, None));
        }

        if faces.is_empty()
            && self.has_system_fonts
            && let Some((family, postscript_name)) = system_fallback(self.mincho, weight, "A", None)
        {
            faces.extend(self.load_face(&family.to_lowercase(), request, postscript_name));
        }
        if faces.is_empty() && !self.faces.is_empty() {
            faces.push(0);
        }

        self.stacks.push(faces);
        self.stack_requests.push(request);
        let stack = self.stacks.len() as u16 - 1;

        self.stack_ids
            .entry(request)
            .or_default()
            .insert(family.to_vec(), stack);

        stack
    }

    pub fn glyph_bounds_em(&mut self, face: FaceId, id: u32) -> Option<[f32; 4]> {
        if let Some(&bounds) = self.bounds_em.get(&(face, id)) {
            return bounds;
        }

        let upem = self.faces[face as usize].upem;
        let bounds = self.outline_bounds(face, id).map(|bounds| {
            [bounds.left(), bounds.top(), bounds.right(), bounds.bottom()].map(|side| side / upem)
        });
        self.bounds_em.insert((face, id), bounds);
        bounds
    }

    pub fn glyph_bounds(&mut self, face: FaceId, id: u32) -> Option<tiny_skia_path::Rect> {
        if let Some(&bounds) = self.bounds.get(&(face, id)) {
            return bounds;
        }

        let bounds = self.outline_bounds(face, id);
        self.bounds.insert((face, id), bounds);
        bounds
    }

    fn outline_bounds(&mut self, face: FaceId, id: u32) -> Option<tiny_skia_path::Rect> {
        let builder = std::mem::take(&mut self.outline_builder);
        let path = outline_with(&self.faces[face as usize], id, builder)?;
        let bounds = path.compute_tight_bounds();
        self.outline_builder = path.clear();
        bounds
    }

    pub fn primary_face(&self, stack: u16) -> FaceId {
        self.stacks[stack as usize][0]
    }

    pub fn covers(&self, face: FaceId, ch: char) -> bool {
        self.faces[face as usize]
            .font
            .charmap()
            .map_unicode(ch)
            .is_some()
    }

    pub fn has_color_bitmap(&self, face: FaceId, id: u32, px: f32) -> bool {
        let bitmap = self.faces[face as usize]
            .font
            .bitmap_strikes()
            .select_bitmap(GlyphId::new(id), Some(px));
        bitmap.is_some_and(|bitmap| !matches!(bitmap.pixels(), Pixels::Mask(_)))
    }

    fn suits(&self, face: FaceId, ch: char, is_emoji: bool) -> bool {
        let font = &self.faces[face as usize].font;
        self.covers(face, ch)
            && (!is_emoji || !font.bitmap_strikes().is_empty() || !font.color_glyphs().is_empty())
    }

    pub fn face_for(
        &mut self,
        stack: u16,
        ch: char,
        is_emoji: bool,
        locale: Option<&str>,
    ) -> FaceId {
        let slot = (ch as usize) & 511;
        if !is_emoji {
            let entry = self.face_cache[slot];
            if entry.0 == ch as u32 && entry.1 == stack {
                return entry.2;
            }
        }

        let key = (stack, ch, is_emoji);
        if let Some(&face) = self.stack_faces.get(&key) {
            if !is_emoji {
                self.face_cache[slot] = (ch as u32, stack, face);
            }
            return face;
        }

        let faces = &self.stacks[stack as usize];
        if let Some(face) = faces
            .iter()
            .copied()
            .find(|&face| self.suits(face, ch, is_emoji))
        {
            self.stack_faces.insert(key, face);
            if !is_emoji {
                self.face_cache[slot] = (ch as u32, stack, face);
            }
            return face;
        }

        let first = faces[0];
        if keeps_first_face(ch) {
            return first;
        }

        let request = self.stack_requests[stack as usize];
        let fallback_key = (first, request, ch, is_emoji);
        let locale_key = locale.unwrap_or_default();
        let found = match self
            .fallbacks
            .get(locale_key)
            .and_then(|faces| faces.get(&fallback_key))
        {
            Some(&found) => found,
            None => {
                let found = self.fallback_face(first, request, ch, is_emoji, locale);
                self.fallbacks
                    .entry(locale_key.into())
                    .or_default()
                    .insert(fallback_key, found);
                found
            }
        };

        match found {
            Some(face) => face,
            None if is_emoji => self.face_for(stack, ch, false, locale),
            None => platform::fallback_character(ch)
                .map(|base| self.face_for(stack, base, false, locale))
                .unwrap_or(first),
        }
    }

    fn fallback_face(
        &mut self,
        first: FaceId,
        request: FaceRequest,
        ch: char,
        is_emoji: bool,
        locale: Option<&str>,
    ) -> Option<FaceId> {
        let primary_name = self.faces[first as usize].primary_name.clone();
        let mut text_bytes = [0u8; 8];
        let text = if is_emoji {
            let len = ch.encode_utf8(&mut text_bytes).len();
            let end = len + '\u{fe0f}'.encode_utf8(&mut text_bytes[len..]).len();
            std::str::from_utf8(&text_bytes[..end]).unwrap()
        } else {
            ch.encode_utf8(&mut text_bytes)
        };
        let system = self
            .has_system_fonts
            .then(|| system_fallback(&primary_name, request.weight, text, locale))
            .flatten();
        let mut cascade = None;
        let regular = request.italic.then(|| FaceRequest::regular(request.weight));
        for request in std::iter::once(request).chain(regular) {
            if let Some((family, name)) = &system
                && let Some(face) = self.load_face(&family.to_lowercase(), request, name.clone())
                && self.suits(face, ch, is_emoji)
            {
                return Some(face);
            }
            if self.has_system_fonts {
                let families =
                    cascade.get_or_insert_with(|| cascade_families(&primary_name, ch, locale));
                for family in families.iter() {
                    if let Some(face) = self.load_face(&family.to_lowercase(), request, None)
                        && self.suits(face, ch, is_emoji)
                    {
                        return Some(face);
                    }
                }
            }
            if let Some(face) = self.registered_face(ch, is_emoji, request) {
                return Some(face);
            }
        }
        None
    }
}

fn keeps_first_face(ch: char) -> bool {
    let format_or_private_use = matches!(
        ch,
        '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}'
            | '\u{E000}'..='\u{F8FE}' | '\u{F0000}'..='\u{10FFFF}'
    );

    ch.is_control() || (ch.is_whitespace() && ch != ' ') || format_or_private_use
}
