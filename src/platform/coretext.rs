use std::ffi::c_void;
use std::ptr::{NonNull, null, null_mut};
use std::sync::{Arc, LazyLock, Mutex};

use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFLocale, CFMutableAttributedString, CFNumber, CFRange,
    CFRetained, CFString, CFType, CFURL, CGPoint as CTPoint, CGSize as CTSize,
};
use objc2_core_text::{
    CTFont, CTFontDescriptor, CTFontOrientation, CTGlyphInfo, CTLine, CTRun, CTTypesetter,
    kCTFontAttributeName, kCTFontFeatureSettingsAttribute, kCTFontOpenTypeFeatureTag,
    kCTFontOpenTypeFeatureValue, kCTFontOpticalSizeAttribute, kCTFontURLAttribute,
    kCTGlyphInfoAttributeName, kCTKernAttributeName, kCTLanguageAttributeName,
    kCTTypesetterOptionForcedEmbeddingLevel, kCTVerticalFormsAttributeName,
};
use rustc_hash::{FxHashMap, FxHashSet};
use skrifa::raw::TableProvider;
use skrifa::raw::tables::gpos::{PairPos, PositionLookup};
use skrifa::raw::tables::kern::SubtableKind;
use skrifa::string::StringId;
use skrifa::{FontRef, Tag};
use tiny_skia_path::PathBuilder;

use super::{ShapedGlyph, TextRun};
use crate::css::types::FontVariantNumeric;
use crate::font::{Face, FaceId, FontBytes, Fonts};
use crate::paint::{GlyphKey, GlyphRaster, Mask};
use crate::shape::is_western;

type CFTypeRef = *const c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[repr(C)]
struct CGPathElement {
    kind: i32,
    points: *const CGPoint,
}

#[repr(C)]
struct CGAffineTransform {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    tx: f64,
    ty: f64,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFAllocatorNull: CFTypeRef;
    fn CFDataCreateWithBytesNoCopy(
        allocator: CFTypeRef,
        bytes: *const u8,
        length: isize,
        deallocator: CFTypeRef,
    ) -> CFTypeRef;
    fn CFArrayGetCount(array: CFTypeRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> CFTypeRef;
    fn CFNumberCreate(allocator: CFTypeRef, kind: isize, value: *const u32) -> CFTypeRef;
    fn CFNumberGetValue(number: CFTypeRef, kind: isize, value: *mut u32) -> u8;
    fn CFDictionaryGetValue(dictionary: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
    fn CFRetain(object: CFTypeRef) -> CFTypeRef;
    fn CFRelease(object: CFTypeRef);
}

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    fn CTFontManagerCreateFontDescriptorsFromData(data: CFTypeRef) -> CFTypeRef;
    fn CTFontCreateWithFontDescriptor(
        descriptor: CFTypeRef,
        size: f64,
        matrix: *const CGAffineTransform,
    ) -> CFTypeRef;
    fn CTFontCreatePathForGlyph(
        font: CFTypeRef,
        glyph: u16,
        matrix: *const CGAffineTransform,
    ) -> CFTypeRef;
    fn CTFontDescriptorCreateWithNameAndSize(name: CFTypeRef, size: f64) -> CFTypeRef;
    fn CTFontDescriptorCreateCopyWithAttributes(
        original: CFTypeRef,
        attributes: CFTypeRef,
    ) -> CFTypeRef;
    fn CTFontDescriptorCreateCopyWithVariation(
        original: CFTypeRef,
        identifier: CFTypeRef,
        value: f64,
    ) -> CFTypeRef;
    fn CTFontGetBoundingRectsForGlyphs(
        font: CFTypeRef,
        orientation: u32,
        glyphs: *const u16,
        rects: *mut CGRect,
        count: isize,
    ) -> CGRect;
    fn CTFontDrawGlyphs(
        font: CFTypeRef,
        glyphs: *const u16,
        positions: *const CGPoint,
        count: usize,
        context: CFTypeRef,
    );
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGColorSpaceSRGB: CFTypeRef;
    fn CGColorSpaceCreateDeviceRGB() -> CFTypeRef;
    fn CGColorSpaceCreateWithName(name: CFTypeRef) -> CFTypeRef;
    fn CGPathApply(
        path: CFTypeRef,
        info: *mut c_void,
        function: unsafe extern "C" fn(*mut c_void, *const CGPathElement),
    );
    fn CGImageGetWidth(image: CFTypeRef) -> usize;
    fn CGImageGetHeight(image: CFTypeRef) -> usize;
    fn CGContextDrawImage(context: CFTypeRef, rect: CGRect, image: CFTypeRef);
    fn CGColorSpaceRelease(space: CFTypeRef);
    fn CGBitmapContextCreate(
        data: *mut u8,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: CFTypeRef,
        bitmap_info: u32,
    ) -> CFTypeRef;
    fn CGContextRelease(context: CFTypeRef);
    fn CGContextSaveGState(context: CFTypeRef);
    fn CGContextRestoreGState(context: CFTypeRef);
    fn CGContextSetRGBFillColor(context: CFTypeRef, red: f64, green: f64, blue: f64, alpha: f64);
    fn CGContextConcatCTM(context: CFTypeRef, transform: CGAffineTransform);
    fn CGContextSetAllowsFontSmoothing(context: CFTypeRef, on: bool);
    fn CGContextSetShouldSmoothFonts(context: CFTypeRef, on: bool);
    fn CGContextSetAllowsFontSubpixelPositioning(context: CFTypeRef, on: bool);
    fn CGContextSetShouldSubpixelPositionFonts(context: CFTypeRef, on: bool);
    fn CGContextSetAllowsFontSubpixelQuantization(context: CFTypeRef, on: bool);
    fn CGContextSetShouldSubpixelQuantizeFonts(context: CFTypeRef, on: bool);
}

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    fn CGImageSourceCreateWithData(data: CFTypeRef, options: CFTypeRef) -> CFTypeRef;
    static kCGImagePropertyPixelWidth: CFTypeRef;
    static kCGImagePropertyPixelHeight: CFTypeRef;
    fn CGImageSourceCreateImageAtIndex(
        source: CFTypeRef,
        index: usize,
        options: CFTypeRef,
    ) -> CFTypeRef;
    fn CGImageSourceCopyPropertiesAtIndex(
        source: CFTypeRef,
        index: usize,
        options: CFTypeRef,
    ) -> CFTypeRef;
}

const BGRX: u32 = 0x2006;
const RGBA: u32 = 1;

pub fn decode_image(bytes: &[u8]) -> Option<image::RgbaImage> {
    unsafe {
        let data = CFDataCreateWithBytesNoCopy(
            null(),
            bytes.as_ptr(),
            bytes.len() as isize,
            kCFAllocatorNull,
        );
        let source = CGImageSourceCreateWithData(data, null());
        let image = if source.is_null() {
            null()
        } else {
            CGImageSourceCreateImageAtIndex(source, 0, null())
        };

        let mut pixels = Vec::new();
        let (width, height) = if image.is_null() {
            (0, 0)
        } else {
            (CGImageGetWidth(image), CGImageGetHeight(image))
        };

        if width > 0 && height > 0 {
            pixels = vec![0u8; width * height * 4];
            let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
            let context = CGBitmapContextCreate(
                pixels.as_mut_ptr(),
                width,
                height,
                8,
                width * 4,
                space,
                RGBA,
            );

            CGContextDrawImage(
                context,
                CGRect {
                    origin: CGPoint::default(),
                    size: CGSize {
                        width: width as f64,
                        height: height as f64,
                    },
                },
                image,
            );

            CGContextRelease(context);
            CGColorSpaceRelease(space);
        }

        for object in [image, source, data] {
            if !object.is_null() {
                CFRelease(object);
            }
        }

        for pixel in pixels.as_chunks_mut::<4>().0 {
            let alpha = pixel[3] as u32;

            if alpha > 0 && alpha < 255 {
                for channel in &mut pixel[..3] {
                    *channel = ((*channel as u32 * 255 + alpha / 2) / alpha).min(255) as u8;
                }
            }
        }

        image::RgbaImage::from_raw(width as u32, height as u32, pixels)
            .filter(|_| width > 0 && height > 0)
    }
}

pub fn pixel_size(bytes: &[u8]) -> Option<(u32, u32)> {
    unsafe {
        let data = CFDataCreateWithBytesNoCopy(
            null(),
            bytes.as_ptr(),
            bytes.len() as isize,
            kCFAllocatorNull,
        );
        let source = CGImageSourceCreateWithData(data, null());
        let properties = if source.is_null() {
            null()
        } else {
            CGImageSourceCopyPropertiesAtIndex(source, 0, null())
        };

        let number = |key: CFTypeRef| {
            let (number, mut value) = (
                if properties.is_null() {
                    null()
                } else {
                    CFDictionaryGetValue(properties, key)
                },
                0u32,
            );
            (!number.is_null() && CFNumberGetValue(number, 3, &mut value) != 0).then_some(value)
        };
        let size = number(kCGImagePropertyPixelWidth).zip(number(kCGImagePropertyPixelHeight));

        for object in [properties, source, data] {
            if !object.is_null() {
                CFRelease(object);
            }
        }

        size.filter(|(width, height)| *width > 0 && *height > 0)
    }
}

unsafe fn with_features(descriptor: CFTypeRef, numeric: FontVariantNumeric) -> CFTypeRef {
    if numeric == FontVariantNumeric::NORMAL {
        return descriptor;
    }

    let on = CFNumber::new_i32(1);
    let settings: Vec<CFRetained<CFDictionary<CFString, CFType>>> = numeric
        .features()
        .map(|feature| {
            let tag = CFString::from_str(std::str::from_utf8(&feature).unwrap());
            CFDictionary::from_slices(
                &[unsafe { kCTFontOpenTypeFeatureTag }, unsafe {
                    kCTFontOpenTypeFeatureValue
                }],
                &[tag.as_ref() as &CFType, on.as_ref()],
            )
        })
        .collect();
    let attributes = CFDictionary::from_slices(
        &[unsafe { kCTFontFeatureSettingsAttribute }],
        &[CFArray::from_retained_objects(&settings).as_ref() as &CFType],
    );

    unsafe {
        let copy =
            CTFontDescriptorCreateCopyWithAttributes(descriptor, (&raw const *attributes).cast());
        CFRelease(descriptor);
        copy
    }
}

pub(crate) fn static_tracking(
    data: &[u8],
    index: u32,
    name: Option<&str>,
    weight: u16,
) -> (u32, bool) {
    let Ok(face) = FontRef::from_index(data, index) else {
        return (index, false);
    };
    if face.table_data(Tag::new(b"trak")).is_none() || face.table_data(Tag::new(b"fvar")).is_some()
    {
        return (index, false);
    }
    let Some(name) = name else {
        return (index, weight != 400);
    };
    for (index, face) in
        (0..).map_while(|i| FontRef::from_index(data, i).ok().map(|face| (i, face)))
    {
        if skrifa::MetadataProvider::localized_strings(&face, StringId::POSTSCRIPT_NAME)
            .english_or_first()
            .is_some_and(|s| s.to_string() == name)
        {
            let tracks = face
                .os2()
                .is_ok_and(|os2| os2.us_weight_class() > weight.max(400));
            return (index, tracks);
        }
    }
    (index, false)
}

unsafe fn with_optical_size(descriptor: CFTypeRef, size: f32) -> CFTypeRef {
    let size = CFNumber::new_f64(size as f64);
    let attributes = CFDictionary::from_slices(
        &[unsafe { kCTFontOpticalSizeAttribute }],
        &[size.as_ref() as &CFType],
    );
    unsafe {
        let copy =
            CTFontDescriptorCreateCopyWithAttributes(descriptor, (&raw const *attributes).cast());
        CFRelease(descriptor);
        copy
    }
}

unsafe fn descriptor(face: &Face) -> CFTypeRef {
    unsafe {
        let bytes = (*face.bytes).as_ref();
        let data = CFDataCreateWithBytesNoCopy(
            null(),
            bytes.as_ptr(),
            bytes.len() as isize,
            kCFAllocatorNull,
        );
        let array = CTFontManagerCreateFontDescriptorsFromData(data);
        let mut descriptor = match &face.postscript_name {
            None if (face.index as isize) < CFArrayGetCount(array) => {
                CFRetain(CFArrayGetValueAtIndex(array, face.index as isize))
            }
            name => {
                let name = name.as_deref().map_or_else(
                    || {
                        let names = face.font.names();
                        let name = names.get(StringId::POSTSCRIPT_NAME).unwrap();
                        name.english_or_first().unwrap().name().to_string()
                    },
                    str::to_string,
                );
                let name = CFString::from_str(&name);

                CTFontDescriptorCreateWithNameAndSize((&raw const *name).cast(), 0.0)
            }
        };
        CFRelease(array);
        CFRelease(data);

        for axis in &*face.axes {
            let number = CFNumberCreate(null(), 3, &u32::from_be_bytes(axis.tag));
            let copy =
                CTFontDescriptorCreateCopyWithVariation(descriptor, number, axis.value() as f64);
            CFRelease(number);
            CFRelease(descriptor);
            descriptor = copy;
        }
        descriptor
    }
}

type FontDataKey = (usize, usize);
type FontKey = (
    FontDataKey,
    u32,
    Arc<[crate::font::FontAxis]>,
    Option<Box<str>>,
    bool,
    u32,
    FontVariantNumeric,
);

fn font_data_key(bytes: &FontBytes) -> FontDataKey {
    let data = (**bytes).as_ref();
    (data.as_ptr() as usize, data.len())
}

#[test]
fn font_data_key_tracks_the_mapped_slice_across_owners() {
    static BYTES: [u8; 3] = [1, 2, 3];
    let wrap = |slice: &'static [u8]| -> FontBytes { Arc::new(slice) };
    let bytes = &BYTES;
    let first = wrap(bytes);
    let reopened = wrap(bytes);
    assert!(!Arc::ptr_eq(&first, &reopened));
    assert_eq!(font_data_key(&first), font_data_key(&reopened));
    assert_ne!(font_data_key(&first), font_data_key(&wrap(&bytes[..2])));
}

const MAX_CACHED_FONTS: usize = 256;
const MAX_UPRIGHT_FORMS: usize = 8_192;

struct CachedFont {
    _bytes: FontBytes,
    font: CFTypeRef,
}

unsafe impl Send for CachedFont {}
unsafe impl Sync for CachedFont {}

impl CachedFont {
    fn as_ct_font(&self) -> &CTFont {
        unsafe { &*self.font.cast::<CTFont>() }
    }
}

impl Drop for CachedFont {
    fn drop(&mut self) {
        unsafe { CFRelease(self.font) };
    }
}

static FONTS: LazyLock<Mutex<FxHashMap<FontKey, Arc<CachedFont>>>> = LazyLock::new(Mutex::default);

fn font_key_for(face: &Face, size: f32, numeric: FontVariantNumeric) -> FontKey {
    (
        font_data_key(&face.bytes),
        face.index,
        face.axes.clone(),
        face.postscript_name.clone(),
        face.tracks_size,
        size.to_bits(),
        numeric,
    )
}

fn font(face: &Face, size: f32, numeric: FontVariantNumeric) -> Arc<CachedFont> {
    let key = font_key_for(face, size, numeric);
    if let Some(cached) = FONTS.lock().unwrap().get(&key).cloned() {
        return cached;
    }

    let created = unsafe {
        let mut descriptor = with_features(descriptor(face), numeric);
        if face.tracks_size {
            descriptor = with_optical_size(descriptor, size);
        }
        let font = CTFontCreateWithFontDescriptor(descriptor, size as f64, null());
        CFRelease(descriptor);

        Arc::new(CachedFont {
            _bytes: face.bytes.clone(),
            font,
        })
    };

    let mut fonts = FONTS.lock().unwrap();
    if let Some(cached) = fonts.get(&key).cloned() {
        return cached;
    }
    if fonts.len() >= MAX_CACHED_FONTS {
        fonts.clear();
    }
    fonts.insert(key, created.clone());
    created
}

fn glyph_advances(run: TextRun, glyphs: &[u16]) -> Vec<f32> {
    let face = run.face;
    let mut advances = vec![CTSize::default(); glyphs.len()];
    let font = run.font();
    unsafe {
        font.as_ct_font().advances_for_glyphs(
            CTFontOrientation::Horizontal,
            NonNull::new_unchecked(glyphs.as_ptr().cast_mut()),
            advances.as_mut_ptr(),
            glyphs.len() as isize,
        );
    }
    let scale = (face.upem / run.shaping_size()) as f64;
    advances
        .iter()
        .map(|advance| (advance.width * scale) as f32)
        .collect()
}

impl TextRun<'_> {
    fn shaping_size(&self) -> f32 {
        if self.size > 0.0 {
            self.size
        } else {
            self.face.upem
        }
    }

    fn font(&self) -> Arc<CachedFont> {
        font(self.face, self.shaping_size(), self.numeric)
    }
}

pub fn shape(run: TextRun) -> Vec<ShapedGlyph> {
    shape_runs(&[run]).pop().unwrap()
}

pub fn shape_runs(runs: &[TextRun]) -> Vec<Vec<ShapedGlyph>> {
    let mut shaped = vec![Vec::new(); runs.len()];
    if runs.is_empty() {
        return shaped;
    }

    let all: Vec<usize> = (0..runs.len()).collect();
    let (right_to_left, left_to_right): (Vec<usize>, Vec<usize>) =
        all.iter().partition(|&&k| runs[k].is_right_to_left);
    for line in [left_to_right, right_to_left] {
        if !line.is_empty() {
            shape_line(runs, &line, false, &mut shaped);
        }
    }

    let upright: Vec<usize> = all.into_iter().filter(|&k| runs[k].is_vertical).collect();
    if !upright.is_empty() {
        let upright_fonts: Vec<FontKey> = upright.iter().map(|&k| font_key(&runs[k])).collect();
        cache_upright_forms(runs, &upright, &upright_fonts);

        let forms = UPRIGHT_FORMS.lock().unwrap();
        let unmatched: Vec<usize> = upright
            .into_iter()
            .zip(&upright_fonts)
            .filter(|&(k, font)| !apply_upright_forms(&runs[k], font, &mut shaped[k], &forms))
            .map(|(k, _)| k)
            .collect();
        drop(forms);

        if !unmatched.is_empty() {
            for &k in &unmatched {
                shaped[k].clear();
            }
            shape_line(runs, &unmatched, true, &mut shaped);
        }
    }

    for k in 0..runs.len() {
        if shaped[k].is_empty() && !runs[k].text.is_empty() {
            shape_line(runs, &[k], runs[k].is_vertical, &mut shaped);
        }
    }

    shaped
}

#[derive(Default)]
struct UprightForms {
    entries: FxHashMap<FontKey, FxHashMap<char, Option<(u32, ShapedGlyph)>>>,
    count: usize,
}

static UPRIGHT_FORMS: LazyLock<Mutex<UprightForms>> = LazyLock::new(Mutex::default);

fn font_key(run: &TextRun) -> FontKey {
    font_key_for(run.face, run.shaping_size(), run.numeric)
}

fn cache_upright_forms(runs: &[TextRun], upright: &[usize], upright_fonts: &[FontKey]) {
    let mut missing: Vec<(usize, char, &TextRun)> = Vec::new();
    {
        let forms = UPRIGHT_FORMS.lock().unwrap();
        let mut seen = FxHashSet::default();
        for (slot, (&k, font)) in upright.iter().zip(upright_fonts).enumerate() {
            let run = &runs[k];
            if run.kerns {
                continue;
            }
            let by_char = forms.entries.get(font);
            for ch in run.text.chars() {
                if !by_char.is_some_and(|map| map.contains_key(&ch))
                    && seen.insert((font.clone(), ch))
                {
                    missing.push((slot, ch, run));
                }
            }
        }
    }

    if missing.is_empty() {
        return;
    }

    let texts: Vec<String> = missing.iter().map(|(_, ch, _)| ch.to_string()).collect();
    let characters: Vec<TextRun> = missing
        .iter()
        .zip(&texts)
        .map(|((_, _, run), text)| TextRun {
            locale: run.locale,
            face: run.face,
            face_id: run.face_id,
            size: run.size,
            text,
            is_vertical: true,
            is_right_to_left: false,
            kerns: false,
            numeric: run.numeric,
        })
        .collect();
    let all: Vec<usize> = (0..characters.len()).collect();
    let mut horizontal = vec![Vec::new(); characters.len()];
    let mut vertical = vec![Vec::new(); characters.len()];
    shape_line(&characters, &all, false, &mut horizontal);
    shape_line(&characters, &all, true, &mut vertical);

    let mut forms = UPRIGHT_FORMS.lock().unwrap();
    if forms.count + missing.len() > MAX_UPRIGHT_FORMS {
        forms.entries.clear();
        forms.count = 0;
    }
    for (((slot, ch, _), horizontal), vertical) in missing.iter().zip(horizontal).zip(vertical) {
        let form = match (horizontal.as_slice(), vertical.as_slice()) {
            ([(id, _, [_, _, 0.0, 0.0])], [form]) => Some((*id, *form)),
            _ => None,
        };
        let by_char = forms
            .entries
            .entry(upright_fonts[*slot].clone())
            .or_default();
        if by_char.insert(*ch, form).is_none() {
            forms.count += 1;
        }
    }
}

fn apply_upright_forms(
    run: &TextRun,
    font: &FontKey,
    glyphs: &mut [ShapedGlyph],
    forms: &UprightForms,
) -> bool {
    if run.kerns {
        return false;
    }
    let Some(by_char) = forms.entries.get(font) else {
        return false;
    };

    let mut chars = run.text.char_indices();
    for slot in glyphs.iter_mut() {
        let Some((offset, ch)) = chars.next() else {
            return false;
        };
        if is_western(ch) {
            return false;
        }
        let (id, cluster, [_, _, x_offset, y_offset]) = *slot;
        let Some(Some((horizontal, (form, _, placement)))) = by_char.get(&ch) else {
            return false;
        };
        let is_plain = cluster == offset as u32 && x_offset == 0.0 && y_offset == 0.0;
        if !is_plain || id != *horizontal {
            return false;
        }

        *slot = (*form, cluster, *placement);
    }

    chars.next().is_none()
}

fn shape_line(
    runs: &[TextRun],
    line: &[usize],
    is_vertical: bool,
    shaped: &mut [Vec<ShapedGlyph>],
) {
    let font_handles: Vec<Arc<CachedFont>> = line.iter().map(|&k| runs[k].font()).collect();
    let fonts: Vec<&CTFont> = font_handles.iter().map(|font| font.as_ct_font()).collect();
    let (string, owners) = attributed_line(runs, line, &fonts, is_vertical);
    let glyph_runs = unsafe { typeset(&string, runs[line[0]].is_right_to_left).glyph_runs() };
    let glyph_runs = unsafe { CFRetained::cast_unchecked::<CFArray<CTRun>>(glyph_runs) };

    let mut notdefs: Vec<Option<Notdef>> = vec![None; line.len()];
    let mut pen = 0.0;
    for glyph_run in glyph_runs.iter() {
        let glyphs = RunGlyphs::read(&glyph_run, is_vertical);
        let owner = |k: usize| owners[glyphs.indices[k] as usize];
        let Some((first, _)) = (0..glyphs.ids.len()).find_map(owner) else {
            pen += glyphs
                .advances
                .iter()
                .map(|advance| advance.width)
                .sum::<f64>();
            continue;
        };

        let run_font = run_font(&glyph_run);
        let is_ours = std::ptr::eq(run_font, fonts[first])
            || unsafe { run_font.post_script_name() == fonts[first].post_script_name() };

        for k in 0..glyphs.ids.len() {
            let Some((slot, offset)) = owner(k) else {
                pen += glyphs.advances[k].width;
                continue;
            };

            let (id, advance, position) = if is_ours {
                (glyphs.ids[k], glyphs.advances[k].width, glyphs.positions[k])
            } else {
                let notdef =
                    notdefs[slot].get_or_insert_with(|| Notdef::read(fonts[slot], is_vertical));
                (0, notdef.advance, notdef.position(pen, is_vertical))
            };
            let placement = if is_vertical {
                [0.0, -advance, position.x, position.y + pen]
            } else {
                [advance, 0.0, position.x, position.y]
            };

            let run = &runs[line[slot]];
            let scale = (run.face.upem / run.shaping_size()) as f64;
            shaped[line[slot]].push((
                id as u32,
                offset,
                placement.map(|value| (value * scale) as f32),
            ));
            pen += advance;
        }
    }
}

fn typeset(string: &CFMutableAttributedString, is_right_to_left: bool) -> CFRetained<CTLine> {
    if !is_right_to_left {
        return unsafe { CTLine::with_attributed_string(string) };
    }

    let level = CFNumber::new_i32(1);
    let options = CFDictionary::from_slices(
        &[unsafe { kCTTypesetterOptionForcedEmbeddingLevel }],
        &[&*level],
    );
    let typesetter = unsafe {
        CTTypesetter::with_attributed_string_and_options(string, Some(options.as_opaque()))
    }
    .unwrap();
    unsafe {
        typesetter.line(CFRange {
            location: 0,
            length: 0,
        })
    }
}

type Owners = Vec<Option<(usize, u32)>>;

fn attributed_line(
    runs: &[TextRun],
    line: &[usize],
    fonts: &[&CTFont],
    is_vertical: bool,
) -> (CFRetained<CFMutableAttributedString>, Owners) {
    let mut text = String::new();
    let mut owners = Vec::new();
    let mut ranges = Vec::new();

    for (slot, &k) in line.iter().enumerate() {
        let start = owners.len() as isize;
        for (offset, ch) in runs[k].text.char_indices() {
            owners.extend(std::iter::repeat_n(
                Some((slot, offset as u32)),
                ch.len_utf16(),
            ));
        }
        text.push_str(runs[k].text);

        if slot + 1 < line.len() {
            text.push('\u{2029}');
            owners.push(None);
        }

        ranges.push(CFRange {
            location: start,
            length: owners.len() as isize - start,
        });
    }

    let string = CFMutableAttributedString::new(None, 0).unwrap();
    let whole = CFRange {
        location: 0,
        length: owners.len() as isize,
    };
    let language = CFString::from_str("ja");
    let no_kerning = CFNumber::new_i32(0);
    let set = |range: CFRange, key: &CFString, value: &CFType| unsafe {
        CFMutableAttributedString::set_attribute(Some(&string), range, Some(key), Some(value));
    };

    unsafe {
        CFMutableAttributedString::replace_string(
            Some(&string),
            CFRange {
                location: 0,
                length: 0,
            },
            Some(&CFString::from_str(&text)),
        );
        CFMutableAttributedString::begin_editing(Some(&string));

        set(whole, kCTLanguageAttributeName, &language);
        if is_vertical {
            set(whole, kCTVerticalFormsAttributeName, CFBoolean::new(true));
        }

        let same_attributes = |a: usize, b: usize| {
            std::ptr::eq(fonts[a], fonts[b]) && runs[line[a]].kerns == runs[line[b]].kerns
        };
        let mut first = 0;
        for slot in 1..=line.len() {
            if slot < line.len() && same_attributes(first, slot) {
                continue;
            }

            let range = CFRange {
                location: ranges[first].location,
                length: ranges[slot - 1].location + ranges[slot - 1].length
                    - ranges[first].location,
            };
            set(range, kCTFontAttributeName, fonts[first]);
            if !runs[line[first]].kerns {
                set(range, kCTKernAttributeName, &no_kerning);
            }
            first = slot;
        }

        CFMutableAttributedString::end_editing(Some(&string));
    }

    (string, owners)
}

fn pair_kerning_width(
    face: &Face,
    face_id: FaceId,
    pair: &str,
    glyphs: &[u32],
    kerns: bool,
) -> f64 {
    let run = TextRun {
        locale: None,
        face,
        face_id,
        size: face.upem,
        text: pair,
        is_vertical: false,
        is_right_to_left: false,
        kerns,
        numeric: FontVariantNumeric::NORMAL,
    };
    let font_handle = run.font();
    let font = font_handle.as_ct_font();
    let (string, _) = attributed_line(&[run], &[0], &[font], false);
    let mut start = 0;

    for (ch, &glyph) in pair.chars().zip(glyphs) {
        let base = CFString::from_str(ch.encode_utf8(&mut [0; 4]));
        let info = unsafe { CTGlyphInfo::with_glyph(glyph as u16, font, &base) };
        let length = ch.len_utf16() as isize;
        let range = CFRange {
            location: start,
            length,
        };

        if let Some(info) = info {
            unsafe {
                CFMutableAttributedString::set_attribute(
                    Some(&string),
                    range,
                    Some(kCTGlyphInfoAttributeName),
                    Some(&info),
                );
            }
        }
        start += length;
    }

    let line = unsafe { CTLine::with_attributed_string(&string) };
    unsafe { line.typographic_bounds(null_mut(), null_mut(), null_mut()) }
}

fn pair_kerning(face: &Face, face_id: FaceId, pair: &str, glyphs: &[u32]) -> f32 {
    let kerned = pair_kerning_width(face, face_id, pair, glyphs, true);
    let solid = if glyphs.len() == 2 {
        let run = TextRun {
            locale: None,
            face,
            face_id,
            size: face.upem,
            text: "",
            is_vertical: false,
            is_right_to_left: false,
            kerns: false,
            numeric: FontVariantNumeric::NORMAL,
        };
        let mut ids = [glyphs[0] as u16, glyphs[1] as u16];
        let mut advances = [CTSize::default(); 2];
        let font = run.font();
        unsafe {
            font.as_ct_font().advances_for_glyphs(
                CTFontOrientation::Horizontal,
                NonNull::from(&mut ids).cast(),
                advances.as_mut_ptr(),
                2,
            );
        }
        advances[0].width + advances[1].width
    } else {
        pair_kerning_width(face, face_id, pair, glyphs, false)
    };

    ((kerned - solid) / face.upem as f64) as f32
}

fn run_font(run: &CTRun) -> &CTFont {
    let attributes = unsafe { run.attributes() };
    let font = unsafe { attributes.value((&raw const *kCTFontAttributeName).cast()) };

    unsafe { &*font.cast::<CTFont>() }
}

#[derive(Clone, Copy)]
struct Notdef {
    advance: f64,
    translation: CTSize,
}

impl Notdef {
    fn read(font: &CTFont, is_vertical: bool) -> Notdef {
        let orientation = if is_vertical {
            CTFontOrientation::Vertical
        } else {
            CTFontOrientation::Horizontal
        };
        let mut glyph = 0;
        let mut translation = CTSize::default();

        let advance = unsafe {
            font.vertical_translations_for_glyphs(
                NonNull::from(&mut glyph),
                NonNull::from(&mut translation),
                1,
            );
            font.advances_for_glyphs(orientation, NonNull::from(&mut glyph), null_mut(), 1)
        };

        Notdef {
            advance,
            translation,
        }
    }

    fn position(&self, pen: f64, is_vertical: bool) -> CTPoint {
        if is_vertical {
            CTPoint::new(self.translation.width, self.translation.height - pen)
        } else {
            CTPoint::new(0.0, 0.0)
        }
    }
}

struct RunGlyphs {
    ids: Vec<u16>,
    advances: Vec<CTSize>,
    positions: Vec<CTPoint>,
    indices: Vec<isize>,
}

impl RunGlyphs {
    fn read(run: &CTRun, is_vertical: bool) -> RunGlyphs {
        let count = unsafe { run.glyph_count() } as usize;
        let all = CFRange {
            location: 0,
            length: 0,
        };

        let mut glyphs = RunGlyphs {
            ids: vec![0; count],
            advances: vec![CTSize::default(); count],
            positions: vec![CTPoint::default(); count],
            indices: vec![0; count],
        };

        unsafe {
            run.glyphs(all, NonNull::new_unchecked(glyphs.ids.as_mut_ptr()));
            if is_vertical {
                run.advances(all, NonNull::new_unchecked(glyphs.advances.as_mut_ptr()));
                run.positions(all, NonNull::new_unchecked(glyphs.positions.as_mut_ptr()));
            } else {
                run.base_advances_and_origins(
                    all,
                    glyphs.advances.as_mut_ptr(),
                    glyphs.positions.as_mut_ptr(),
                );
            }
            run.string_indices(all, NonNull::new_unchecked(glyphs.indices.as_mut_ptr()));
        }

        glyphs
    }
}

pub fn outline(face: &Face, id: u32) -> Option<tiny_skia_path::Path> {
    let font = font(face, face.upem, FontVariantNumeric::NORMAL);

    let mut builder = PathBuilder::new();
    unsafe {
        let path = CTFontCreatePathForGlyph(font.font, id as u16, null());
        if path.is_null() {
            return None;
        }

        CGPathApply(path, (&raw mut builder).cast(), add_path_element);
        CFRelease(path);
    }

    builder.finish()
}

unsafe extern "C" fn add_path_element(builder: *mut c_void, element: *const CGPathElement) {
    let (builder, element) = unsafe { (&mut *builder.cast::<PathBuilder>(), &*element) };
    let point = |index| {
        let point: CGPoint = unsafe { *element.points.add(index) };
        (point.x as f32, point.y as f32)
    };

    match element.kind {
        0 => {
            let (x, y) = point(0);
            builder.move_to(x, y);
        }
        1 => {
            let (x, y) = point(0);
            builder.line_to(x, y);
        }
        2 => {
            let ((cx, cy), (x, y)) = (point(0), point(1));
            builder.quad_to(cx, cy, x, y);
        }
        3 => {
            let ((cx0, cy0), (cx1, cy1), (x, y)) = (point(0), point(1), point(2));
            builder.cubic_to(cx0, cy0, cx1, cy1, x, y);
        }
        _ => builder.close(),
    }
}

#[derive(Default)]
pub struct CoreTextRaster {
    faces: Vec<(FontBytes, CFTypeRef)>,
    fonts: FxHashMap<(FaceId, u32), CFTypeRef>,
    masks: FxHashMap<GlyphKey, Mask>,
    scratch: ScratchContext,
}

unsafe impl Send for CoreTextRaster {}

impl GlyphRaster for CoreTextRaster {
    fn sync(&mut self, fonts: &Fonts) {
        for face in &fonts.faces[self.faces.len()..] {
            self.faces
                .push((face.bytes.clone(), unsafe { descriptor(face) }));
        }
    }

    fn mask(&mut self, key: GlyphKey) -> &Mask {
        let font = self.font(key);
        let scratch = &mut self.scratch;
        self.masks
            .entry(key)
            .or_insert_with(|| unsafe { scratch.draw_one(font, key) })
    }

    fn prepare(&mut self, keys: &[GlyphKey]) {
        let mut seen = FxHashSet::default();
        let mut groups: FxHashMap<(FaceId, u32, u16, bool, bool), Vec<GlyphKey>> =
            FxHashMap::default();
        let mut total = 0usize;

        for &key in keys {
            if !self.masks.contains_key(&key) && seen.insert(key) {
                groups
                    .entry((key.face, key.size, key.x_scale, key.sideways, key.light))
                    .or_default()
                    .push(key);
                total += 1;
            }
        }

        if total == 0 {
            return;
        }

        let mut out = Vec::with_capacity(total);
        for ((face, size, _, _, _), group) in groups {
            let font = self.font(GlyphKey {
                face,
                size,
                id: 0,
                x_scale: 1024,
                sideways: false,
                light: false,
                subpixel_x: 0,
                subpixel_y: 0,
            });
            out.clear();
            unsafe { self.scratch.draw_batch(font, &group, &mut out) };
            self.masks.extend(out.drain(..));
        }
    }
}

struct SharedFont(CFTypeRef);

unsafe impl Send for SharedFont {}
unsafe impl Sync for SharedFont {}

struct ScratchContext {
    space: CFTypeRef,
    context: CFTypeRef,
    pixels: Box<[u8]>,
    width: usize,
    height: usize,
    light: Option<bool>,
}

impl Default for ScratchContext {
    fn default() -> Self {
        Self {
            space: null(),
            context: null(),
            pixels: Box::new([]),
            width: 0,
            height: 0,
            light: None,
        }
    }
}

impl Drop for ScratchContext {
    fn drop(&mut self) {
        unsafe {
            if !self.context.is_null() {
                CGContextRelease(self.context);
            }
            if !self.space.is_null() {
                CGColorSpaceRelease(self.space);
            }
        }
    }
}

struct PlacedGlyph {
    key: GlyphKey,
    slot_x: usize,
    slot_y: usize,
    left: i32,
    top: i32,
    width: usize,
    height: usize,
    dx: f64,
    dy: f64,
}

impl ScratchContext {
    unsafe fn ensure(&mut self, width: usize, height: usize) {
        if width <= self.width && height <= self.height {
            return;
        }
        unsafe {
            if !self.context.is_null() {
                CGContextRelease(self.context);
                self.context = null();
            }
            if self.space.is_null() {
                self.space = CGColorSpaceCreateDeviceRGB();
            }
            self.width = width.max(self.width).max(128);
            self.height = height.max(self.height).max(128);
            self.pixels = vec![0u8; self.width * self.height * 4].into_boxed_slice();
            self.context = CGBitmapContextCreate(
                self.pixels.as_mut_ptr(),
                self.width,
                self.height,
                8,
                self.width * 4,
                self.space,
                BGRX,
            );
            CGContextSetAllowsFontSmoothing(self.context, true);
            CGContextSetShouldSmoothFonts(self.context, true);
            CGContextSetAllowsFontSubpixelPositioning(self.context, true);
            CGContextSetShouldSubpixelPositionFonts(self.context, true);
            CGContextSetAllowsFontSubpixelQuantization(self.context, false);
            CGContextSetShouldSubpixelQuantizeFonts(self.context, false);
            self.light = None;
        }
    }

    unsafe fn draw_one(&mut self, font: CFTypeRef, key: GlyphKey) -> Mask {
        let mut out = Vec::with_capacity(1);
        unsafe { self.draw_batch(font, &[key], &mut out) };
        out.pop().map_or_else(Mask::default, |(_, mask)| mask)
    }

    unsafe fn draw_batch(
        &mut self,
        font: CFTypeRef,
        keys: &[GlyphKey],
        out: &mut Vec<(GlyphKey, Mask)>,
    ) {
        if keys.is_empty() {
            return;
        }

        let first = keys[0];
        let x_scale = first.x_scale as f64 / 1024.0;
        let sideways = first.sideways;
        let light = first.light;

        unsafe {
            let glyph_ids: Vec<u16> = keys.iter().map(|key| key.id as u16).collect();
            let mut rects = vec![CGRect::default(); keys.len()];
            CTFontGetBoundingRectsForGlyphs(
                font,
                0,
                glyph_ids.as_ptr(),
                rects.as_mut_ptr(),
                glyph_ids.len() as isize,
            );

            const MAX_WIDTH: usize = 1024;
            let (mut cursor_x, mut cursor_y, mut row_h, mut atlas_w) = (0, 0, 0, 0);
            let mut placed = Vec::with_capacity(keys.len());
            let mut draw_ids = Vec::with_capacity(keys.len());

            for (&key, &ink) in keys.iter().zip(&rects) {
                if ink.size.width <= 0.0 || ink.size.height <= 0.0 {
                    out.push((key, Mask::default()));
                    continue;
                }

                let (dx, dy) = (key.subpixel_x as f64 / 4.0, key.subpixel_y as f64 / 4.0);
                let (x0, y0, x1, y1) = if sideways {
                    (
                        ink.origin.y,
                        ink.origin.x,
                        ink.origin.y + ink.size.height,
                        ink.origin.x + ink.size.width,
                    )
                } else {
                    (
                        ink.origin.x * x_scale,
                        -ink.origin.y - ink.size.height,
                        (ink.origin.x + ink.size.width) * x_scale,
                        -ink.origin.y,
                    )
                };

                let (left, top) = ((x0 + dx).floor() as i32 - 2, (y0 + dy).floor() as i32 - 2);
                let (width, height) = (
                    ((x1 + dx).ceil() as i32 - left + 2) as usize,
                    ((y1 + dy).ceil() as i32 - top + 2) as usize,
                );

                if cursor_x > 0 && cursor_x + width > MAX_WIDTH {
                    cursor_y += row_h;
                    cursor_x = 0;
                    row_h = 0;
                }

                let (slot_x, slot_y) = (cursor_x, cursor_y);
                cursor_x += width;
                row_h = row_h.max(height);
                atlas_w = atlas_w.max(cursor_x);

                draw_ids.push(key.id as u16);
                placed.push(PlacedGlyph {
                    key,
                    slot_x,
                    slot_y,
                    left,
                    top,
                    width,
                    height,
                    dx,
                    dy,
                });
            }

            if placed.is_empty() {
                return;
            }

            let atlas_h = cursor_y + row_h;
            self.ensure(atlas_w, atlas_h);

            let bg = if light { 0x00 } else { 0xff };
            let stride = self.width * 4;
            for row in 0..atlas_h {
                self.pixels[row * stride..row * stride + atlas_w * 4].fill(bg);
            }

            if self.light != Some(light) {
                let fg = if light { 1.0 } else { 0.0 };
                CGContextSetRGBFillColor(self.context, fg, fg, fg, 1.0);
                self.light = Some(light);
            }

            let positions: Vec<CGPoint> = placed
                .iter()
                .map(|glyph| {
                    let tx = glyph.slot_x as f64 + glyph.dx - glyph.left as f64;
                    let ty = (self.height - glyph.slot_y) as f64 - glyph.dy + glyph.top as f64;
                    if sideways {
                        CGPoint { x: -ty, y: tx }
                    } else {
                        CGPoint {
                            x: tx / x_scale,
                            y: ty,
                        }
                    }
                })
                .collect();

            CGContextSaveGState(self.context);
            if sideways {
                CGContextConcatCTM(
                    self.context,
                    CGAffineTransform {
                        a: 0.0,
                        b: -1.0,
                        c: 1.0,
                        d: 0.0,
                        tx: 0.0,
                        ty: 0.0,
                    },
                );
            } else if first.x_scale != 1024 {
                CGContextConcatCTM(
                    self.context,
                    CGAffineTransform {
                        a: x_scale,
                        b: 0.0,
                        c: 0.0,
                        d: 1.0,
                        tx: 0.0,
                        ty: 0.0,
                    },
                );
            }
            CTFontDrawGlyphs(
                font,
                draw_ids.as_ptr(),
                positions.as_ptr(),
                draw_ids.len(),
                self.context,
            );
            CGContextRestoreGState(self.context);

            for glyph in placed {
                let (mut min_x, mut max_x, mut min_y, mut max_y) =
                    (glyph.width, 0, glyph.height, 0);
                for row in 0..glyph.height {
                    let start = (glyph.slot_y + row) * stride + glyph.slot_x * 4;
                    let line = &self.pixels[start..start + glyph.width * 4];
                    for (col, pixel) in line.as_chunks::<4>().0.iter().enumerate() {
                        if pixel[1] != bg {
                            min_x = min_x.min(col);
                            max_x = max_x.max(col + 1);
                            min_y = min_y.min(row);
                            max_y = max_y.max(row + 1);
                        }
                    }
                }

                if min_x >= max_x {
                    out.push((glyph.key, Mask::default()));
                    continue;
                }

                let (trim_w, trim_h) = (max_x - min_x, max_y - min_y);
                let mut coverage = Vec::with_capacity(trim_w * trim_h);
                for row in min_y..max_y {
                    let start = (glyph.slot_y + row) * stride + (glyph.slot_x + min_x) * 4;
                    let line = &self.pixels[start..start + trim_w * 4];
                    coverage.extend(line.as_chunks::<4>().0.iter().map(|pixel| pixel[1] ^ bg));
                }

                out.push((
                    glyph.key,
                    Mask {
                        left: glyph.left + min_x as i32,
                        top: glyph.top + min_y as i32,
                        width: trim_w as u32,
                        height: trim_h as u32,
                        coverage,
                    },
                ));
            }
        }
    }
}

impl CoreTextRaster {
    fn font(&mut self, key: GlyphKey) -> CFTypeRef {
        let descriptor = self.faces[key.face as usize].1;
        *self
            .fonts
            .entry((key.face, key.size))
            .or_insert_with(|| unsafe {
                CTFontCreateWithFontDescriptor(descriptor, key.size as f64 / 64.0, null())
            })
    }

    #[cfg(feature = "tools")]
    pub fn clear_masks(&mut self) {
        self.masks.clear();
    }
}

impl Drop for CoreTextRaster {
    fn drop(&mut self) {
        for object in self
            .faces
            .iter()
            .map(|(_, descriptor)| *descriptor)
            .chain(self.fonts.values().copied())
        {
            unsafe { CFRelease(object) };
        }
    }
}

pub const MINCHO: &str = "hiragino mincho pron";
pub const GOTHIC: &str = "hiragino sans";
pub const SYSTEM_UI: &str = "system font";
pub const MONOSPACE: &str = "menlo";
pub const PRIMARY_NAME_ID: skrifa::string::StringId = skrifa::string::StringId::POSTSCRIPT_NAME;
pub const LATIN_FAMILIES: (&str, &str) = ("Times", "Helvetica");
pub const ADJUSTED_ASCENT_FAMILIES: &[&str] = &["times", "helvetica", "courier"];
#[cfg(target_os = "ios")]
pub const FONT_DIRECTORIES: &[&str] = &["/System/Library/Fonts"];
#[cfg(not(target_os = "ios"))]
pub const FONT_DIRECTORIES: &[&str] = &[];

const CJK_SANS_SERIF: [&str; 5] = [
    "PingFang SC",
    "PingFang TC",
    "PingFang HK",
    "PingFang MO",
    "Apple SD Gothic Neo",
];
#[cfg(target_os = "ios")]
const CJK_SERIF: [&str; 5] = CJK_SANS_SERIF;
#[cfg(not(target_os = "ios"))]
const CJK_SERIF: [&str; 5] = [
    "Songti SC",
    "Songti TC",
    "Songti TC",
    "Songti TC",
    "AppleMyungjo",
];

pub fn postscript_family(name: &str) -> Option<String> {
    let font = unsafe { CTFont::with_name(&CFString::from_str(name), 0.0, std::ptr::null()) };
    unsafe { font.post_script_name() }
        .to_string()
        .eq_ignore_ascii_case(name)
        .then(|| unsafe { font.family_name() }.to_string())
}

pub fn system_font(family: &str) -> Option<(String, String)> {
    let font = unsafe { CTFont::with_name(&CFString::from_str(family), 0.0, std::ptr::null()) };
    if !unsafe { font.family_name() }
        .to_string()
        .eq_ignore_ascii_case(family)
    {
        return None;
    }

    let url = unsafe { font.attribute(kCTFontURLAttribute) }?
        .downcast::<CFURL>()
        .ok()?;

    let path = url.to_file_path()?.to_str()?.to_string();

    Some((path, unsafe { font.post_script_name() }.to_string()))
}

fn used_locale(locale: &str) -> objc2_core_foundation::CFRetained<objc2_core_foundation::CFString> {
    if !locale.eq_ignore_ascii_case("zh") {
        return CFString::from_str(locale);
    }

    let preferred = CFLocale::preferred_languages().unwrap();
    let preferred = unsafe { CFRetained::cast_unchecked::<CFArray<CFString>>(preferred) };
    let chinese = preferred.iter().find(|language| {
        let language = language.to_string();
        language.len() > 3 && language[..3].eq_ignore_ascii_case("zh-")
    });

    chinese.unwrap_or_else(|| CFString::from_str("zh-hans"))
}

static NAMED_FONTS: LazyLock<Mutex<FxHashMap<Box<str>, SharedFont>>> =
    LazyLock::new(Mutex::default);

type CascadeList = Arc<[(SharedFont, Box<str>)]>;
type CascadeEntry = (Box<str>, Option<Box<str>>, CascadeList);

static CASCADES: LazyLock<Mutex<Vec<CascadeEntry>>> = LazyLock::new(Mutex::default);

fn named_font(name: &str) -> &'static CTFont {
    let mut fonts = NAMED_FONTS.lock().unwrap();
    if let Some(font) = fonts.get(name) {
        return unsafe { &*font.0.cast::<CTFont>() };
    }

    let font = unsafe { CTFont::with_name(&CFString::from_str(name), 0.0, null()) };
    let ptr = CFRetained::into_raw(font).as_ptr().cast();
    fonts.insert(name.into(), SharedFont(ptr));
    unsafe { &*ptr.cast::<CTFont>() }
}

fn cascade_list(primary_name: &str, locale: Option<&str>) -> CascadeList {
    let base = named_font(primary_name);
    let mut cascades = CASCADES.lock().unwrap();
    if let Some((_, _, entries)) = cascades
        .iter()
        .find(|(name, loc, _)| name.as_ref() == primary_name && loc.as_deref() == locale)
    {
        return entries.clone();
    }

    let locales = locale.map(|locale| CFArray::from_retained_objects(&[used_locale(locale)]));
    let locales = locales.as_deref().map(AsRef::as_ref);
    let entries: CascadeList = match unsafe { base.default_cascade_list_for_languages(locales) } {
        Some(cascade) => {
            let cascade =
                unsafe { CFRetained::cast_unchecked::<CFArray<CTFontDescriptor>>(cascade) };
            cascade
                .iter()
                .map(|descriptor| {
                    let font = unsafe { CTFont::with_font_descriptor(&descriptor, 0.0, null()) };
                    let family = unsafe { font.family_name() }.to_string().into_boxed_str();
                    let font = SharedFont(CFRetained::into_raw(font).as_ptr().cast());
                    (font, family)
                })
                .collect()
        }
        None => Arc::from([]),
    };

    cascades.push((primary_name.into(), locale.map(Into::into), entries.clone()));
    entries
}

pub fn system_fallback(
    primary_name: &str,
    _: u16,
    text: &str,
    locale: Option<&str>,
) -> Option<(String, Option<String>)> {
    let base = named_font(primary_name);
    let text = CFString::from_str(text);
    let range = CFRange {
        location: 0,
        length: text.length(),
    };
    let locale = locale.map(used_locale);
    let font = unsafe { base.for_string_with_language(&text, range, locale.as_deref()) };
    let postscript_name = unsafe { font.post_script_name() }.to_string();
    if postscript_name == "LastResort" {
        return None;
    }

    Some((
        unsafe { font.family_name() }.to_string(),
        Some(postscript_name),
    ))
}

pub fn cascade_families(primary_name: &str, ch: char, locale: Option<&str>) -> Vec<String> {
    let entries = cascade_list(primary_name, locale);
    let mut characters = [0; 2];
    let characters = ch.encode_utf16(&mut characters);
    let mut glyphs = [0u16; 2];

    entries
        .iter()
        .filter_map(|(font, family)| {
            let font = unsafe { &*font.0.cast::<CTFont>() };
            let has_character = unsafe {
                font.glyphs_for_characters(
                    NonNull::from(&mut *characters).cast(),
                    NonNull::from(&mut glyphs).cast(),
                    characters.len() as isize,
                )
            };

            has_character.then(|| family.to_string())
        })
        .collect()
}

pub fn cjk_families(lang: &str) -> Option<(&'static str, &'static str)> {
    let lang = used_locale(lang).to_string().to_ascii_lowercase();
    let mut subtags = lang.split(['-', '_']);
    let index = match subtags.next()? {
        "zh" => {
            let rest: Vec<&str> = subtags.collect();
            if rest.contains(&"hk") {
                2
            } else if rest.contains(&"mo") {
                3
            } else if rest.contains(&"hant") || rest.contains(&"tw") {
                1
            } else {
                0
            }
        }
        "yue" => 2,
        "ko" => 4,
        _ => return None,
    };

    Some((CJK_SERIF[index], CJK_SANS_SERIF[index]))
}

pub fn system_raster() -> Option<Box<dyn GlyphRaster>> {
    Some(Box::new(CoreTextRaster::default()))
}

enum KernFilter {
    All,
    Filtered {
        left: FxHashSet<u16>,
        right: Option<FxHashSet<u16>>,
    },
}

impl KernFilter {
    fn from_face(face: &Face) -> KernFilter {
        let Ok(font) = FontRef::from_index((*face.bytes).as_ref(), face.index) else {
            return KernFilter::All;
        };
        if font.table_data(Tag::new(b"kerx")).is_some() {
            return KernFilter::All;
        }

        let mut left = FxHashSet::default();
        let mut right = Some(FxHashSet::default());
        if !collect_gpos_kern(&font, &mut left, &mut right)
            || !collect_kern_table(&font, &mut left, &mut right)
        {
            return KernFilter::All;
        }

        KernFilter::Filtered { left, right }
    }

    fn may_kern(&self, first: u16, second: u16) -> bool {
        match self {
            KernFilter::All => true,
            KernFilter::Filtered { left, right } => {
                left.contains(&first) && right.as_ref().is_none_or(|set| set.contains(&second))
            }
        }
    }
}

fn collect_gpos_kern(
    font: &FontRef,
    left: &mut FxHashSet<u16>,
    right: &mut Option<FxHashSet<u16>>,
) -> bool {
    if font.table_data(Tag::new(b"GPOS")).is_none() {
        return true;
    }

    let Ok(gpos) = font.gpos() else {
        return false;
    };
    let (Ok(features), Ok(lookups)) = (gpos.feature_list(), gpos.lookup_list()) else {
        return false;
    };

    let mut kern_lookups = FxHashSet::default();
    for record in features.feature_records() {
        if record.feature_tag() != Tag::new(b"kern") {
            continue;
        }
        let Ok(feature) = record.feature(features.offset_data()) else {
            return false;
        };
        for index in feature.lookup_list_indices() {
            kern_lookups.insert(index.get());
        }
    }

    for index in kern_lookups {
        let Ok(PositionLookup::Pair(pair)) = lookups.lookups().get(index as usize) else {
            return false;
        };
        for subtable in pair.subtables().iter() {
            match subtable {
                Ok(PairPos::Format1(format1)) => {
                    let Ok(coverage) = format1.coverage() else {
                        return false;
                    };
                    for glyph in coverage.iter() {
                        left.insert(glyph.to_u32() as u16);
                    }
                    if let Some(right_set) = right {
                        for pair_set in format1.pair_sets().iter() {
                            let Ok(pair_set) = pair_set else {
                                return false;
                            };
                            for record in pair_set.pair_value_records().iter() {
                                let Ok(record) = record else {
                                    return false;
                                };
                                right_set.insert(record.second_glyph().to_u16());
                            }
                        }
                    }
                }
                Ok(PairPos::Format2(format2)) => {
                    let Ok(coverage) = format2.coverage() else {
                        return false;
                    };
                    for glyph in coverage.iter() {
                        left.insert(glyph.to_u32() as u16);
                    }
                    *right = None;
                }
                _ => return false,
            }
        }
    }

    true
}

fn collect_kern_table(
    font: &FontRef,
    left: &mut FxHashSet<u16>,
    right: &mut Option<FxHashSet<u16>>,
) -> bool {
    if font.table_data(Tag::new(b"kern")).is_none() {
        return true;
    }

    let Ok(kern) = font.kern() else {
        return false;
    };
    for subtable in kern.subtables() {
        let Ok(subtable) = subtable else {
            return false;
        };
        let Ok(SubtableKind::Format0(format0)) = subtable.kind() else {
            return false;
        };
        for pair in format0.pairs() {
            if pair.value() != 0 {
                left.insert(pair.left().to_u16());
                if let Some(right_set) = right {
                    right_set.insert(pair.right().to_u16());
                }
            }
        }
    }

    true
}

#[derive(Default)]
pub struct FontShaping {
    glyph_advances: FxHashMap<(FaceId, u32, u32), f32>,
    kern_filters: FxHashMap<FaceId, KernFilter>,
}

impl FontShaping {
    pub const SHAPES_IN_BATCHES: bool = true;
    pub const PAINTS_KERNING: bool = true;

    pub fn shape(&mut self, run: TextRun) -> Vec<ShapedGlyph> {
        shape(run)
    }

    pub fn shape_batch(&mut self, runs: &[TextRun]) -> Vec<Vec<ShapedGlyph>> {
        shape_runs(runs)
    }

    pub fn pair_kerning(
        &mut self,
        face: &Face,
        face_id: FaceId,
        pair: &str,
        vertical: bool,
        glyphs: Option<[u32; 2]>,
        locale: Option<&str>,
    ) -> f32 {
        let filter = self
            .kern_filters
            .entry(face_id)
            .or_insert_with(|| KernFilter::from_face(face));

        if let Some(ids) = glyphs {
            if !filter.may_kern(ids[0] as u16, ids[1] as u16) {
                return 0.0;
            }
            return pair_kerning(face, face_id, pair, &ids);
        }

        let run = TextRun {
            locale,
            face,
            face_id,
            size: face.upem,
            text: pair,
            is_vertical: vertical,
            is_right_to_left: false,
            kerns: false,
            numeric: FontVariantNumeric::NORMAL,
        };
        let shaped: Vec<u32> = shape(run).iter().map(|glyph| glyph.0).collect();
        if shaped.len() == 2 && !filter.may_kern(shaped[0] as u16, shaped[1] as u16) {
            return 0.0;
        }

        pair_kerning(face, face_id, pair, &shaped)
    }

    pub fn kerning_into(
        &mut self,
        face: &Face,
        face_id: FaceId,
        size: f32,
        raw: &[ShapedGlyph],
        out: &mut Vec<(f32, f32)>,
    ) {
        out.clear();
        out.extend(raw.iter().map(|glyph| {
            let unkerned = match glyph.2[0] {
                0.0 => 0.0,
                _ => *self
                    .glyph_advances
                    .entry((face_id, size.to_bits(), glyph.0))
                    .or_insert_with(|| {
                        let run = TextRun {
                            locale: None,
                            face,
                            face_id,
                            size,
                            text: "",
                            is_vertical: false,
                            is_right_to_left: false,
                            kerns: false,
                            numeric: FontVariantNumeric::NORMAL,
                        };
                        glyph_advances(run, &[glyph.0 as u16])[0]
                    }),
            };
            (unkerned, glyph.2[0] - unkerned)
        }));
    }
}
