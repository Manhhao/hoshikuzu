use std::cell::RefCell;
use std::mem::ManuallyDrop;

use rustc_hash::{FxHashMap, FxHashSet};
use tiny_skia_path::PathBuilder;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_FIGURE_BEGIN, D2D1_FIGURE_END, D2D1_FIGURE_END_CLOSED,
    D2D1_FILL_MODE, D2D1_PATH_SEGMENT, ID2D1SimplifiedGeometrySink,
    ID2D1SimplifiedGeometrySink_Impl,
};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::{
    DISPLAY_DEVICE_PRIMARY_DEVICE, DISPLAY_DEVICEW, EnumDisplayDevicesW,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW,
};
use windows::core::{HSTRING, Interface, PCWSTR, w};
use windows_numerics::Vector2;

use crate::font::{Face, FontBytes, Fonts};
use crate::paint::{
    GammaTables, GlyphKey, GlyphRaster, Mask, OutlineRaster, Placement, mask_gamma,
};

#[windows_core::implement()]
struct FontOwner(#[allow(dead_code)] FontBytes);

#[derive(Default)]
struct FaceTables {
    gasp: Option<(u16, Vec<(u16, u16)>)>,
    is_hinted: bool,
    strikes: Vec<u8>,
    uses_ink_origin: bool,
}

impl FaceTables {
    fn read(face: &IDWriteFontFace) -> FaceTables {
        let read_u16 =
            |bytes: &[u8], offset: usize| u16::from_be_bytes([bytes[offset], bytes[offset + 1]]);
        let read_u32 = |bytes: &[u8], offset: usize| {
            u32::from_be_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
            ])
        };

        let gasp = table(face, *b"gasp").and_then(|bytes| {
            let (version, count) = (read_u16(&bytes, 0), read_u16(&bytes, 2) as usize);
            (bytes.len() >= 4 + 4 * count && version <= 1 && count <= 1024).then(|| {
                let ranges = (0..count)
                    .map(|i| (read_u16(&bytes, 4 + 4 * i), read_u16(&bytes, 6 + 4 * i)))
                    .collect();
                (version, ranges)
            })
        });

        let is_hinted = table(face, *b"maxp").is_some_and(|bytes| {
            bytes.len() >= 32 && read_u32(&bytes, 0) == 0x0001_0000 && read_u16(&bytes, 26) != 0
        });

        let mut strikes = Vec::new();
        if let Some(bytes) = table(face, *b"EBLC")
            .filter(|bytes| bytes.len() >= 8 && read_u32(bytes, 0) == 0x0002_0000)
        {
            let count = read_u32(&bytes, 4) as usize;
            if count <= 1024 && bytes.len() >= 8 + 48 * count {
                strikes.extend((0..count).map(|i| 8 + 48 * i).filter_map(|offset| {
                    let (start, end) =
                        (read_u16(&bytes, offset + 40), read_u16(&bytes, offset + 42));
                    (bytes[offset + 44] == bytes[offset + 45] && end >= start.saturating_add(3))
                        .then_some(bytes[offset + 44])
                }));
            }
        }
        if let Some(bytes) = table(face, *b"EBSC")
            .filter(|bytes| bytes.len() >= 8 && read_u32(bytes, 0) == 0x0002_0000)
        {
            let count = read_u32(&bytes, 4) as usize;
            if count <= 1024 && bytes.len() >= 8 + 28 * count {
                strikes.extend(
                    (0..count)
                        .map(|i| 8 + 28 * i)
                        .filter(|&offset| bytes[offset + 24] == bytes[offset + 25])
                        .map(|offset| bytes[offset + 24]),
                );
            }
        }

        let uses_ink_origin = table(face, *b"vmtx").is_some() && table(face, *b"VORG").is_none();

        FaceTables {
            gasp,
            is_hinted,
            strikes,
            uses_ink_origin,
        }
    }

    fn gasp_range(&self, ppem: i32) -> Option<(i32, i32, u16, u16)> {
        let (version, ranges) = self.gasp.as_ref()?;
        let mut min = -1;
        for &(max, flags) in ranges {
            let max = max as i32;
            if min < ppem && ppem <= max {
                return Some((min + 1, max, *version, flags));
            }
            min = max;
        }
        None
    }

    fn modes(&self, size: f32) -> (DWRITE_RENDERING_MODE, DWRITE_MEASURING_MODE) {
        let ppem = size as i32;
        let (min, max) = match self.gasp_range(ppem) {
            Some((min, max, _, 0x0001)) => (min, max),
            _ => (ppem, ppem),
        };
        if self
            .strikes
            .iter()
            .any(|&strike| (min..=max).contains(&(strike as i32)))
        {
            return (
                DWRITE_RENDERING_MODE_GDI_CLASSIC,
                DWRITE_MEASURING_MODE_GDI_CLASSIC,
            );
        }

        let rendering = match self.gasp_range((size + 0.5).floor() as i32) {
            Some((_, _, 1.., flags)) if flags & 0x0008 != 0 => {
                DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC
            }
            Some((_, _, 1.., _)) => DWRITE_RENDERING_MODE_NATURAL,
            _ if size > 20.0 || !self.is_hinted => DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
            _ => DWRITE_RENDERING_MODE_NATURAL,
        };
        (rendering, DWRITE_MEASURING_MODE_NATURAL)
    }
}

fn table(face: &IDWriteFontFace, tag: [u8; 4]) -> Option<Vec<u8>> {
    unsafe {
        let (mut data, mut size, mut context, mut exists) = (
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            Default::default(),
        );
        face.TryGetFontTable(
            u32::from_le_bytes(tag),
            &mut data,
            &mut size,
            &mut context,
            &mut exists,
        )
        .ok()?;
        if !exists.as_bool() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(data as *const u8, size as usize).to_vec();
        face.ReleaseFontTable(context);
        Some(bytes)
    }
}

fn rendering_parameters(factory: &IDWriteFactory5) -> (f32, f32) {
    unsafe {
        let mut device = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        let mut index = 0;
        while EnumDisplayDevicesW(PCWSTR::null(), index, &mut device, 0).as_bool() {
            if device.StateFlags.contains(DISPLAY_DEVICE_PRIMARY_DEVICE) {
                let name = String::from_utf16_lossy(&device.DeviceName);
                let name = name
                    .trim_end_matches('\0')
                    .rsplit('\\')
                    .next()
                    .unwrap_or("");
                let path = HSTRING::from(format!("SOFTWARE\\Microsoft\\Avalon.Graphics\\{name}"));
                let mut key = HKEY::default();
                if RegOpenKeyExW(HKEY_CURRENT_USER, &path, None, KEY_READ, &mut key).is_ok() {
                    _ = RegCloseKey(key);
                    if let Ok(params) = factory.CreateRenderingParams() {
                        return (
                            params.GetEnhancedContrast().clamp(0.0, 1.0),
                            params.GetGamma().clamp(0.0, 4.0 - f32::EPSILON),
                        );
                    }
                }
                break;
            }
            index += 1;
        }
        (1.0, 0.0)
    }
}

pub struct DirectWriteRaster {
    factory: IDWriteFactory5,
    loader: IDWriteInMemoryFontFileLoader,
    files: FxHashMap<usize, IDWriteFontFile>,
    faces: Vec<Option<(IDWriteFontFace, std::sync::Arc<FaceTables>)>>,
    masks: FxHashMap<GlyphKey, Mask>,
    upright_shifts: FxHashMap<GlyphKey, f32>,
    outline: OutlineRaster,
    gamma_tables: GammaTables,
}

impl DirectWriteRaster {
    pub fn new() -> Option<DirectWriteRaster> {
        unsafe {
            let factory: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
            let loader = factory.CreateInMemoryFontFileLoader().ok()?;
            factory.RegisterFontFileLoader(&loader).ok()?;
            let (contrast, gamma) = rendering_parameters(&factory);

            Some(DirectWriteRaster {
                factory,
                loader,
                files: FxHashMap::default(),
                faces: Vec::new(),
                masks: FxHashMap::default(),
                upright_shifts: FxHashMap::default(),
                outline: OutlineRaster::default(),
                gamma_tables: mask_gamma(contrast, gamma),
            })
        }
    }

    #[cfg(feature = "tools")]
    pub fn clear_masks(&mut self) {
        self.masks.clear();
    }

    fn load_face(
        &mut self,
        font_bytes: &FontBytes,
        index: u32,
        weight: Option<f32>,
    ) -> Option<IDWriteFontFace> {
        unsafe {
            let bytes = (**font_bytes).as_ref();
            let key = bytes.as_ptr() as usize;

            if !self.files.contains_key(&key) {
                let file = self
                    .loader
                    .CreateInMemoryFontFileReference(
                        &self.factory,
                        bytes.as_ptr().cast(),
                        bytes.len() as u32,
                        &windows_core::IUnknown::from(FontOwner(font_bytes.clone())),
                    )
                    .ok()?;
                self.files.insert(key, file);
            }

            let file = self.files[&key].clone();
            let (mut supported, mut file_type, mut face_type, mut count) = Default::default();
            file.Analyze(
                &mut supported,
                &mut file_type,
                Some(&mut face_type),
                &mut count,
            )
            .ok()?;

            let face = self
                .factory
                .CreateFontFace(
                    face_type,
                    &[Some(file)],
                    index,
                    DWRITE_FONT_SIMULATIONS_NONE,
                )
                .ok()?;

            match weight {
                Some(value) => {
                    let resource = face
                        .cast::<IDWriteFontFace5>()
                        .ok()?
                        .GetFontResource()
                        .ok()?;
                    resource
                        .CreateFontFace(
                            DWRITE_FONT_SIMULATIONS_NONE,
                            &[DWRITE_FONT_AXIS_VALUE {
                                axisTag: DWRITE_FONT_AXIS_TAG_WEIGHT,
                                value,
                            }],
                        )
                        .ok()?
                        .cast()
                        .ok()
                }
                None => Some(face),
            }
        }
    }
}

impl Default for DirectWriteRaster {
    fn default() -> DirectWriteRaster {
        DirectWriteRaster::new().unwrap()
    }
}

impl GlyphRaster for DirectWriteRaster {
    fn sync(&mut self, fonts: &Fonts) {
        self.outline.sync(fonts);
        for face in &fonts.faces[self.faces.len()..] {
            let loaded = self
                .load_face(&face.bytes, face.index, face.weight)
                .map(|face| {
                    let tables = std::sync::Arc::new(FaceTables::read(&face));
                    (face, tables)
                });
            self.faces.push(loaded);
        }
    }

    fn mask(&mut self, key: GlyphKey) -> &Mask {
        let Some((face, tables)) = &self.faces[key.face as usize] else {
            return self.outline.mask(key);
        };

        let factory = &self.factory;
        self.masks
            .entry(key)
            .or_insert_with(|| draw_glyph(factory, face, tables, key))
    }

    fn prepare(&mut self, keys: &[GlyphKey]) {
        let mut seen = FxHashSet::default();
        let mut missing = Vec::new();

        for &key in keys {
            if self.masks.contains_key(&key) || !seen.insert(key) {
                continue;
            }

            match &self.faces[key.face as usize] {
                Some((face, tables)) => missing.push((Shared(face.clone()), tables.clone(), key)),
                None => _ = self.outline.mask(key),
            }
        }

        let chunk_size = missing
            .len()
            .div_ceil(std::thread::available_parallelism().map_or(1, usize::from))
            .max(16);
        let factory = Shared(self.factory.clone());

        if missing.len() <= chunk_size {
            self.masks.extend(
                missing.iter().map(|(face, tables, key)| {
                    (*key, draw_glyph(&factory.0, &face.0, tables, *key))
                }),
            );
            return;
        }

        let drawn: Vec<Vec<(GlyphKey, Mask)>> = std::thread::scope(|scope| {
            let factory = &factory;
            let threads: Vec<_> = missing
                .chunks(chunk_size)
                .map(|part| {
                    scope.spawn(move || {
                        part.iter()
                            .map(|(face, tables, key)| {
                                (*key, draw_glyph(&factory.0, &face.0, tables, *key))
                            })
                            .collect()
                    })
                })
                .collect();
            threads
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .collect()
        });

        self.masks.extend(drawn.into_iter().flatten());
    }

    fn placement(&self) -> Placement {
        Placement::Chromium
    }

    fn upright_shift(&mut self, key: GlyphKey) -> f32 {
        if let Some(&shift) = self.upright_shifts.get(&key) {
            return shift;
        }

        let top = match &self.faces[key.face as usize] {
            Some((face, tables)) if tables.uses_ink_origin => unsafe {
                let glyph = key.id as u16;
                let mut metrics = DWRITE_GLYPH_METRICS::default();
                let mut font_metrics = DWRITE_FONT_METRICS::default();
                face.GetMetrics(&mut font_metrics);
                face.GetDesignGlyphMetrics(&glyph, 1, &mut metrics, false)
                    .ok()
                    .map(|()| {
                        (metrics.verticalOriginY - metrics.topSideBearing) as f32 * key.size as f32
                            / 64.0
                            / font_metrics.designUnitsPerEm as f32
                    })
            },
            _ => None,
        };

        let shift = top.map_or(0.0, |top| {
            let mask = self.mask(key);
            if mask.height == 0 {
                0.0
            } else {
                -mask.top as f32 - top
            }
        });
        self.upright_shifts.insert(key, shift);
        shift
    }

    fn gamma_tables(&self) -> Option<&GammaTables> {
        Some(&self.gamma_tables)
    }
}

struct Shared<T>(T);

unsafe impl<T> Send for Shared<T> {}
unsafe impl<T> Sync for Shared<T> {}

fn draw_glyph(
    factory: &IDWriteFactory5,
    face: &IDWriteFontFace,
    tables: &FaceTables,
    key: GlyphKey,
) -> Mask {
    unsafe {
        let glyph = key.id as u16;
        let size = key.size as f32 / 64.0;
        let run = DWRITE_GLYPH_RUN {
            fontFace: ManuallyDrop::new(Some(face.clone())),
            fontEmSize: size,
            glyphCount: 1,
            glyphIndices: &glyph,
            glyphAdvances: &0.0,
            ..Default::default()
        };

        let (dx, dy) = (key.subpixel_x as f32 / 4.0, key.subpixel_y as f32 / 4.0);
        let matrix = if key.sideways {
            DWRITE_MATRIX {
                m11: 0.0,
                m12: 1.0,
                m21: -1.0,
                m22: 0.0,
                dx,
                dy,
            }
        } else {
            DWRITE_MATRIX {
                m11: key.x_scale as f32 / 1024.0,
                m12: 0.0,
                m21: 0.0,
                m22: 1.0,
                dx,
                dy,
            }
        };

        let (rendering, measuring) = tables.modes(size);
        let factory: &IDWriteFactory = factory;
        let analyze = |rendering, texture_type| {
            let analysis = factory
                .CreateGlyphRunAnalysis(&run, 1.0, Some(&matrix), rendering, measuring, 0.0, 0.0)
                .unwrap();
            let bounds = analysis.GetAlphaTextureBounds(texture_type).unwrap();
            let (width, height) = if bounds.left < bounds.right && bounds.top < bounds.bottom {
                (
                    bounds.right.abs_diff(bounds.left),
                    bounds.bottom.abs_diff(bounds.top),
                )
            } else {
                (0, 0)
            };
            (analysis, bounds, width, height)
        };

        let (mut analysis, mut bounds, mut width, mut height) =
            analyze(rendering, DWRITE_TEXTURE_CLEARTYPE_3x1);
        let aliased = width == 0 || height == 0;
        if aliased {
            (analysis, bounds, width, height) =
                analyze(DWRITE_RENDERING_MODE_ALIASED, DWRITE_TEXTURE_ALIASED_1x1);
        }
        drop(ManuallyDrop::into_inner(run.fontFace));

        let mut coverage = vec![0; (width * height) as usize];
        if !coverage.is_empty() {
            if aliased {
                analysis
                    .CreateAlphaTexture(DWRITE_TEXTURE_ALIASED_1x1, &bounds, &mut coverage)
                    .unwrap();
                for value in &mut coverage {
                    *value = if *value & 0x80 != 0 { 255 } else { 0 };
                }
            } else {
                let mut rgb = vec![0u8; coverage.len() * 3];
                analysis
                    .CreateAlphaTexture(DWRITE_TEXTURE_CLEARTYPE_3x1, &bounds, &mut rgb)
                    .unwrap();
                for (out, pixel) in coverage.iter_mut().zip(rgb.as_chunks::<3>().0) {
                    *out = ((pixel[0] as u32 + pixel[1] as u32 + pixel[2] as u32) / 3) as u8;
                }
            }
        }

        Mask {
            left: bounds.left,
            top: bounds.top,
            width,
            height,
            coverage,
        }
    }
}

pub const MINCHO: &str = "yu mincho";
pub const GOTHIC: &str = "noto sans jp";
pub const SYSTEM_UI: &str = "segoe ui";
pub const MONOSPACE: &str = "consolas";
pub const PRIMARY_NAME_ID: skrifa::string::StringId = skrifa::string::StringId::FAMILY_NAME;
pub const LATIN_FAMILIES: (&str, &str) = ("Times New Roman", "Arial");
pub const FONT_DIRECTORIES: &[&str] = &["C:\\Windows\\Fonts"];
pub const ADJUSTED_ASCENT_FAMILIES: &[&str] = &[];

const CJK_SANS_SERIF: [&str; 5] = [
    "Microsoft YaHei",
    "Microsoft JhengHei",
    "Microsoft JhengHei",
    "Microsoft JhengHei",
    "Malgun Gothic",
];
const CJK_SERIF: [&str; 5] = [
    "SimSun",
    "Microsoft JhengHei",
    "Microsoft JhengHei",
    "Microsoft JhengHei",
    "Malgun Gothic",
];

struct SystemDirectWrite {
    factory: IDWriteFactory5,
    fallback: IDWriteFontFallback,
    collection: IDWriteFontCollection,
    font_set: IDWriteFontSet,
    loader: IDWriteInMemoryFontFileLoader,
    outline_files: RefCell<FxHashMap<usize, IDWriteFontFile>>,
}

thread_local! {
    static SYSTEM_DWRITE: Option<SystemDirectWrite> = (|| unsafe {
        let factory: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let mut collection = None;
        IDWriteFactory::GetSystemFontCollection(&factory, &mut collection, false).ok()?;
        let fallback = factory.GetSystemFontFallback().ok()?;
        let font_set = factory.GetSystemFontSet().ok()?;
        let loader = factory.CreateInMemoryFontFileLoader().ok()?;
        factory.RegisterFontFileLoader(&loader).ok()?;

        Some(SystemDirectWrite {
            factory,
            fallback,
            collection: collection?,
            font_set,
            loader,
            outline_files: RefCell::new(FxHashMap::default()),
        })
    })();
}

unsafe fn localized_string(strings: &IDWriteLocalizedStrings) -> Option<String> {
    unsafe {
        let (mut index, mut exists) = (0, false.into());
        strings
            .FindLocaleName(w!("en-us"), &mut index, &mut exists)
            .ok()?;

        let index = if exists.as_bool() { index } else { 0 };
        let mut name = vec![0; strings.GetStringLength(index).ok()? as usize + 1];
        strings.GetString(index, &mut name).ok()?;
        name.pop();

        Some(String::from_utf16_lossy(&name))
    }
}

pub fn postscript_family(name: &str) -> Option<String> {
    SYSTEM_DWRITE.with(|system| unsafe {
        let system = system.as_ref()?;
        let property_value = HSTRING::from(name);
        let property = DWRITE_FONT_PROPERTY {
            propertyId: DWRITE_FONT_PROPERTY_ID_POSTSCRIPT_NAME,
            propertyValue: PCWSTR(property_value.as_ptr()),
            localeName: PCWSTR::null(),
        };
        let matching = system.font_set.GetMatchingFonts2(&[property]).ok()?;
        if matching.GetFontCount() == 0 {
            return None;
        }

        for property_id in [
            DWRITE_FONT_PROPERTY_ID_WIN32_FAMILY_NAME,
            DWRITE_FONT_PROPERTY_ID_PREFERRED_FAMILY_NAME,
            DWRITE_FONT_PROPERTY_ID_FAMILY_NAME,
        ] {
            let (mut values, mut exists) = (None, false.into());
            if matching
                .GetPropertyValues3(0, property_id, &mut exists, &mut values)
                .is_ok()
                && exists.as_bool()
                && let Some(family) = values.as_ref().and_then(|v| localized_string(v))
            {
                return Some(family);
            }
        }

        None
    })
}

pub fn system_font(family: &str) -> Option<(String, String)> {
    SYSTEM_DWRITE.with(|system| unsafe {
        let system = system.as_ref()?;
        let (mut index, mut exists) = (0, false.into());
        system
            .collection
            .FindFamilyName(&HSTRING::from(family), &mut index, &mut exists)
            .ok()?;
        if !exists.as_bool() {
            return None;
        }

        let font_family = system.collection.GetFontFamily(index).ok()?;
        let font = font_family
            .GetFirstMatchingFont(
                DWRITE_FONT_WEIGHT_REGULAR,
                DWRITE_FONT_STRETCH_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
            )
            .ok()?;
        let face = font.CreateFontFace().ok()?;
        let mut file_count = 0;
        face.GetFiles(&mut file_count, None).ok()?;
        if file_count == 0 {
            return None;
        }

        let mut files = vec![None; file_count as usize];
        face.GetFiles(&mut file_count, Some(files.as_mut_ptr()))
            .ok()?;
        let file = files.into_iter().next().flatten()?;
        let loader: IDWriteLocalFontFileLoader = file.GetLoader().ok()?.cast().ok()?;
        let (mut ref_key, mut ref_key_size) = (std::ptr::null_mut(), 0);
        file.GetReferenceKey(&mut ref_key, &mut ref_key_size).ok()?;
        let path_len = loader
            .GetFilePathLengthFromKey(ref_key, ref_key_size)
            .ok()? as usize;
        let mut path_buf = vec![0u16; path_len + 1];
        loader
            .GetFilePathFromKey(ref_key, ref_key_size, &mut path_buf)
            .ok()?;
        path_buf.pop();
        let path = String::from_utf16_lossy(&path_buf);

        let (mut ps_strings, mut ps_exists) = (None, false.into());
        let postscript_name = font
            .GetInformationalStrings(
                DWRITE_INFORMATIONAL_STRING_POSTSCRIPT_NAME,
                &mut ps_strings,
                &mut ps_exists,
            )
            .ok()
            .filter(|()| ps_exists.as_bool())
            .and_then(|()| ps_strings.as_ref().and_then(|s| localized_string(s)))
            .unwrap_or_else(|| family.to_string());

        Some((path, postscript_name))
    })
}

pub fn system_fallback(
    primary_name: &str,
    weight: u16,
    text: &str,
    locale: Option<&str>,
) -> Option<(String, Option<String>)> {
    SYSTEM_DWRITE.with(|system| unsafe {
        let system = system.as_ref()?;

        let text: Vec<u16> = text.encode_utf16().collect();
        let locale: Vec<u16> = format!("{}\0", locale.unwrap_or("ja-JP"))
            .encode_utf16()
            .collect();
        let source: IDWriteTextAnalysisSource = TextAnalysisSource {
            text: &text,
            locale: &locale,
        }
        .into();
        let (mut length, mut font, mut scale) = (0, None, 1.0);
        let primary_name = if text.last() == Some(&0xFE0F) {
            "Segoe UI Emoji"
        } else {
            primary_name
        };

        system
            .fallback
            .MapCharacters(
                &source,
                0,
                text.len() as u32,
                &system.collection,
                &HSTRING::from(primary_name),
                DWRITE_FONT_WEIGHT(weight as i32),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                &mut length,
                &mut font,
                &mut scale,
            )
            .ok()?;

        let names = font?.GetFontFamily().ok()?.GetFamilyNames().ok()?;
        Some((localized_string(&names)?, None))
    })
}

pub fn cascade_families(primary_name: &str, ch: char, locale: Option<&str>) -> Vec<String> {
    let mut families = Vec::new();
    let mut buf = [0u8; 4];
    let text = ch.encode_utf8(&mut buf);

    for base in ["", primary_name] {
        if let Some((family, _)) = system_fallback(base, 400, text, locale)
            && !families
                .iter()
                .any(|f: &String| f.eq_ignore_ascii_case(&family))
        {
            families.push(family);
        }
    }

    SYSTEM_DWRITE.with(|system| unsafe {
        let Some(system) = system.as_ref() else {
            return;
        };

        for candidate in [
            "Yu Mincho",
            "Yu Gothic",
            "Meiryo",
            "MS Mincho",
            "MS Gothic",
            "SimSun",
            "SimSun-ExtB",
            "SimSun-ExtG",
            "MingLiU-ExtB",
            "MingLiU_HKSCS-ExtB",
            "Segoe UI Symbol",
            "Segoe UI Emoji",
        ] {
            if families.iter().any(|f| f.eq_ignore_ascii_case(candidate)) {
                continue;
            }
            let (mut index, mut exists) = (0, false.into());
            if system
                .collection
                .FindFamilyName(&HSTRING::from(candidate), &mut index, &mut exists)
                .is_ok()
                && exists.as_bool()
                && let Ok(family) = system.collection.GetFontFamily(index)
                && let Ok(font) = family.GetFirstMatchingFont(
                    DWRITE_FONT_WEIGHT_REGULAR,
                    DWRITE_FONT_STRETCH_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                )
                && font.HasCharacter(ch as u32).is_ok_and(|has| has.as_bool())
            {
                families.push(candidate.to_string());
            }
        }
    });

    families
}

pub fn cjk_families(lang: &str) -> Option<(&'static str, &'static str)> {
    let lang = lang.to_ascii_lowercase();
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

#[windows_core::implement(ID2D1SimplifiedGeometrySink)]
struct OutlineSink(RefCell<PathBuilder>);

impl ID2D1SimplifiedGeometrySink_Impl for OutlineSink_Impl {
    fn SetFillMode(&self, _: D2D1_FILL_MODE) {}

    fn SetSegmentFlags(&self, _: D2D1_PATH_SEGMENT) {}

    fn BeginFigure(&self, start_point: &Vector2, _: D2D1_FIGURE_BEGIN) {
        self.0.borrow_mut().move_to(start_point.X, -start_point.Y);
    }

    fn AddLines(&self, points: *const Vector2, points_count: u32) {
        let points = unsafe { std::slice::from_raw_parts(points, points_count as usize) };
        let mut builder = self.0.borrow_mut();
        for point in points {
            builder.line_to(point.X, -point.Y);
        }
    }

    fn AddBeziers(&self, beziers: *const D2D1_BEZIER_SEGMENT, beziers_count: u32) {
        let beziers = unsafe { std::slice::from_raw_parts(beziers, beziers_count as usize) };
        let mut builder = self.0.borrow_mut();
        for bezier in beziers {
            builder.cubic_to(
                bezier.point1.X,
                -bezier.point1.Y,
                bezier.point2.X,
                -bezier.point2.Y,
                bezier.point3.X,
                -bezier.point3.Y,
            );
        }
    }

    fn EndFigure(&self, figure_end: D2D1_FIGURE_END) {
        if figure_end == D2D1_FIGURE_END_CLOSED {
            self.0.borrow_mut().close();
        }
    }

    fn Close(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

pub fn outline(face: &Face, id: u32) -> Option<tiny_skia_path::Path> {
    SYSTEM_DWRITE.with(|system| unsafe {
        let system = system.as_ref()?;
        let bytes = (*face.bytes).as_ref();
        let key = bytes.as_ptr() as usize;
        let file = {
            let mut files = system.outline_files.borrow_mut();
            if !files.contains_key(&key) {
                let file = system
                    .loader
                    .CreateInMemoryFontFileReference(
                        &system.factory,
                        bytes.as_ptr().cast(),
                        bytes.len() as u32,
                        &windows_core::IUnknown::from(FontOwner(face.bytes.clone())),
                    )
                    .ok()?;
                files.insert(key, file);
            }
            files[&key].clone()
        };

        let (mut supported, mut file_type, mut face_type, mut count) = Default::default();
        file.Analyze(
            &mut supported,
            &mut file_type,
            Some(&mut face_type),
            &mut count,
        )
        .ok()?;
        let dwrite_face = system
            .factory
            .CreateFontFace(
                face_type,
                &[Some(file)],
                face.index,
                DWRITE_FONT_SIMULATIONS_NONE,
            )
            .ok()?;

        let glyph = id as u16;
        let sink_impl = OutlineSink(RefCell::new(PathBuilder::new()));
        let sink: ID2D1SimplifiedGeometrySink = sink_impl.into();
        dwrite_face
            .GetGlyphRunOutline(face.upem, &glyph, None, None, 1, false, false, &sink)
            .ok()?;
        let sink_impl: &OutlineSink = windows_core::AsImpl::as_impl(&sink);
        let builder = std::mem::take(&mut *sink_impl.0.borrow_mut());

        builder.finish()
    })
}

#[windows::core::implement(windows::Win32::Graphics::DirectWrite::IDWriteTextAnalysisSource)]
struct TextAnalysisSource<'a> {
    text: &'a [u16],
    locale: &'a [u16],
}

impl windows::Win32::Graphics::DirectWrite::IDWriteTextAnalysisSource_Impl
    for TextAnalysisSource_Impl<'_>
{
    fn GetTextAtPosition(
        &self,
        position: u32,
        text: *mut *mut u16,
        length: *mut u32,
    ) -> windows::core::Result<()> {
        let rest = self.text.get(position as usize..).unwrap_or_default();
        unsafe {
            *text = rest.as_ptr().cast_mut();
            *length = rest.len() as u32;
        }

        Ok(())
    }

    fn GetTextBeforePosition(
        &self,
        position: u32,
        text: *mut *mut u16,
        length: *mut u32,
    ) -> windows::core::Result<()> {
        let before = self.text.get(..position as usize).unwrap_or_default();
        unsafe {
            *text = before.as_ptr().cast_mut();
            *length = before.len() as u32;
        }

        Ok(())
    }

    fn GetParagraphReadingDirection(
        &self,
    ) -> windows::Win32::Graphics::DirectWrite::DWRITE_READING_DIRECTION {
        windows::Win32::Graphics::DirectWrite::DWRITE_READING_DIRECTION_LEFT_TO_RIGHT
    }

    fn GetLocaleName(
        &self,
        position: u32,
        length: *mut u32,
        locale: *mut *mut u16,
    ) -> windows::core::Result<()> {
        unsafe {
            *length = (self.text.len() as u32).saturating_sub(position);
            *locale = self.locale.as_ptr().cast_mut();
        }
        Ok(())
    }

    fn GetNumberSubstitution(
        &self,
        position: u32,
        length: *mut u32,
        substitution: windows::core::OutRef<
            '_,
            windows::Win32::Graphics::DirectWrite::IDWriteNumberSubstitution,
        >,
    ) -> windows::core::Result<()> {
        substitution.write(None)?;
        unsafe {
            *length = (self.text.len() as u32).saturating_sub(position);
        }
        Ok(())
    }
}

pub fn system_raster() -> Option<Box<dyn GlyphRaster>> {
    DirectWriteRaster::new().map(|raster| Box::new(raster) as Box<dyn GlyphRaster>)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directwrite_helpers_resolve_fonts_and_outlines() {
        assert_eq!(
            system_fallback("Segoe UI", 400, "漢", Some("zh-Hans")).map(|(family, _)| family),
            Some("Microsoft YaHei UI".to_string())
        );
        assert_eq!(
            system_fallback("Segoe UI", 400, "漢", Some("ko")).map(|(family, _)| family),
            Some("Malgun Gothic".to_string())
        );
        assert_eq!(
            system_fallback("Yu Mincho", 400, "𰻞", Some("ja")).map(|(family, _)| family),
            Some("SimSun-ExtG".to_string())
        );
        assert!(system_font("Segoe UI").is_some());
        assert_eq!(postscript_family("SegoeUI").as_deref(), Some("Segoe UI"));
        assert!(!cascade_families("Segoe UI", '𰻞', Some("ja")).is_empty());
        assert_eq!(cjk_families("zh-Hans"), Some(("SimSun", "Microsoft YaHei")));
        assert_eq!(cjk_families("ko"), Some(("Malgun Gothic", "Malgun Gothic")));
        assert_eq!(cjk_families("ja"), None);

        let mut fonts = Fonts::system();
        let stack = fonts.stack_id(&["segoe ui".into()], 400);
        let face_id = fonts.primary_face(stack);
        let glyph_id = fonts.faces[face_id as usize]
            .font
            .charmap()
            .map_unicode('A')
            .unwrap()
            .to_u32();
        let bounds = outline(&fonts.faces[face_id as usize], glyph_id)
            .and_then(|path| path.compute_tight_bounds());
        assert!(bounds.is_some_and(|rect| rect.width() > 0.0 && rect.height() > 0.0));
    }
}
