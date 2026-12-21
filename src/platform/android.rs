use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;

use super::Fallback;
use crate::paint::GlyphRaster;

pub const MINCHO: &str = "noto serif";
pub const GOTHIC: &str = "roboto";
pub const SYSTEM_UI: &str = "roboto";
pub const MONOSPACE: &str = "droid sans mono";
pub const PRIMARY_NAME_ID: skrifa::string::StringId = skrifa::string::StringId::FAMILY_NAME;
pub const LATIN_FAMILIES: (&str, &str) = ("serif", "sans-serif");
pub const FONT_DIRECTORIES: &[&str] = &["/system/fonts"];
pub const ADJUSTED_ASCENT_FAMILIES: &[&str] = &[];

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
    fn AFont_close(font: *mut c_void);
}

pub(crate) fn fallback(
    primary_name: &str,
    weight: u16,
    text: &str,
    locale: Option<&str>,
) -> Option<Fallback> {
    let family = match primary_name {
        "Noto Serif" | MINCHO => c"serif",
        "Droid Sans Mono" | MONOSPACE => c"monospace",
        _ => c"sans-serif",
    };
    let locale = CString::new(locale.filter(|s| !s.is_empty()).unwrap_or("ja-JP")).ok()?;
    let text: Vec<_> = text.encode_utf16().collect();
    if text.is_empty() {
        return None;
    }
    unsafe {
        let matcher = AFontMatcher_create();
        if matcher.is_null() {
            return None;
        }
        AFontMatcher_setStyle(matcher, weight.clamp(1, 1000), false);
        AFontMatcher_setLocales(matcher, locale.as_ptr());
        let font = AFontMatcher_match(
            matcher,
            family.as_ptr(),
            text.as_ptr(),
            text.len() as u32,
            ptr::null_mut(),
        );
        AFontMatcher_destroy(matcher);
        if font.is_null() {
            return None;
        }
        let file = AFont_getFontFilePath(font);
        if file.is_null() {
            AFont_close(font);
            return None;
        }
        let path = CStr::from_ptr(file).to_str().ok().map(str::to_owned);
        let index = AFont_getCollectionIndex(font);
        AFont_close(font);
        Some(Fallback::File(path?, index.try_into().ok()?))
    }
}

#[link(name = "jnigraphics")]
unsafe extern "C" {
    fn AImageDecoder_createFromBuffer(
        bytes: *const u8,
        length: usize,
        out: *mut *mut c_void,
    ) -> i32;
    fn AImageDecoder_delete(decoder: *mut c_void);
    fn AImageDecoder_getHeaderInfo(decoder: *const c_void) -> *const c_void;
    fn AImageDecoderHeaderInfo_getWidth(header: *const c_void) -> i32;
    fn AImageDecoderHeaderInfo_getHeight(header: *const c_void) -> i32;
    fn AImageDecoder_setAndroidBitmapFormat(decoder: *mut c_void, format: i32) -> i32;
    fn AImageDecoder_setUnpremultipliedRequired(decoder: *mut c_void, required: bool) -> i32;
    fn AImageDecoder_decodeImage(
        decoder: *mut c_void,
        pixels: *mut u8,
        stride: usize,
        length: usize,
    ) -> i32;
}

struct Decoder<'a> {
    handle: *mut c_void,
    _bytes: &'a [u8],
}

impl Drop for Decoder<'_> {
    fn drop(&mut self) {
        unsafe { AImageDecoder_delete(self.handle) }
    }
}

impl<'a> Decoder<'a> {
    fn new(bytes: &'a [u8]) -> Option<Self> {
        let mut handle = ptr::null_mut();
        if bytes.is_empty()
            || unsafe { AImageDecoder_createFromBuffer(bytes.as_ptr(), bytes.len(), &mut handle) }
                != 0
        {
            return None;
        }
        Some(Self {
            handle,
            _bytes: bytes,
        })
    }

    fn size(&self) -> Option<(u32, u32)> {
        unsafe {
            let header = AImageDecoder_getHeaderInfo(self.handle);
            let width = AImageDecoderHeaderInfo_getWidth(header);
            let height = AImageDecoderHeaderInfo_getHeight(header);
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
        if AImageDecoder_setAndroidBitmapFormat(decoder.handle, RGBA_8888) != 0
            || AImageDecoder_setUnpremultipliedRequired(decoder.handle, true) != 0
            || AImageDecoder_decodeImage(decoder.handle, pixels.as_mut_ptr(), stride, length) != 0
        {
            return None;
        }
    }
    image::RgbaImage::from_raw(width, height, pixels)
}

pub fn pixel_size(bytes: &[u8]) -> Option<(u32, u32)> {
    Decoder::new(bytes)?.size()
}

pub fn system_raster() -> Option<Box<dyn GlyphRaster>> {
    None
}
