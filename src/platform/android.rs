use std::ffi::{CStr, CString, c_char, c_void};
use std::fs::File;
use std::ptr;
use std::sync::{LazyLock, Mutex};

use rustc_hash::{FxHashMap, FxHashSet};
use skrifa::string::StringId;
use skrifa::{FontRef, MetadataProvider};

use crate::font::Face;
use crate::paint::GlyphRaster;

#[link(name = "android")]
unsafe extern "C" {
    fn AFontMatcher_create() -> *mut c_void;
    fn AFontMatcher_destroy(matcher: *mut c_void);
    fn AFontMatcher_setStyle(matcher: *mut c_void, weight: u16, italic: bool);
    fn AFontMatcher_setLocales(matcher: *mut c_void, locales: *const c_char);
    fn AFontMatcher_match(
        matcher: *const c_void,
        family: *const c_char,
        text: *const u16,
        length: u32,
        run: *mut u32,
    ) -> *mut c_void;
    fn AFont_getFontFilePath(font: *const c_void) -> *const c_char;
    fn AFont_getCollectionIndex(font: *const c_void) -> usize;
    fn AFont_getWeight(font: *const c_void) -> u16;
    fn AFont_close(font: *mut c_void);
    fn ASystemFontIterator_open() -> *mut c_void;
    fn ASystemFontIterator_next(iterator: *mut c_void) -> *mut c_void;
    fn ASystemFontIterator_close(iterator: *mut c_void);
}

#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: i32) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlclose(library: *mut c_void) -> i32;
}

struct DecoderApi {
    create: unsafe extern "C" fn(*const u8, usize, *mut *mut c_void) -> i32,
    delete: unsafe extern "C" fn(*mut c_void),
    header: unsafe extern "C" fn(*const c_void) -> *const c_void,
    width: unsafe extern "C" fn(*const c_void) -> i32,
    height: unsafe extern "C" fn(*const c_void) -> i32,
    set_format: unsafe extern "C" fn(*mut c_void, i32) -> i32,
    set_unpremultiplied: unsafe extern "C" fn(*mut c_void, bool) -> i32,
    decode: unsafe extern "C" fn(*mut c_void, *mut u8, usize, usize) -> i32,
}

// AImageDecoder was added in API 30. Direct imports prevent the entire
// library from loading on API 29, even when no image needs this decoder.
static DECODER_API: LazyLock<Option<DecoderApi>> = LazyLock::new(|| {
    const RTLD_NOW: i32 = 2;
    let library = unsafe { dlopen(c"libjnigraphics.so".as_ptr(), RTLD_NOW) };
    if library.is_null() {
        return None;
    }

    macro_rules! symbol {
        ($name:literal) => {{
            let address = unsafe { dlsym(library, $name.as_ptr()) };
            if address.is_null() {
                unsafe { dlclose(library) };
                return None;
            }
            // The signatures match android/imagedecoder.h. Keep the library
            // open for the lifetime of the completed table.
            unsafe { std::mem::transmute::<*mut c_void, _>(address) }
        }};
    }

    Some(DecoderApi {
        create: symbol!(c"AImageDecoder_createFromBuffer"),
        delete: symbol!(c"AImageDecoder_delete"),
        header: symbol!(c"AImageDecoder_getHeaderInfo"),
        width: symbol!(c"AImageDecoderHeaderInfo_getWidth"),
        height: symbol!(c"AImageDecoderHeaderInfo_getHeight"),
        set_format: symbol!(c"AImageDecoder_setAndroidBitmapFormat"),
        set_unpremultiplied: symbol!(c"AImageDecoder_setUnpremultipliedRequired"),
        decode: symbol!(c"AImageDecoder_decodeImage"),
    })
});

struct Decoder<'a> {
    api: &'static DecoderApi,
    handle: *mut c_void,
    _bytes: &'a [u8],
}

impl Drop for Decoder<'_> {
    fn drop(&mut self) {
        unsafe { (self.api.delete)(self.handle) }
    }
}

impl<'a> Decoder<'a> {
    fn new(bytes: &'a [u8]) -> Option<Self> {
        if bytes.is_empty() {
            return None;
        }
        let api = DECODER_API.as_ref()?;
        let mut handle = ptr::null_mut();
        if unsafe { (api.create)(bytes.as_ptr(), bytes.len(), &mut handle) } != 0 {
            return None;
        }
        Some(Self {
            api,
            handle,
            _bytes: bytes,
        })
    }

    fn size(&self) -> Option<(u32, u32)> {
        unsafe {
            let header = (self.api.header)(self.handle);
            let width = (self.api.width)(header);
            let height = (self.api.height)(header);
            (width > 0 && height > 0).then_some((width as u32, height as u32))
        }
    }
}

pub fn decode_image(bytes: &[u8]) -> Option<image::RgbaImage> {
    const RGBA_8888: i32 = 1;
    let decoder = Decoder::new(bytes)?;
    let (width, height) = decoder.size()?;
    let stride = (width as usize).checked_mul(4)?;
    let length = stride.checked_mul(height as usize)?;
    if length > 256 * 1024 * 1024 {
        return None;
    }
    let mut pixels = vec![0u8; length];
    unsafe {
        if (decoder.api.set_format)(decoder.handle, RGBA_8888) != 0
            || (decoder.api.set_unpremultiplied)(decoder.handle, true) != 0
            || (decoder.api.decode)(decoder.handle, pixels.as_mut_ptr(), stride, length) != 0
        {
            return None;
        }
    }
    image::RgbaImage::from_raw(width, height, pixels)
}

pub fn pixel_size(bytes: &[u8]) -> Option<(u32, u32)> {
    Decoder::new(bytes)?.size()
}

pub const MINCHO: &str = "noto serif";
pub const GOTHIC: &str = "roboto";
pub const SYSTEM_UI: &str = "roboto";
pub const MONOSPACE: &str = "droid sans mono";
pub const PRIMARY_NAME_ID: StringId = StringId::FAMILY_NAME;
pub const LATIN_FAMILIES: (&str, &str) = ("serif", "sans-serif");
pub const FONT_DIRECTORIES: &[&str] = &["/system/fonts"];
pub const ADJUSTED_ASCENT_FAMILIES: &[&str] = &[];

type FontFile = (String, u32);

struct SystemFont(*mut c_void);

impl Drop for SystemFont {
    fn drop(&mut self) {
        unsafe { AFont_close(self.0) }
    }
}

impl SystemFont {
    fn matching(family: &CStr, weight: u16, text: &str, locale: Option<&str>) -> Option<Self> {
        let locale = CString::new(
            locale
                .filter(|locale| !locale.is_empty())
                .unwrap_or("ja-JP"),
        )
        .ok()?;
        let text: Vec<u16> = text.encode_utf16().collect();
        let font = unsafe {
            let matcher = AFontMatcher_create();
            AFontMatcher_setStyle(matcher, weight, false);
            AFontMatcher_setLocales(matcher, locale.as_ptr());
            let font = AFontMatcher_match(
                matcher,
                family.as_ptr(),
                text.as_ptr(),
                text.len() as u32,
                ptr::null_mut(),
            );
            AFontMatcher_destroy(matcher);
            font
        };

        (!font.is_null()).then_some(SystemFont(font))
    }

    fn file(&self) -> Option<FontFile> {
        unsafe {
            let path = CStr::from_ptr(AFont_getFontFilePath(self.0));
            let index = AFont_getCollectionIndex(self.0) as u32;
            Some((path.to_str().ok()?.to_string(), index))
        }
    }

    fn weight(&self) -> u16 {
        unsafe { AFont_getWeight(self.0) }
    }
}

struct FontNames {
    family: String,
    postscript_name: String,
}

impl FontNames {
    fn read((path, index): &FontFile) -> Option<FontNames> {
        let file = unsafe { memmap2::Mmap::map(&File::open(path).ok()?).ok()? };
        let font = FontRef::from_index(&file, *index).ok()?;
        let name = |id| Some(font.localized_strings(id).english_or_first()?.to_string());

        let is_scanned = FONT_DIRECTORIES
            .iter()
            .any(|directory| path.starts_with(directory));
        let typographic_family = is_scanned
            .then(|| name(StringId::TYPOGRAPHIC_FAMILY_NAME))
            .flatten();

        Some(FontNames {
            family: typographic_family.or_else(|| name(StringId::FAMILY_NAME))?,
            postscript_name: name(StringId::POSTSCRIPT_NAME)?,
        })
    }
}

struct InstalledFont {
    path: String,
    weight: u16,
    names: FontNames,
}

static INSTALLED_FONTS: LazyLock<Vec<InstalledFont>> = LazyLock::new(|| unsafe {
    let mut fonts = Vec::new();
    let mut seen = FxHashSet::default();
    let iterator = ASystemFontIterator_open();

    loop {
        let font = ASystemFontIterator_next(iterator);
        if font.is_null() {
            break;
        }
        let font = SystemFont(font);
        let Some(file) = font.file().filter(|file| seen.insert(file.clone())) else {
            continue;
        };
        if let Some(names) = FontNames::read(&file) {
            fonts.push(InstalledFont {
                path: file.0,
                weight: font.weight(),
                names,
            });
        }
    }

    ASystemFontIterator_close(iterator);
    fonts
});

static FILE_FAMILIES: LazyLock<Mutex<FxHashMap<FontFile, Option<String>>>> =
    LazyLock::new(Mutex::default);

fn matching_family(
    generic_family: &CStr,
    weight: u16,
    text: &str,
    locale: Option<&str>,
) -> Option<String> {
    let file = SystemFont::matching(generic_family, weight, text, locale)?.file()?;
    let mut families = FILE_FAMILIES.lock().unwrap();
    if let Some(family) = families.get(&file) {
        return family.clone();
    }

    let family = FontNames::read(&file).map(|names| names.family);
    families.insert(file, family.clone());
    family
}

pub fn postscript_family(name: &str) -> Option<String> {
    INSTALLED_FONTS
        .iter()
        .find(|font| font.names.postscript_name.eq_ignore_ascii_case(name))
        .map(|font| font.names.family.clone())
}

pub fn system_font(family: &str) -> Option<(String, String)> {
    INSTALLED_FONTS
        .iter()
        .filter(|font| font.names.family.eq_ignore_ascii_case(family))
        .min_by_key(|font| font.weight.abs_diff(400))
        .map(|font| (font.path.clone(), font.names.postscript_name.clone()))
}

pub fn system_fallback(
    primary_name: &str,
    weight: u16,
    text: &str,
    locale: Option<&str>,
) -> Option<(String, Option<String>)> {
    let generic_family = match primary_name.to_ascii_lowercase().as_str() {
        MINCHO => c"serif",
        MONOSPACE => c"monospace",
        _ => c"sans-serif",
    };

    Some((matching_family(generic_family, weight, text, locale)?, None))
}

pub fn cascade_families(_: &str, ch: char, locale: Option<&str>) -> Vec<String> {
    let mut buf = [0u8; 4];
    let text = ch.encode_utf8(&mut buf);

    [c"serif", c"sans-serif"]
        .into_iter()
        .filter_map(|generic_family| matching_family(generic_family, 400, text, locale))
        .collect()
}

pub fn cjk_families(_: &str) -> Option<(&'static str, &'static str)> {
    None
}

pub fn outline(_: &Face, _: u32) -> Option<tiny_skia_path::Path> {
    None
}

pub fn system_raster() -> Option<Box<dyn GlyphRaster>> {
    None
}
