use std::sync::{Arc, LazyLock, Mutex, Weak};

use fontique::{
    Attributes, Blob, Collection, CollectionOptions, FontInfoOverride, FontWeight, QueryFamily,
    QueryStatus, SourceCache,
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

fn map_file(path: &str) -> Blob<u8> {
    let mut files = MAPPED_FILES.lock().unwrap();
    let file = files.get(path).and_then(Weak::upgrade).unwrap_or_else(|| {
        let file =
            Arc::new(unsafe { memmap2::Mmap::map(&std::fs::File::open(path).unwrap()) }.unwrap());
        files.insert(path.to_string(), Arc::downgrade(&file));
        file
    });

    Blob::new(file)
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

pub struct Face {
    pub bytes: FontBytes,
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
    pub adjusts_ascent: bool,
    pub is_hiragino: bool,
    pub is_cjk: bool,
    pub postscript_name: Option<Box<str>>,
    primary_name: Box<str>,
}

impl Clone for Face {
    fn clone(&self) -> Face {
        Face {
            bytes: self.bytes.clone(),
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

type FallbackFaces = FxHashMap<(FaceId, u16, char, bool), Option<FaceId>>;
type RecentStack = (Arc<[Box<str>]>, u16, u16);

#[derive(Clone)]
pub struct Fonts {
    pub faces: Vec<Face>,
    pub version: u32,
    stacks: Vec<Vec<FaceId>>,
    stack_weights: Vec<u16>,
    stack_faces: FxHashMap<(u16, char, bool), FaceId>,
    face_cache: Box<[(u32, u16, FaceId); 512]>,
    fallbacks: FxHashMap<Box<str>, FallbackFaces>,
    bounds_em: FxHashMap<(FaceId, u32), Option<[f32; 4]>>,
    bounds: FxHashMap<(FaceId, u32), Option<tiny_skia_path::Rect>>,
    outline_builder: PathBuilder,
    stack_ids: FxHashMap<u16, FxHashMap<Vec<Box<str>>, u16>>,
    recent_stacks: [Option<RecentStack>; 4],
    recent_stack_cursor: usize,
    loaded_faces: FxHashMap<(String, u16, Option<String>), Option<FaceId>>,
    aliases: FxHashMap<Box<str>, Vec<Box<str>>>,
    collection: Collection,
    sources: SourceCache,
    blobs: FxHashMap<u64, FontBytes>,
    mincho: &'static str,
    gothic: &'static str,
    has_system_fonts: bool,
    registered: Vec<String>,
    added_files: Vec<(String, Option<String>)>,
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

    pub fn add_file(&mut self, path: &str) {
        self.added_files.push((path.to_string(), None));
        let families = self.collection.register_fonts(map_file(path), None);
        for (id, _) in families {
            if let Some(name) = self.collection.family_name(id) {
                let name = name.to_lowercase();
                self.remember_family(name);
            }
        }
    }

    pub fn add_font(&mut self, name: &str, path: &str) {
        self.added_files
            .push((path.to_string(), Some(name.to_string())));
        self.collection.register_fonts(
            map_file(path),
            Some(FontInfoOverride {
                family_name: Some(name),
                ..Default::default()
            }),
        );
        self.remember_family(name.to_lowercase());

        self.loaded_faces
            .retain(|(family, _, _), _| *family != name.to_lowercase());
        self.stack_ids.clear();
        self.recent_stacks = [None, None, None, None];
        self.version += 1;
    }

    fn from_collection(
        collection: Collection,
        mincho: &'static str,
        gothic: &'static str,
    ) -> Fonts {
        Fonts {
            faces: Vec::new(),
            version: 0,
            stacks: Vec::new(),
            stack_weights: Vec::new(),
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
            aliases: FxHashMap::default(),
            collection,
            sources: SOURCES.clone(),
            blobs: FxHashMap::default(),
            mincho,
            gothic,
            has_system_fonts: false,
            registered: Vec::new(),
            added_files: Vec::new(),
        }
    }

    pub fn added_files(&self) -> &[(String, Option<String>)] {
        &self.added_files
    }

    pub fn mincho(&self) -> &'static str {
        self.mincho
    }

    pub fn gothic(&self) -> &'static str {
        self.gothic
    }

    fn remember_family(&mut self, name: String) {
        if !self.registered.contains(&name) {
            self.registered.push(name);
        }
    }

    fn registered_face(&mut self, ch: char, is_emoji: bool, weight: u16) -> Option<FaceId> {
        (0..self.registered.len()).find_map(|k| {
            let family = self.registered[k].clone();
            let face = self.load_face(&family, weight, None)?;
            self.suits(face, ch, is_emoji).then_some(face)
        })
    }

    pub fn add_alias(&mut self, family: &str, locals: &[Box<str>]) {
        self.aliases
            .entry(family.into())
            .or_insert_with(|| locals.to_vec());
        self.recent_stacks = [None, None, None, None];
    }

    fn load_face(
        &mut self,
        family: &str,
        weight: u16,
        mut postscript_name: Option<String>,
    ) -> Option<FaceId> {
        let key = (family.to_string(), weight, postscript_name.clone());
        if let Some(face) = self.loaded_faces.get(&key) {
            return *face;
        }

        let mut found = self.matched_font(family, weight);
        if found.is_none()
            && self.has_system_fonts
            && let Some((path, regular_name)) = system_font(family)
        {
            let file = map_file(&path);
            found = family_index(file.as_ref(), family).map(|index| (file, index));
            postscript_name = postscript_name.or(Some(regular_name));
        }

        if let Some(font_name) = found.is_none().then(|| postscript_family(family)).flatten() {
            let info = self.collection.family_by_name(&font_name);
            let postscript_match = info.iter().flat_map(|info| info.fonts()).find_map(|font| {
                let blob = font.load(Some(&mut self.sources))?;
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
                    let face = self.load_face(&font_name.to_lowercase(), weight, postscript_name);
                    self.loaded_faces.insert(key, face);
                    return face;
                }
                Some((blob, index, _)) => found = Some((blob, index)),
                None => {}
            }
        }

        let face = found
            .and_then(|(blob, index)| self.add_face(blob, index, family, weight, postscript_name));
        self.loaded_faces.insert(key, face);

        face
    }

    fn matched_font(&mut self, family: &str, weight: u16) -> Option<(Blob<u8>, u32)> {
        let mut query = self.collection.query(&mut self.sources);
        query.set_families([QueryFamily::Named(family)]);
        query.set_attributes(Attributes {
            weight: FontWeight::new(weight as f32),
            ..Default::default()
        });

        let mut found = None;
        query.matches_with(|font| {
            found = Some((font.blob.clone(), font.index));
            QueryStatus::Stop
        });
        drop(query);

        found
    }

    fn add_face(
        &mut self,
        blob: Blob<u8>,
        index: u32,
        family: &str,
        weight: u16,
        postscript_name: Option<String>,
    ) -> Option<FaceId> {
        let bytes = self
            .blobs
            .entry(blob.id())
            .or_insert_with(|| Arc::new(blob.clone()))
            .clone();
        let font = Font::new(bytes.clone(), index)?;

        let variable_weight = font
            .axes()
            .get_by_tag(Tag::new(b"wght"))
            .map(|axis| (weight as f32).clamp(axis.min_value(), axis.max_value()));
        let (font, face_weight) = match variable_weight {
            Some(face_weight) => (
                font.instance_builder()
                    .variations([("wght", face_weight)])
                    .build(),
                face_weight,
            ),
            None => {
                let face_weight = font.default_attributes().weight.value();
                (font, face_weight)
            }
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
            adjusts_ascent,
            is_hiragino,
            is_cjk,
            postscript_name: postscript_name.map(Into::into),
            primary_name,
            font,
        });

        Some(self.faces.len() as FaceId - 1)
    }

    pub(crate) fn stack_id_arc(&mut self, family: &Arc<[Box<str>]>, weight: u16) -> u16 {
        for slot in &self.recent_stacks {
            if let Some((cached_family, cached_weight, stack)) = slot
                && *cached_weight == weight
                && Arc::ptr_eq(cached_family, family)
            {
                return *stack;
            }
        }

        let stack = self.stack_id(family, weight);
        let slot = self.recent_stack_cursor;
        self.recent_stack_cursor = (slot + 1) & 3;
        self.recent_stacks[slot] = Some((Arc::clone(family), weight, stack));
        stack
    }

    pub fn stack_id(&mut self, family: &[Box<str>], weight: u16) -> u16 {
        if let Some(&stack) = self.stack_ids.get(&weight).and_then(|ids| ids.get(family)) {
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
                other => match self.aliases.get(other) {
                    Some(locals) => names.extend(locals.iter().map(|local| local.to_lowercase())),
                    None => names.push(other.to_string()),
                },
            }
        }
        let mut faces = Vec::new();
        for name in names {
            if let Some(face) = self.load_face(&name, weight, None)
                && !faces.contains(&face)
            {
                faces.push(face);
            }
        }
        if faces.is_empty() {
            let mincho = self.mincho;
            faces.extend(self.load_face(mincho, weight, None));
        }

        self.stacks.push(faces);
        self.stack_weights.push(weight);
        let stack = self.stacks.len() as u16 - 1;

        self.stack_ids
            .entry(weight)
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

        let weight = self.stack_weights[stack as usize];
        let fallback_key = (first, weight, ch, is_emoji);
        let locale_key = locale.unwrap_or_default();
        let found = match self
            .fallbacks
            .get(locale_key)
            .and_then(|faces| faces.get(&fallback_key))
        {
            Some(&found) => found,
            None => {
                let primary_name = self.faces[first as usize].primary_name.clone();
                let mut text_bytes = [0u8; 8];
                let text = if is_emoji {
                    let len = ch.encode_utf8(&mut text_bytes).len();
                    let end = len + '\u{fe0f}'.encode_utf8(&mut text_bytes[len..]).len();
                    std::str::from_utf8(&text_bytes[..end]).unwrap()
                } else {
                    ch.encode_utf8(&mut text_bytes)
                };
                let found = system_fallback(&primary_name, weight, text, locale).and_then(
                    |(family, postscript_name)| {
                        self.load_face(&family.to_lowercase(), weight, postscript_name)
                    },
                );
                let found = found
                    .filter(|&face| self.suits(face, ch, is_emoji))
                    .or_else(|| {
                        cascade_families(&primary_name, ch, locale)
                            .iter()
                            .find_map(|family| {
                                let face = self.load_face(&family.to_lowercase(), weight, None)?;
                                self.suits(face, ch, is_emoji).then_some(face)
                            })
                    });
                let found = match self.has_system_fonts {
                    true => found,
                    false => found.or_else(|| self.registered_face(ch, is_emoji, weight)),
                };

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
            None => first,
        }
    }
}

fn keeps_first_face(ch: char) -> bool {
    let format_or_private_use = matches!(
        ch,
        '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}'
            | '\u{E000}'..='\u{F8FE}' | '\u{F0000}'..='\u{10FFFF}'
    );

    ch.is_control() || ch.is_whitespace() || format_or_private_use
}
