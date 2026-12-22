use std::sync::Arc;

use fontique::Blob;
use rustc_hash::FxHashMap;

use super::{BookSheet, Source, Store};
use crate::css::sheet::{FontFace, FontSource};
use crate::font::{self, Fonts};
use crate::style::Style;
use crate::tree;

#[derive(Default)]
pub(super) struct Resources {
    files: FxHashMap<String, Option<Blob<u8>>>,
    bytes: usize,
}

impl Store {
    fn font(&mut self, base: &str, href: &str) -> Option<Blob<u8>> {
        let data = href
            .get(..5)
            .is_some_and(|s| s.eq_ignore_ascii_case("data:"));
        if !data
            && (matches!(self.source, Source::Files)
                || href.contains(':')
                || href.starts_with("//"))
        {
            return None;
        }
        let path = if data {
            href.to_string()
        } else {
            tree::resolve(base, href)
        };
        if let Some(file) = self.fonts.files.get(&path) {
            return file.clone();
        }
        let room = 96 * 1024 * 1024 - self.fonts.bytes;
        let file = (|| {
            if room == 0 {
                return None;
            }
            let bytes = if data {
                data_url::DataUrl::process(href)
                    .ok()?
                    .decode_to_vec()
                    .ok()?
                    .0
            } else {
                self.read(&path)?
            };
            let blob = font::font_data(bytes)?;
            (blob.len() <= room).then_some(blob)
        })();
        if let Some(blob) = &file {
            self.fonts.bytes += blob.len();
        }
        self.fonts.files.insert(path, file.clone());
        file
    }
}

#[derive(Default)]
pub(super) struct DocumentFonts<'a> {
    families: FxHashMap<&'a str, Vec<(&'a str, &'a FontFace)>>,
}

fn weight_order(requested: u16, weight: u16) -> (u8, u16) {
    let group = match requested {
        ..400 => u8::from(weight > requested),
        400..=500 if weight > 500 => 2,
        _ => u8::from(weight < requested),
    };
    (group, weight.abs_diff(requested))
}

impl<'a> DocumentFonts<'a> {
    pub fn new(path: &'a str, sheets: impl Iterator<Item = &'a Arc<BookSheet>>) -> Self {
        let mut result = Self::default();
        for sheet in sheets {
            let base = sheet.path.as_deref().unwrap_or(path);
            for face in &sheet.sheet.font_faces {
                result
                    .families
                    .entry(&face.family)
                    .or_default()
                    .push((base, face));
            }
        }
        result
    }

    pub fn resolve(&self, style: &mut Style, store: &mut Store, fonts: &mut Fonts) {
        if self.families.is_empty() {
            return;
        }
        for index in 0..style.family.len() {
            let Some(faces) = self.families.get(&*style.family[index]) else {
                continue;
            };
            let mut choices: Vec<_> = faces
                .iter()
                .rev()
                .map(|(base, face)| {
                    let weight = face.weight.map(|(min, max)| style.weight.clamp(min, max));
                    (*base, *face, weight)
                })
                .collect();
            choices.sort_by_key(|(_, face, weight)| {
                (
                    face.italic != style.italic,
                    weight_order(style.weight, weight.unwrap_or(400)),
                )
            });
            let family = choices.into_iter().find_map(|(base, face, weight)| {
                let weight = weight.unwrap_or(style.weight);
                face.sources.iter().find_map(|source| {
                    let family = match source {
                        FontSource::Local(name) => fonts.local_family(name, weight)?,
                        FontSource::Url(href) => {
                            fonts.register_resource(store.font(base, href)?)?
                        }
                    };
                    fonts.document_family(family, style.weight, weight)
                })
            });
            if let Some(name) = family {
                Arc::make_mut(&mut style.family)[index] = name;
            }
        }
    }
}
