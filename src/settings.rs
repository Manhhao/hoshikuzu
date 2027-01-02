use crate::css::sheet::{Device, Sheet};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Overhang {
    Jlreq,
    Spaces,
    HalfRuby,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MonoRuby {
    Nakatsuki,
    Katatsuki,
    KatatsukiPreferAfter,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RubyDistribution {
    SpaceAround,
    SpaceBetween,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RubyEdge {
    Base,
    Reading,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Jukugo {
    Contextual,
    Group,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AdjacentRuby {
    Separate,
    Jukugo,
}

pub struct Limits {
    pub vertical: bool,
    pub content_width: f32,
    pub content_height: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Composer {
    Jlreq,
    WebKit,
    Clreq,
    Klreq,
    English,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KoreanWrapping {
    Auto,
    Character,
    Word,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct KoreanSettings {
    pub wrapping: KoreanWrapping,
    pub minimum_word_spacing: f32,
    pub minimum_last_line: u8,
    pub symbol_spacing: f32,
}

impl Default for KoreanSettings {
    fn default() -> Self {
        Self {
            wrapping: KoreanWrapping::Auto,
            minimum_word_spacing: 1.0,
            minimum_last_line: 2,
            symbol_spacing: 0.125,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChinesePunctuation {
    Auto,
    Offset,
    Centered,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChineseProhibition {
    Auto,
    None,
    Basic,
    Gb,
    Strict,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MixedSpacing {
    Flexible,
    Fixed,
    None,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ZhuyinPosition {
    Right,
    Above,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ChineseSettings {
    pub punctuation: ChinesePunctuation,
    pub zhuyin: ZhuyinPosition,
    pub prohibition: ChineseProhibition,
    pub mixed_spacing: MixedSpacing,
    pub avoid_orphan: bool,
}

impl Default for ChineseSettings {
    fn default() -> Self {
        Self {
            punctuation: ChinesePunctuation::Auto,
            zhuyin: ZhuyinPosition::Right,
            prohibition: ChineseProhibition::Auto,
            mixed_spacing: MixedSpacing::Flexible,
            avoid_orphan: true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kinsoku {
    VeryStrict,
    Strict,
    Loose,
    Newspaper,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LineEnd {
    Standard,
    Jis4051,
    Solid,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reduction {
    Jlreq,
    Books,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FuriganaMode {
    Off,
    Dimmed,
    Toggle,
    Hidden,
}

impl FuriganaMode {
    pub fn parse(name: &str) -> Option<FuriganaMode> {
        match name.to_ascii_lowercase().as_str() {
            "off" => Some(FuriganaMode::Off),
            "dimmed" => Some(FuriganaMode::Dimmed),
            "toggle" => Some(FuriganaMode::Toggle),
            "hidden" => Some(FuriganaMode::Hidden),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bracket {
    Novel,
    Book,
    FullWidth,
}

#[derive(Clone)]
pub struct Settings {
    pub page_width: f32,
    pub page_height: f32,
    pub screen_scale: f32,
    pub vertical_writing: bool,
    pub font_size: f32,
    pub horizontal_padding: f32,
    pub vertical_padding: f32,
    pub margin: [f32; 4],
    pub is_paired: bool,
    pub allow_spread: bool,
    pub spread_gap: f32,
    pub spread_min_characters: usize,
    pub max_width: f32,
    pub max_height: f32,
    pub justify_text: bool,
    pub expand_lines: bool,
    pub text_color: [u8; 4],
    pub user_css: String,
    pub composer: Composer,
    pub chinese: ChineseSettings,
    pub korean: KoreanSettings,
    pub kinsoku: Kinsoku,
    pub reduction: Reduction,
    pub line_end: LineEnd,
    pub hanging: bool,
    pub bracket: Bracket,
    pub overhang: Overhang,
    pub mono_ruby: MonoRuby,
    pub ruby_distribution: RubyDistribution,
    pub ruby_edge: RubyEdge,
    pub jukugo: Jukugo,
    pub adjacent_ruby: AdjacentRuby,
    pub snap_line_length: bool,
    pub align_head: bool,
    pub furigana_mode: FuriganaMode,
    pub split_paragraphs: bool,
    pub sentences_per_paragraph: usize,
    pub split_dialogue: bool,
    pub center_text: bool,
    pub continuous_mode: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            page_width: 800.0,
            page_height: 640.0,
            screen_scale: 3.0,
            vertical_writing: true,
            font_size: 22.0,
            horizontal_padding: 0.0,
            vertical_padding: 0.0,
            margin: [0.0; 4],
            is_paired: false,
            allow_spread: false,
            spread_gap: 0.0,
            spread_min_characters: 21,
            max_width: 0.0,
            max_height: 0.0,
            justify_text: false,
            expand_lines: true,
            text_color: [0, 0, 0, 255],
            user_css: String::new(),
            composer: Composer::Jlreq,
            chinese: ChineseSettings::default(),
            korean: KoreanSettings::default(),
            kinsoku: Kinsoku::Strict,
            reduction: Reduction::Jlreq,
            line_end: LineEnd::Standard,
            hanging: true,
            bracket: Bracket::Novel,
            overhang: Overhang::Jlreq,
            mono_ruby: MonoRuby::Nakatsuki,
            ruby_distribution: RubyDistribution::SpaceAround,
            ruby_edge: RubyEdge::Base,
            jukugo: Jukugo::Contextual,
            adjacent_ruby: AdjacentRuby::Separate,
            snap_line_length: true,
            align_head: false,
            furigana_mode: FuriganaMode::Off,
            split_paragraphs: false,
            sentences_per_paragraph: 0,
            split_dialogue: false,
            center_text: false,
            continuous_mode: false,
        }
    }
}

fn effective_padding(padding: f32, max: f32, size: f32) -> f32 {
    if max == 0.0 || size == 0.0 {
        padding
    } else {
        padding.max(100.0 - max / size * 100.0)
    }
}

impl Settings {
    pub fn effective_margins(&self) -> [f32; 4] {
        let [top, right, bottom, left] = self.margin;

        if self.is_paired {
            [top, 0.0, bottom, 0.0]
        } else {
            [top, right, bottom, left]
        }
    }

    pub fn viewport(&self) -> (f32, f32) {
        let [top, right, bottom, left] = self.effective_margins();
        (
            self.page_width - left - right,
            self.page_height - top - bottom,
        )
    }

    #[cfg(feature = "books")]
    pub(crate) fn picture_side(&self) -> u32 {
        (self.page_width.max(self.page_height) * self.screen_scale).ceil() as u32
    }

    fn padding(&self) -> (f32, f32) {
        let (width, height) = self.viewport();
        let horizontal = if self.is_paired {
            100.0 * self.spread_gap / width
        } else {
            effective_padding(self.horizontal_padding, self.max_width, width)
        };

        (
            horizontal,
            effective_padding(self.vertical_padding, self.max_height, height),
        )
    }

    pub fn fit_line(&self, inline_size: f32, hanging_room: f32, font_size: f32) -> (f32, f32, f32) {
        let reserve = if self.hanging && hanging_room < font_size / 2.0 {
            font_size / 2.0
        } else {
            0.0
        };
        let room = (inline_size - reserve).max(font_size);

        (reserve, room, (room / font_size + 0.001).floor())
    }

    pub fn page_area(&self, size: (f32, f32)) -> (f32, f32) {
        let [_, right, _, left] = self.margin;
        let width = size.0 - left - right;
        let limit = if self.max_width > 0.0 {
            (width - self.spread_gap) / 2.0 - self.max_width
        } else {
            0.0
        };
        let edge = if self.is_paired {
            (width * self.horizontal_padding / 200.0).max(limit).round() - self.spread_gap / 2.0
        } else {
            0.0
        };

        (left + edge, size.0 - (left + edge) - (right + edge))
    }

    pub fn page_size(&self, size: (f32, f32)) -> (f32, f32) {
        if self.is_paired {
            (self.page_area(size).1 / 2.0, size.1)
        } else {
            size
        }
    }

    pub fn shows_spread(&self, size: (f32, f32)) -> bool {
        let [top, right, bottom, left] = self.margin;
        let wide = size.0 - left - right > size.1 - top - bottom;

        self.allow_spread
            && !self.continuous_mode
            && !self.split_paragraphs
            && wide
            && (self.vertical_writing
                || self.characters_per_line(size) >= self.spread_min_characters as f32)
    }

    fn characters_per_line(&self, size: (f32, f32)) -> f32 {
        let spread = Settings {
            is_paired: true,
            ..self.clone()
        };
        let (page_width, page_height) = spread.page_size(size);
        let page = Settings {
            page_width,
            page_height,
            ..spread
        };
        let (width, _) = page.viewport();
        let [_, right, _, left] = page.insets();

        page.fit_line(width - left - right, right, self.font_size).2
    }

    pub fn insets(&self) -> [f32; 4] {
        let (width, height) = self.viewport();
        let (horizontal, vertical) = self.padding();
        let (x, y) = (
            horizontal / 2.0 / 100.0 * width,
            vertical / 2.0 / 100.0 * height,
        );
        let [top, right, bottom, left] = self.effective_margins();
        [top + y, right + x, bottom + y, left + x]
    }

    pub fn device(&self) -> Device {
        let (width, height) = self.viewport();
        Device {
            width,
            height,
            scale: 2.0,
            dark: false,
        }
    }

    pub fn reader_sheet(&self) -> Sheet {
        Sheet::parse(&(self.user_css.clone() + &self.reader_css()))
    }

    pub fn limits(&self) -> Limits {
        let (width, height) = self.viewport();
        let (horizontal, vertical) = self.padding();

        Limits {
            vertical: self.vertical_writing,
            content_width: (100.0 - horizontal) / 100.0 * width,
            content_height: (100.0 - vertical) / 100.0 * height,
        }
    }

    pub fn allows_hanging(&self) -> bool {
        !self.justify_text
    }

    pub fn is_paragraph_mode(&self) -> bool {
        self.split_paragraphs && !self.continuous_mode
    }

    pub fn is_jlreq(&self) -> bool {
        self.composer == Composer::Jlreq
    }

    pub fn reader_css(&self) -> String {
        let (width, height) = self.viewport();
        let (horizontal, vertical) = self.padding();
        let x = horizontal / 2.0 / 100.0 * width;
        let y = vertical / 2.0 / 100.0 * height;
        let image_width = (100.0 - horizontal) / 100.0 * width - 1.0;
        let image_height = (100.0 - vertical) / 100.0 * height;
        let image_max_width = if self.continuous_mode && self.vertical_writing {
            "none".to_string()
        } else {
            format!("{image_width}px")
        };
        let image_max_height = if self.continuous_mode && !self.vertical_writing {
            "none".to_string()
        } else {
            format!("{image_height}px")
        };
        let mut css = format!(
            "html {{ -webkit-line-box-contain: block glyphs replaced; }}\n\
             html, body {{ height: {height}px !important; width: {width}px !important; max-height: none !important; max-width: none !important; \
             margin: 0 !important; padding: 0 !important; color: -reader-text !important; background-color: transparent !important; \
             writing-mode: {} !important; }}\n",
            if self.vertical_writing {
                "vertical-rl"
            } else {
                "horizontal-tb"
            },
        );

        if self.composer == Composer::Clreq {
            css += ":where(html) { text-emphasis-position: under right; }\n";
            css += ":where(h1, h2, h3, h4, h5, h6) { break-inside: avoid; break-after: avoid; }\n";
        } else if self.composer == Composer::Klreq {
            css += ":where(sup, sub) { font-size: 65%; }\n";
        }
        css += "body { box-sizing: border-box !important; ";
        if !self.justify_text && self.composer == Composer::WebKit {
            css += "text-align: start !important; line-break: strict !important; ";
        }
        css += &format!("padding: {y}px {x}px !important; ");
        if self.font_size > 0.0 {
            css += &format!("font-size: {}px !important; ", self.font_size);
        }
        css += "}\n";

        if self.furigana_mode == FuriganaMode::Hidden {
            css += "rt { display: none !important; }\n";
        }

        css += &format!(
            "img.block-img {{ max-width: {image_max_width} !important; max-height: {image_max_height} !important; width: auto !important; height: auto !important; \
             display: block !important; margin: auto !important; break-inside: avoid !important; }}\n\
             svg {{ max-width: {image_max_width} !important; max-height: {image_max_height} !important; width: 100% !important; height: 100% !important; \
             display: block !important; margin: auto !important; break-inside: avoid !important; }}\n"
        );

        css
    }
}

pub const UA_CSS: &str = "
html, body, p, div, h1, h2, h3, h4, h5, h6, hr, center, blockquote, ul, ol, dl, dt, dd, table, tbody, thead, tfoot, tr, td, th, caption,
section, article, aside, header, footer, nav, figure, figcaption, pre, address, main, hgroup, details, summary, form, fieldset { display: block; }
head, script, style, title, meta, link, rp, base, template, noscript, area, param, datalist { display: none; }
body { margin: 8px; }
p { margin-block: 1em; }
blockquote, figure { margin-block: 1em; margin-inline: 40px; }
h1 { font-size: 2em; margin-block: 0.67em; font-weight: bold; }
h2 { font-size: 1.5em; margin-block: 0.83em; font-weight: bold; }
h3 { font-size: 1.17em; margin-block: 1em; font-weight: bold; }
h4 { margin-block: 1.33em; font-weight: bold; }
h5 { font-size: 0.83em; margin-block: 1.67em; font-weight: bold; }
h6 { font-size: 0.67em; margin-block: 2.33em; font-weight: bold; }
center { text-align: -webkit-center; }
hr { color: gray; margin-block: 0.5em; margin-inline: auto; border-style: inset; border-width: 1px; }
ul, ol { margin-block: 1em; padding-inline-start: 40px; }
ul { list-style-type: disc; }
ol { list-style-type: decimal; }
li { display: list-item; }
dl { margin-block: 1em; }
ul ul, ul ol, ul dl, ol ul, ol ol, ol dl, dl ul, dl ol, dl dl { margin-block: 0; }
ul ul, ol ul { list-style-type: circle; }
ul ul ul, ul ol ul, ol ul ul, ol ol ul { list-style-type: square; }
dd { margin-inline-start: 40px; }
pre { white-space: pre; margin-block: 1em; }
td, th { padding: 1px; }
th { font-weight: bold; text-align: center; }
table { text-indent: 0; }
b, strong { font-weight: bold; }
i, cite, em, var, address, dfn { font-style: italic; }
u, ins { text-decoration: underline; }
s, strike, del { text-decoration: line-through; }
big { font-size: larger; }
small { font-size: smaller; }
sub { vertical-align: sub; font-size: smaller; }
sup { vertical-align: super; font-size: smaller; }
nobr { white-space: nowrap; }
a:any-link { color: -webkit-link; text-decoration: underline; }
ruby, rt { text-indent: 0; }
ruby > rt { font-size: -webkit-ruby-text; text-align: start; line-height: normal; text-emphasis: none; }
";
