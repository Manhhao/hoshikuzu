use std::str::FromStr;

use harfrust::{
    Buffer, Direction, Feature, Language, Script, ShapeOptions, ShapePlan, ShaperFont, Tag,
};
use rustc_hash::FxHashMap;

use super::{ShapedGlyph, TextRun};
use crate::css::types::FontVariantNumeric;
use crate::font::{Face, FaceId};

pub(crate) fn fallback_character(ch: char) -> Option<char> {
    match harfrust::unicode::decompose(ch as u32)? {
        harfrust::unicode::Decomposed::Singleton(base) => char::from_u32(base),
        harfrust::unicode::Decomposed::Pair(..) => None,
    }
}

type PlanKey = (
    FaceId,
    Direction,
    Option<Script>,
    bool,
    FontVariantNumeric,
    Language,
);

type KernPlanKey = (FaceId, Option<Script>, bool, bool, Language);

pub struct FontShaping {
    buffer: Buffer,
    language: Language,
    plans: FxHashMap<PlanKey, ShapePlan>,
    kern_plans: FxHashMap<KernPlanKey, ShapePlan>,
}

impl Default for FontShaping {
    fn default() -> FontShaping {
        FontShaping {
            buffer: Buffer::new(),
            language: Language::from_str("ja").unwrap(),
            plans: FxHashMap::default(),
            kern_plans: FxHashMap::default(),
        }
    }
}

impl FontShaping {
    pub const SHAPES_IN_BATCHES: bool = false;
    pub const PAINTS_KERNING: bool = false;

    pub fn shape(&mut self, run: TextRun) -> Vec<ShapedGlyph> {
        let language = run
            .locale
            .and_then(Language::new)
            .unwrap_or_else(|| self.language.clone());
        let metrics = run.face;
        let font = ShaperFont::new(&metrics.font);

        self.buffer.clear();
        self.buffer.push_str(run.text);
        self.buffer
            .set_direction(match (run.is_vertical, run.is_right_to_left) {
                (true, _) => Direction::TopToBottom,
                (_, true) => Direction::RightToLeft,
                _ => Direction::LeftToRight,
            });
        self.buffer.set_language(Some(language.clone()));
        self.buffer.guess_segment_properties();

        let mut features_buf = [Feature::new(Tag::new(b"kern"), 0, ..); 8];
        let mut features_len = 0;
        if !run.kerns {
            features_len = 1;
        }
        for feature in run.numeric.features() {
            features_buf[features_len] = Feature::new(Tag::new(&feature), 1, ..);
            features_len += 1;
        }
        let features = &features_buf[..features_len];
        let (direction, script) = (self.buffer.direction(), self.buffer.script());
        let plan_key = (
            run.face_id,
            direction,
            script,
            run.kerns,
            run.numeric,
            language.clone(),
        );
        let plan = self.plans.entry(plan_key).or_insert_with(|| {
            ShapePlan::new(&metrics.font, direction, script, Some(&language), features)
        });

        harfrust::shape(
            &font,
            &mut self.buffer,
            ShapeOptions::new().plan(Some(plan)).features(features),
        )
        .unwrap();

        let positioned = self
            .buffer
            .glyph_infos()
            .iter()
            .zip(self.buffer.glyph_positions());
        positioned
            .map(|(info, pos)| {
                let position = [pos.x_advance, pos.y_advance, pos.x_offset, pos.y_offset];
                (
                    info.glyph_id,
                    info.cluster,
                    position.map(|value| value as f32),
                )
            })
            .collect()
    }

    pub fn shape_batch(&mut self, runs: &[TextRun]) -> Vec<Vec<ShapedGlyph>> {
        runs.iter().map(|&run| self.shape(run)).collect()
    }

    pub fn pair_kerning(
        &mut self,
        face: &Face,
        face_id: FaceId,
        pair: &str,
        vertical: bool,
        _: Option<[u32; 2]>,
        locale: Option<&str>,
    ) -> f32 {
        let language = locale
            .and_then(Language::new)
            .unwrap_or_else(|| self.language.clone());
        let font = ShaperFont::new(&face.font);
        let mut widths = [0; 2];
        for (kern, width) in widths.iter_mut().enumerate() {
            let features = [
                Feature::new(Tag::new(b"vert"), vertical as u32, ..),
                Feature::new(Tag::new(b"kern"), kern as u32, ..),
            ];
            self.buffer.clear();
            self.buffer.push_str(pair);
            self.buffer.set_direction(Direction::LeftToRight);
            self.buffer.set_language(Some(language.clone()));
            self.buffer.guess_segment_properties();

            let script = self.buffer.script();
            let plan_key = (face_id, script, vertical, kern == 1, language.clone());
            let plan = self.kern_plans.entry(plan_key).or_insert_with(|| {
                ShapePlan::new(
                    &face.font,
                    Direction::LeftToRight,
                    script,
                    Some(&language),
                    &features,
                )
            });
            harfrust::shape(
                &font,
                &mut self.buffer,
                ShapeOptions::new().plan(Some(plan)).features(&features),
            )
            .unwrap();
            *width = self
                .buffer
                .glyph_positions()
                .iter()
                .map(|position| position.x_advance)
                .sum();
        }

        (widths[1] - widths[0]) as f32 / face.upem
    }

    pub fn kerning_into(
        &mut self,
        _: &Face,
        _: FaceId,
        _: f32,
        _: &[ShapedGlyph],
        out: &mut Vec<(f32, f32)>,
    ) {
        out.clear();
    }
}
