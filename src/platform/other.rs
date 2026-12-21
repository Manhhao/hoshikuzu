use crate::paint::GlyphRaster;

pub const MINCHO: &str = "noto serif cjk jp";
pub const GOTHIC: &str = "noto sans cjk jp";
pub const SYSTEM_UI: &str = "noto sans cjk jp";
pub const MONOSPACE: &str = "noto sans mono";
pub const PRIMARY_NAME_ID: skrifa::string::StringId = skrifa::string::StringId::FAMILY_NAME;
pub const LATIN_FAMILIES: (&str, &str) = ("serif", "sans-serif");
pub const FONT_DIRECTORIES: &[&str] = &[];
pub const ADJUSTED_ASCENT_FAMILIES: &[&str] = &[];

pub fn system_fallback(
    _: &str,
    _: u16,
    _: &str,
    _: Option<&str>,
) -> Option<(String, Option<String>)> {
    None
}

pub fn decode_image(_: &[u8]) -> Option<image::RgbaImage> {
    None
}

pub fn pixel_size(_: &[u8]) -> Option<(u32, u32)> {
    None
}

pub fn system_raster() -> Option<Box<dyn GlyphRaster>> {
    None
}
