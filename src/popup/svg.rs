use crate::paint::{Canvas, Extend, Gradient, GradientShape, ImagePaint, Mask, Paint};

use super::render::premultiplied;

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
            let Ok(decoded) = image::load_from_memory(data).map(|img| img.to_rgba8()) else {
                return;
            };
            let decoded = premultiplied(decoded);
            let (width, height) = (decoded.width as f32, decoded.height as f32);
            let target = image.size();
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
