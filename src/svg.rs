use std::borrow::Cow;
use std::sync::{Arc, LazyLock, OnceLock};

use fontique::Blob;
use quick_xml::{Reader, events::Event};
use usvg::fontdb;

use crate::font::Fonts;
use crate::paint::{Canvas, Extend, Gradient, GradientShape, ImagePaint, Mask, Paint};
use crate::pictures;
use crate::platform::{FONT_DIRECTORIES, GOTHIC, MINCHO};

fn set_default_families(db: &mut fontdb::Database, sans: &str, serif: &str) {
    let family = |name: &str| {
        db.faces()
            .flat_map(|face| &face.families)
            .map(|family| family.0.clone())
            .find(|family| family.to_lowercase() == name)
    };
    let (sans, serif) = (family(sans), family(serif));
    if let Some(sans) = sans {
        db.set_sans_serif_family(sans);
    }
    if let Some(serif) = serif {
        db.set_serif_family(serif);
    }
}

static SYSTEM_FONTS: LazyLock<Arc<fontdb::Database>> = LazyLock::new(|| {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    for directory in FONT_DIRECTORIES {
        db.load_fonts_dir(directory);
    }
    set_default_families(&mut db, GOTHIC, MINCHO);
    Arc::new(db)
});

static SYSTEM_RESOLVER: LazyLock<usvg::FontdbResolver> =
    LazyLock::new(|| usvg::FontdbResolver::new(|| SYSTEM_FONTS.clone()));

#[derive(Clone, Default)]
pub(crate) struct SvgFonts {
    sources: Vec<(Blob<u8>, Option<String>)>,
    cache: OnceLock<Arc<SvgResolver>>,
}

struct SvgResolver {
    font: usvg::FontdbResolver,
    options: usvg::Options,
}

impl SvgFonts {
    pub fn add(&mut self, data: &Blob<u8>, family: Option<&str>) {
        self.sources.push((data.clone(), family.map(str::to_owned)));
        self.cache.take();
    }

    fn resolver(&self, fonts: &Fonts) -> &SvgResolver {
        self.cache.get_or_init(|| {
            let sources = self.sources.clone();
            let system = fonts.has_system_fonts;
            let (sans, serif) = (fonts.gothic(), fonts.mincho());
            Arc::new(SvgResolver {
                font: usvg::FontdbResolver::new(move || {
                    let mut db = if system {
                        SYSTEM_FONTS.as_ref().clone()
                    } else {
                        fontdb::Database::new()
                    };
                    for (data, name) in sources {
                        let bytes = data.into_raw_parts().0;
                        let ids = db.load_font_source(fontdb::Source::Binary(bytes));
                        if let Some(name) = name {
                            for id in ids {
                                let mut info = db.face(id).unwrap().clone();
                                db.remove_face(id);
                                info.families =
                                    vec![(name.clone(), fontdb::Language::English_UnitedStates)];
                                db.push_face_info(info);
                            }
                        }
                    }
                    set_default_families(&mut db, sans, serif);
                    db
                }),
                options: usvg::Options {
                    style_sheet: self.instance_styles(fonts),
                    ..Default::default()
                },
            })
        })
    }

    fn instance_styles(&self, fonts: &Fonts) -> Option<String> {
        let mut css = String::new();
        for (data, family) in &self.sources {
            let (Some(name), Some(axes)) = (family, fonts.instances.get(&data.id())) else {
                continue;
            };
            let settings: Vec<_> = axes
                .iter()
                .filter(|(tag, value)| {
                    value.is_finite() && tag.iter().all(u8::is_ascii_alphanumeric)
                })
                .map(|(tag, value)| format!("'{}' {value}", String::from_utf8_lossy(tag)))
                .collect();
            if !settings.is_empty() {
                css.push_str("[font-family=");
                cssparser::serialize_string(name, &mut css).unwrap();
                css.push_str("] { font-variation-settings: ");
                css.push_str(&settings.join(", "));
                css.push_str("; }\n");
            }
        }
        (!css.is_empty()).then_some(css)
    }
}

pub(crate) fn svg_prefix(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    bytes
        .iter()
        .find(|b| !b.is_ascii_whitespace())
        .is_none_or(|b| *b == b'<')
}

struct DefaultAttribute<'a> {
    element: &'a str,
    name: &'a str,
    quoted_value: Option<&'a str>,
}

pub(crate) fn add_default_attributes(bytes: &[u8]) -> Cow<'_, [u8]> {
    std::str::from_utf8(bytes)
        .ok()
        .filter(|text| text.contains("<!ATTLIST"))
        .and_then(with_default_attributes)
        .map_or(Cow::Borrowed(bytes), |text| Cow::Owned(text.into_bytes()))
}

fn with_default_attributes(text: &str) -> Option<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut reader = Reader::from_str(text);
    let mut defaults = Vec::new();
    let mut out = String::with_capacity(text.len());

    loop {
        let start = reader.buffer_position() as usize;
        let event = reader.read_event().ok()?;
        let raw = &text[start..reader.buffer_position() as usize];
        match event {
            Event::Eof => return Some(out),
            Event::DocType(_) => {
                defaults = default_attributes(raw);
                out.push_str(raw);
            }
            Event::Start(tag) | Event::Empty(tag) => {
                let element = tag.name().into_inner();
                let (name, attributes) = raw.split_at("<".len() + element.len());
                out.push_str(name);
                for default in defaults.iter().filter(|default| default.element == element) {
                    if let Some(value) = default.quoted_value
                        && tag.try_get_attribute(default.name).ok()?.is_none()
                    {
                        out.push_str(&format!(" {}={value}", default.name));
                    }
                }
                out.push_str(attributes);
            }
            _ => out.push_str(raw),
        }
    }
}

fn default_attributes(doctype: &str) -> Vec<DefaultAttribute<'_>> {
    let mut defaults = Vec::new();
    let mut rest = &doctype["<!DOCTYPE".len()..];
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        let end = if rest.starts_with("<!--") {
            rest.find("-->")
        } else if rest.starts_with("<?") {
            rest.find("?>")
        } else {
            declaration_end(rest)
        };
        let Some(end) = end else {
            break;
        };

        if let Some(declaration) = rest[..end].strip_prefix("<!ATTLIST") {
            read_attribute_list(declaration, &mut defaults);
        }
        rest = &rest[end..];
    }

    defaults
}

fn declaration_end(declaration: &str) -> Option<usize> {
    let mut quote = None;
    declaration.find(|ch| {
        match quote {
            Some(open) if ch == open => quote = None,
            None if matches!(ch, '"' | '\'') => quote = Some(ch),
            _ => {}
        }
        quote.is_none() && ch == '>'
    })
}

fn read_attribute_list<'a>(
    mut declaration: &'a str,
    defaults: &mut Vec<DefaultAttribute<'a>>,
) -> Option<()> {
    let element = next_token(&mut declaration)?;
    loop {
        let name = next_token(&mut declaration)?;
        if next_token(&mut declaration)? == "NOTATION" {
            next_token(&mut declaration)?;
        }
        let mut value = next_token(&mut declaration)?;
        if value == "#FIXED" {
            value = next_token(&mut declaration)?;
        }

        let is_declared = defaults
            .iter()
            .any(|default| default.element == element && default.name == name);
        if !is_declared {
            defaults.push(DefaultAttribute {
                element,
                name,
                quoted_value: value.starts_with(['"', '\'']).then_some(value),
            });
        }
    }
}

fn next_token<'a>(rest: &mut &'a str) -> Option<&'a str> {
    let text = rest.trim_start();
    let end = match text.chars().next()? {
        quote @ ('"' | '\'') => text[1..].find(quote)? + 2,
        '(' => text.find(')')? + 1,
        _ => text
            .find(|ch: char| ch.is_ascii_whitespace())
            .unwrap_or(text.len()),
    };
    let (token, after) = text.split_at(end);
    *rest = after;
    Some(token)
}

pub(crate) fn document(bytes: &[u8]) -> Option<usvg::roxmltree::Document<'_>> {
    use usvg::roxmltree::{Document, ParsingOptions};
    let options = ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let doc = Document::parse_with_options(std::str::from_utf8(bytes).ok()?, options).ok()?;
    (doc.root_element().tag_name().name() == "svg").then_some(doc)
}

pub(crate) fn parse(
    bytes: &[u8],
    fonts: Option<&Fonts>,
    read_image: impl Fn(&str) -> Option<Vec<u8>> + Send + Sync,
) -> Result<usvg::Tree, usvg::Error> {
    let mut resolvers = usvg::Resolvers::default();
    resolvers.image_href.resolve_string = Box::new(|href, options, resolvers| {
        let data = Arc::new(read_image(href)?);
        (resolvers.image_href.resolve_data)("text/plain", data, options, resolvers)
    });
    let default_options = usvg::Options::default();
    let options = match fonts {
        Some(fonts)
            if !fonts.has_system_fonts
                || !fonts.svg.sources.is_empty()
                || fonts.gothic() != GOTHIC
                || fonts.mincho() != MINCHO =>
        {
            let resolver = fonts.svg.resolver(fonts);
            resolvers.font = &resolver.font;
            &resolver.options
        }
        _ => {
            resolvers.font = &*SYSTEM_RESOLVER;
            &default_options
        }
    };
    usvg::Tree::from_data(&add_default_attributes(bytes), options, &resolvers)
}

#[cfg(feature = "books")]
pub(crate) fn decode(
    bytes: &[u8],
    side: u32,
    read_image: impl Fn(&str) -> Option<Vec<u8>> + Send + Sync,
) -> Option<image::RgbaImage> {
    let tree = parse(bytes, None, read_image).ok()?;
    let size = tree.size();
    let scale = (side as f32 / size.width().max(size.height())).min(1.0);
    let (width, height) = (
        (size.width() * scale).ceil() as u32,
        (size.height() * scale).ceil() as u32,
    );
    let mut canvas = render_usvg(&tree, zeno::Transform::scale(scale, scale), width, height);
    for pixel in canvas.pixels.as_chunks_mut::<4>().0 {
        let alpha = pixel[3] as u32;
        if alpha > 0 && alpha < 255 {
            for channel in &mut pixel[..3] {
                *channel = ((*channel as u32 * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    image::RgbaImage::from_raw(width, height, canvas.pixels)
}

pub(crate) fn premultiplied(image: image::RgbaImage) -> Canvas {
    let (width, height) = image.dimensions();
    let mut pixels = image.into_raw();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = pixel[3] as u32;
        for channel in &mut pixel[..3] {
            *channel = ((*channel as u32 * alpha + 127) / 255) as u8;
        }
    }

    Canvas::with_pixels(width, height, 4, pixels)
}

pub fn render_usvg(
    tree: &usvg::Tree,
    transform: zeno::Transform,
    width: u32,
    height: u32,
) -> Canvas {
    let mut canvas = Canvas::transparent(width, height, 4);
    draw_group(tree.root(), transform, &mut canvas);
    canvas
}

fn transform_of(t: usvg::Transform) -> zeno::Transform {
    zeno::Transform::new(t.sx, t.ky, t.kx, t.sy, t.tx, t.ty)
}

fn transformed(path: &tiny_skia_path::Path, transform: zeno::Transform) -> Vec<zeno::Command> {
    let point = |p: tiny_skia_path::Point| transform.transform_point(zeno::Point::new(p.x, p.y));
    path.segments()
        .map(|segment| match segment {
            tiny_skia_path::PathSegment::MoveTo(p) => zeno::Command::MoveTo(point(p)),
            tiny_skia_path::PathSegment::LineTo(p) => zeno::Command::LineTo(point(p)),
            tiny_skia_path::PathSegment::QuadTo(a, p) => zeno::Command::QuadTo(point(a), point(p)),
            tiny_skia_path::PathSegment::CubicTo(a, b, p) => {
                zeno::Command::CurveTo(point(a), point(b), point(p))
            }
            tiny_skia_path::PathSegment::Close => zeno::Command::Close,
        })
        .collect()
}

fn collect_clip_path(
    group: &usvg::Group,
    transform: zeno::Transform,
    out: &mut Vec<zeno::Command>,
) {
    let transform = transform_of(group.transform()).then(&transform);
    for child in group.children() {
        match child {
            usvg::Node::Group(group) => collect_clip_path(group, transform, out),
            usvg::Node::Path(path) => out.extend(transformed(path.data(), transform)),
            usvg::Node::Text(text) => collect_clip_path(text.flattened(), transform, out),
            usvg::Node::Image(_) => {}
        }
    }
}

fn mask_coverage(mask: &usvg::Mask, transform: zeno::Transform, canvas: &Canvas) -> Mask {
    let mut layer = Canvas::transparent(canvas.width, canvas.height, 4);
    let rect = mask.rect();
    let bounds = tiny_skia_path::PathBuilder::from_rect(rect.to_rect());
    let clip = layer
        .mask(&transformed(&bounds, transform), FILL)
        .unwrap_or_default();
    layer.push_clip(&clip);
    draw_group(mask.root(), transform, &mut layer);
    layer.pop_clip();

    let coverage = layer
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| match mask.kind() {
            usvg::MaskType::Alpha => p[3],
            usvg::MaskType::Luminance => {
                let luma = 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32;
                luma.round().clamp(0.0, 255.0) as u8
            }
        })
        .collect();
    Mask {
        left: 0,
        top: 0,
        width: canvas.width,
        height: canvas.height,
        coverage,
    }
}

const FILL: zeno::Style = zeno::Style::Fill(zeno::Fill::NonZero);

fn draw_group(group: &usvg::Group, parent: zeno::Transform, canvas: &mut Canvas) {
    let transform = transform_of(group.transform()).then(&parent);
    let mut clips = 0;
    let mut current_clip = group.clip_path();
    while let Some(clip) = current_clip {
        let mut commands = Vec::new();
        let clip_transform = transform_of(clip.transform()).then(&transform);
        collect_clip_path(clip.root(), clip_transform, &mut commands);
        let mask = canvas.mask(&commands, FILL).unwrap_or_default();
        canvas.push_clip(&mask);
        clips += 1;
        current_clip = clip.clip_path();
    }

    if let Some(mask) = group.mask() {
        let coverage = mask_coverage(mask, transform, canvas);
        canvas.push_clip(&coverage);
        clips += 1;
    }

    let opacity = group.opacity().get();
    if opacity < 1.0 {
        let mut layer = Canvas::transparent(canvas.width, canvas.height, canvas.channels);
        draw_children(group, transform, &mut layer);
        let paint = Paint::Image(ImagePaint {
            image: &layer,
            transform: zeno::Transform::IDENTITY,
            smooth: false,
            opacity,
            tint: None,
        });
        canvas.fill_rect((0.0, 0.0, layer.width as f32, layer.height as f32), &paint);
    } else {
        draw_children(group, transform, canvas);
    }

    for _ in 0..clips {
        canvas.pop_clip();
    }
}

fn draw_children(group: &usvg::Group, transform: zeno::Transform, canvas: &mut Canvas) {
    for child in group.children() {
        match child {
            usvg::Node::Group(group) => draw_group(group, transform, canvas),
            usvg::Node::Path(path) => draw_path(path, transform, canvas),
            usvg::Node::Text(text) => draw_group(text.flattened(), transform, canvas),
            usvg::Node::Image(image) => draw_image(image, transform, canvas),
        }
    }
}

fn draw_image(image: &usvg::Image, transform: zeno::Transform, canvas: &mut Canvas) {
    if !image.is_visible() {
        return;
    }

    match image.kind() {
        usvg::ImageKind::SVG(tree) => draw_group(tree.root(), transform, canvas),
        usvg::ImageKind::JPEG(data)
        | usvg::ImageKind::PNG(data)
        | usvg::ImageKind::GIF(data)
        | usvg::ImageKind::WEBP(data) => {
            let target = image.size();
            let width = target.width() * transform.xx.hypot(transform.xy);
            let height = target.height() * transform.yx.hypot(transform.yy);
            let side = width.max(height).ceil() as u32;
            let Some(decoded) = pictures::decode(data, side) else {
                return;
            };
            let decoded = premultiplied(decoded);
            let (width, height) = (decoded.width as f32, decoded.height as f32);
            let placed = zeno::Transform::scale(target.width() / width, target.height() / height)
                .then(&transform);
            let Some(bounds) = tiny_skia_path::Rect::from_xywh(0.0, 0.0, width, height) else {
                return;
            };
            let outline = transformed(&tiny_skia_path::PathBuilder::from_rect(bounds), placed);
            let paint = Paint::Image(ImagePaint {
                image: &decoded,
                transform: placed,
                smooth: true,
                opacity: 1.0,
                tint: None,
            });
            if let Some(mask) = canvas.mask(&outline, FILL) {
                canvas.fill(&mask, (0, 0), &paint);
            }
        }
    }
}

fn gradient_stops(stops: &[usvg::Stop], opacity: f32) -> Vec<(f32, [u8; 4])> {
    stops
        .iter()
        .map(|stop| {
            let rgb = stop.color();
            let alpha = (stop.opacity().get() * opacity * 255.0)
                .round()
                .clamp(0.0, 255.0) as u8;
            (stop.offset().get(), [rgb.red, rgb.green, rgb.blue, alpha])
        })
        .collect()
}

fn spread_extend(method: usvg::SpreadMethod) -> Extend {
    match method {
        usvg::SpreadMethod::Pad => Extend::Pad,
        usvg::SpreadMethod::Reflect => Extend::Reflect,
        usvg::SpreadMethod::Repeat => Extend::Repeat,
    }
}

fn fill_with(
    canvas: &mut Canvas,
    mask: &Mask,
    paint: &usvg::Paint,
    opacity: f32,
    transform: zeno::Transform,
) {
    let gradient = match paint {
        usvg::Paint::Color(rgb) => {
            let alpha = (opacity * 255.0).round().clamp(0.0, 255.0) as u8;
            let color = [rgb.red, rgb.green, rgb.blue, alpha];
            return canvas.fill(mask, (0, 0), &Paint::Color(color));
        }
        usvg::Paint::LinearGradient(gradient) => Gradient {
            shape: GradientShape::Linear {
                start: (gradient.x1(), gradient.y1()),
                end: (gradient.x2(), gradient.y2()),
            },
            stops: gradient_stops(gradient.stops(), opacity),
            extend: spread_extend(gradient.spread_method()),
            transform: transform_of(gradient.transform()).then(&transform),
        },
        usvg::Paint::RadialGradient(gradient) => Gradient {
            shape: GradientShape::Radial {
                focus: (gradient.fx(), gradient.fy()),
                center: (gradient.cx(), gradient.cy()),
                radius: gradient.r().get(),
            },
            stops: gradient_stops(gradient.stops(), opacity),
            extend: spread_extend(gradient.spread_method()),
            transform: transform_of(gradient.transform()).then(&transform),
        },
        usvg::Paint::Pattern(_) => return,
    };
    canvas.fill(mask, (0, 0), &Paint::Gradient(&gradient));
}

fn draw_fill(path: &usvg::Path, transform: zeno::Transform, canvas: &mut Canvas) {
    let Some(fill) = path.fill() else {
        return;
    };

    let rule = match fill.rule() {
        usvg::FillRule::NonZero => zeno::Fill::NonZero,
        usvg::FillRule::EvenOdd => zeno::Fill::EvenOdd,
    };
    let commands = transformed(path.data(), transform);
    if let Some(mask) = canvas.mask(&commands, zeno::Style::Fill(rule)) {
        fill_with(canvas, &mask, fill.paint(), fill.opacity().get(), transform);
    }
}

fn draw_stroke(path: &usvg::Path, transform: zeno::Transform, canvas: &mut Canvas) {
    let Some(stroke) = path.stroke() else {
        return;
    };

    let outline = tiny_skia_path::Stroke {
        width: stroke.width().get(),
        miter_limit: stroke.miterlimit().get(),
        line_cap: match stroke.linecap() {
            usvg::LineCap::Butt => tiny_skia_path::LineCap::Butt,
            usvg::LineCap::Round => tiny_skia_path::LineCap::Round,
            usvg::LineCap::Square => tiny_skia_path::LineCap::Square,
        },
        line_join: match stroke.linejoin() {
            usvg::LineJoin::Miter => tiny_skia_path::LineJoin::Miter,
            usvg::LineJoin::MiterClip => tiny_skia_path::LineJoin::MiterClip,
            usvg::LineJoin::Round => tiny_skia_path::LineJoin::Round,
            usvg::LineJoin::Bevel => tiny_skia_path::LineJoin::Bevel,
        },
        dash: stroke.dasharray().and_then(|dashes| {
            tiny_skia_path::StrokeDash::new(dashes.to_vec(), stroke.dashoffset())
        }),
    };
    let scale = (transform.xx.hypot(transform.xy)).max(transform.yx.hypot(transform.yy));
    let resolution = scale.max(0.01);
    let dashed = outline
        .dash
        .as_ref()
        .and_then(|dash| path.data().dash(dash, resolution));
    let source = dashed.as_ref().unwrap_or(path.data());
    let Some(stroked) = source.stroke(&outline, resolution) else {
        return;
    };
    if let Some(mask) = canvas.mask(&transformed(&stroked, transform), FILL) {
        fill_with(
            canvas,
            &mask,
            stroke.paint(),
            stroke.opacity().get(),
            transform,
        );
    }
}

fn draw_path(path: &usvg::Path, transform: zeno::Transform, canvas: &mut Canvas) {
    if !path.is_visible() {
        return;
    }

    match path.paint_order() {
        usvg::PaintOrder::FillAndStroke => {
            draw_fill(path, transform, canvas);
            draw_stroke(path, transform, canvas);
        }
        usvg::PaintOrder::StrokeAndFill => {
            draw_stroke(path, transform, canvas);
            draw_fill(path, transform, canvas);
        }
    }
}
