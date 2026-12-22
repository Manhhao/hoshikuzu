#[cfg(all(target_os = "android", feature = "android-app"))]
mod android;
#[cfg(target_vendor = "apple")]
pub mod coretext;
#[cfg(windows)]
pub mod directwrite;
#[cfg(not(target_vendor = "apple"))]
mod harfrust;
#[cfg(not(any(
    target_vendor = "apple",
    windows,
    all(target_os = "android", feature = "android-app")
)))]
mod other;
#[cfg(windows)]
pub mod wic;

#[cfg(all(target_os = "android", feature = "android-app"))]
pub use android::{
    ADJUSTED_ASCENT_FAMILIES, FONT_DIRECTORIES, GOTHIC, LATIN_FAMILIES, MINCHO, MONOSPACE,
    PRIMARY_NAME_ID, SYSTEM_UI, decode_image, pixel_size, system_raster,
};
#[cfg(target_vendor = "apple")]
pub use coretext::{
    ADJUSTED_ASCENT_FAMILIES, FONT_DIRECTORIES, FontShaping, GOTHIC, LATIN_FAMILIES, MINCHO,
    MONOSPACE, PRIMARY_NAME_ID, SYSTEM_UI, cascade_families, cjk_families, decode_image, outline,
    pixel_size, postscript_family, system_fallback, system_font, system_raster,
};
#[cfg(windows)]
pub use directwrite::{
    ADJUSTED_ASCENT_FAMILIES, FONT_DIRECTORIES, GOTHIC, LATIN_FAMILIES, MINCHO, MONOSPACE,
    PRIMARY_NAME_ID, SYSTEM_UI, cascade_families, cjk_families, outline, postscript_family,
    system_fallback, system_font, system_raster,
};
#[cfg(not(target_vendor = "apple"))]
pub use harfrust::FontShaping;
#[cfg(not(any(
    target_vendor = "apple",
    windows,
    all(target_os = "android", feature = "android-app")
)))]
pub use other::{
    ADJUSTED_ASCENT_FAMILIES, FONT_DIRECTORIES, GOTHIC, LATIN_FAMILIES, MINCHO, MONOSPACE,
    PRIMARY_NAME_ID, SYSTEM_UI, decode_image, pixel_size, system_fallback, system_raster,
};
#[cfg(windows)]
pub use wic::{decode_image, pixel_size};

use crate::css::types::FontVariantNumeric;
use crate::font::{Face, FaceId};

#[cfg(not(target_vendor = "apple"))]
pub(crate) use harfrust::fallback_character;

#[cfg(target_vendor = "apple")]
pub(crate) fn fallback_character(_: char) -> Option<char> {
    None
}

#[cfg(all(target_os = "android", feature = "android-app"))]
pub(crate) use android::fallback;

#[cfg(not(all(target_os = "android", feature = "android-app")))]
pub(crate) fn fallback(
    primary_name: &str,
    weight: u16,
    text: &str,
    locale: Option<&str>,
) -> Option<Fallback> {
    let (family, postscript_name) = system_fallback(primary_name, weight, text, locale)?;
    Some(Fallback::Family(family, postscript_name))
}

#[allow(dead_code)]
pub(crate) enum Fallback {
    Family(String, Option<String>),
    File(String, u32),
}

#[cfg(target_vendor = "apple")]
pub(crate) use coretext::static_tracking;

pub type ShapedGlyph = (u32, u32, [f32; 4]);

#[derive(Clone, Copy)]
pub struct TextRun<'a> {
    pub face: &'a Face,
    pub face_id: FaceId,
    #[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
    pub size: f32,
    pub text: &'a str,
    #[cfg_attr(target_vendor = "apple", allow(dead_code))]
    pub locale: Option<&'a str>,
    pub is_vertical: bool,
    pub is_right_to_left: bool,
    pub kerns: bool,
    pub numeric: FontVariantNumeric,
}

#[cfg(not(any(target_vendor = "apple", windows)))]
pub fn postscript_family(_: &str) -> Option<String> {
    None
}

#[cfg(not(any(target_vendor = "apple", windows)))]
pub fn system_font(_: &str) -> Option<(String, String)> {
    None
}

#[cfg(not(any(target_vendor = "apple", windows)))]
pub fn cascade_families(_: &str, _: char, _: Option<&str>) -> Vec<String> {
    Vec::new()
}

#[cfg(not(any(target_vendor = "apple", windows)))]
pub fn cjk_families(_: &str) -> Option<(&'static str, &'static str)> {
    None
}

#[cfg(not(any(target_vendor = "apple", windows)))]
pub fn outline(_: &Face, _: u32) -> Option<tiny_skia_path::Path> {
    None
}
