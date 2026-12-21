use std::borrow::Cow;
use std::fmt;

use serde::Deserialize;
use serde::de::{self, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::Value;

pub(super) const STYLE_PROPERTIES: &[(&str, &str)] = &[
    ("fontStyle", "font-style"),
    ("fontWeight", "font-weight"),
    ("fontSize", "font-size"),
    ("color", "color"),
    ("background", "background"),
    ("backgroundColor", "background-color"),
    ("verticalAlign", "vertical-align"),
    ("textAlign", "text-align"),
    ("textEmphasis", "text-emphasis"),
    ("textShadow", "text-shadow"),
    ("textDecorationLine", "text-decoration"),
    ("textDecorationStyle", "text-decoration-style"),
    ("textDecorationColor", "text-decoration-color"),
    ("borderColor", "border-color"),
    ("borderStyle", "border-style"),
    ("borderRadius", "border-radius"),
    ("borderWidth", "border-width"),
    ("clipPath", "clip-path"),
    ("margin", "margin"),
    ("marginTop", "margin-top"),
    ("marginLeft", "margin-left"),
    ("marginRight", "margin-right"),
    ("marginBottom", "margin-bottom"),
    ("padding", "padding"),
    ("paddingTop", "padding-top"),
    ("paddingLeft", "padding-left"),
    ("paddingRight", "padding-right"),
    ("paddingBottom", "padding-bottom"),
    ("wordBreak", "word-break"),
    ("whiteSpace", "white-space"),
    ("cursor", "cursor"),
    ("listStyleType", "list-style-type"),
];

fn style_property_index(key: &str) -> Option<u8> {
    Some(match key {
        "fontStyle" => 0,
        "fontWeight" => 1,
        "fontSize" => 2,
        "color" => 3,
        "background" => 4,
        "backgroundColor" => 5,
        "verticalAlign" => 6,
        "textAlign" => 7,
        "textEmphasis" => 8,
        "textShadow" => 9,
        "textDecorationLine" => 10,
        "textDecorationStyle" => 11,
        "textDecorationColor" => 12,
        "borderColor" => 13,
        "borderStyle" => 14,
        "borderRadius" => 15,
        "borderWidth" => 16,
        "clipPath" => 17,
        "margin" => 18,
        "marginTop" => 19,
        "marginLeft" => 20,
        "marginRight" => 21,
        "marginBottom" => 22,
        "padding" => 23,
        "paddingTop" => 24,
        "paddingLeft" => 25,
        "paddingRight" => 26,
        "paddingBottom" => 27,
        "wordBreak" => 28,
        "whiteSpace" => 29,
        "cursor" => 30,
        "listStyleType" => 31,
        _ => return None,
    })
}

#[cfg(feature = "tools")]
fn js_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        other => other.to_string(),
    }
}

#[cfg(feature = "tools")]
pub fn inline_declarations(style: &serde_json::Map<String, Value>) -> Vec<(&'static str, String)> {
    let mut declarations = Vec::new();
    for &(key, property) in STYLE_PROPERTIES {
        let value = match style.get(key) {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Number(number)) if key.starts_with("margin") && key != "margin" => {
                format!("{number}em")
            }
            Some(Value::Array(items)) if key == "textDecorationLine" => {
                items.iter().map(js_string).collect::<Vec<_>>().join(" ")
            }
            _ => continue,
        };
        declarations.push((property, value));
    }

    declarations
}

macro_rules! ignore_visits {
    ($default:expr $(,)?) => {};
    ($default:expr, bool $(, $rest:ident)*) => {
        fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
            Ok($default)
        }
        ignore_visits!($default $(, $rest)*);
    };
    ($default:expr, num $(, $rest:ident)*) => {
        fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
            Ok($default)
        }
        fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
            Ok($default)
        }
        fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
            Ok($default)
        }
        ignore_visits!($default $(, $rest)*);
    };
    ($default:expr, str $(, $rest:ident)*) => {
        fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
            Ok($default)
        }
        ignore_visits!($default $(, $rest)*);
    };
    ($default:expr, null $(, $rest:ident)*) => {
        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok($default)
        }
        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok($default)
        }
        ignore_visits!($default $(, $rest)*);
    };
    ($default:expr, seq $(, $rest:ident)*) => {
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok($default)
        }
        ignore_visits!($default $(, $rest)*);
    };
    ($default:expr, map $(, $rest:ident)*) => {
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            Ok($default)
        }
        ignore_visits!($default $(, $rest)*);
    };
}

macro_rules! visit_cow_str {
    ($wrap:expr) => {
        fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<Self::Value, E> {
            Ok($wrap(Cow::Borrowed(v)))
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
            Ok($wrap(Cow::Owned(v.to_owned())))
        }
        fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
            Ok($wrap(Cow::Owned(v)))
        }
    };
}

struct CowStr<'a>(Cow<'a, str>);

impl<'de> Deserialize<'de> for CowStr<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct CowVisitor;

        impl<'de> Visitor<'de> for CowVisitor {
            type Value = CowStr<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string")
            }

            visit_cow_str!(CowStr);
        }

        deserializer.deserialize_str(CowVisitor)
    }
}

struct OptStr<'a>(Option<Cow<'a, str>>);

impl<'de> Deserialize<'de> for OptStr<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OptStrVisitor;

        impl<'de> Visitor<'de> for OptStrVisitor {
            type Value = OptStr<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any json value")
            }

            visit_cow_str!(|s| OptStr(Some(s)));
            ignore_visits!(OptStr(None), bool, num, null, seq, map);
        }

        deserializer.deserialize_any(OptStrVisitor)
    }
}

struct OptF64(Option<f64>);

impl<'de> Deserialize<'de> for OptF64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OptF64Visitor;

        impl<'de> Visitor<'de> for OptF64Visitor {
            type Value = OptF64;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any json value")
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                Ok(OptF64(Some(v as f64)))
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(OptF64(Some(v as f64)))
            }

            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
                Ok(OptF64(Some(v)))
            }

            ignore_visits!(OptF64(None), bool, str, null, seq, map);
        }

        deserializer.deserialize_any(OptF64Visitor)
    }
}

struct OptBool(Option<bool>);

impl<'de> Deserialize<'de> for OptBool {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OptBoolVisitor;

        impl<'de> Visitor<'de> for OptBoolVisitor {
            type Value = OptBool;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any json value")
            }

            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
                Ok(OptBool(Some(v)))
            }

            ignore_visits!(OptBool(None), num, str, null, seq, map);
        }

        deserializer.deserialize_any(OptBoolVisitor)
    }
}

struct JsString(String);

impl<'de> Deserialize<'de> for JsString {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct JsStringVisitor;

        impl<'de> Visitor<'de> for JsStringVisitor {
            type Value = JsString;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any json value")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(JsString(v.to_owned()))
            }

            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(JsString(v))
            }

            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
                Ok(JsString(if v { "true" } else { "false" }.into()))
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                Ok(JsString(v.to_string()))
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(JsString(v.to_string()))
            }

            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
                Ok(JsString(
                    serde_json::Number::from_f64(v)
                        .map_or_else(|| "null".into(), |n| n.to_string()),
                ))
            }

            ignore_visits!(JsString("null".into()), null);

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut items = Vec::new();
                while let Some(value) = seq.next_element::<Value>()? {
                    items.push(value);
                }
                Ok(JsString(Value::Array(items).to_string()))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = serde_json::Map::new();
                while let Some((k, v)) = map.next_entry::<String, Value>()? {
                    entries.insert(k, v);
                }
                Ok(JsString(Value::Object(entries).to_string()))
            }
        }

        deserializer.deserialize_any(JsStringVisitor)
    }
}

struct StyleFieldSeed {
    is_margin_side: bool,
    is_decoration_line: bool,
}

impl<'de> Visitor<'de> for StyleFieldSeed {
    type Value = Option<String>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a css property value")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Some(v.to_owned()))
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
        Ok(Some(v))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
        Ok(self.is_margin_side.then(|| format!("{v}em")))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        Ok(self.is_margin_side.then(|| format!("{v}em")))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
        Ok(self
            .is_margin_side
            .then(|| serde_json::Number::from_f64(v).map(|n| format!("{n}em")))
            .flatten())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        if !self.is_decoration_line {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            return Ok(None);
        }

        let mut joined = String::new();
        while let Some(JsString(item)) = seq.next_element::<JsString>()? {
            if !joined.is_empty() {
                joined.push(' ');
            }
            joined.push_str(&item);
        }
        Ok(Some(joined))
    }

    ignore_visits!(None, bool, null, map);
}

impl<'de> de::DeserializeSeed<'de> for StyleFieldSeed {
    type Value = Option<String>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

struct StyleObject(Option<Vec<(u8, String)>>);

impl<'de> Deserialize<'de> for StyleObject {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StyleVisitor;

        impl<'de> Visitor<'de> for StyleVisitor {
            type Value = StyleObject;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a style object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out: Vec<(u8, String)> = Vec::new();
                while let Some(CowStr(key)) = map.next_key::<CowStr<'de>>()? {
                    if let Some(index) = style_property_index(&key) {
                        let property_key = STYLE_PROPERTIES[index as usize].0;
                        let seed = StyleFieldSeed {
                            is_margin_side: property_key.starts_with("margin")
                                && property_key != "margin",
                            is_decoration_line: property_key == "textDecorationLine",
                        };
                        let value = map.next_value_seed(seed)?;
                        if let Some(pos) = out.iter().position(|&(i, _)| i == index) {
                            match value {
                                Some(value) => out[pos].1 = value,
                                None => {
                                    out.swap_remove(pos);
                                }
                            }
                        } else if let Some(value) = value {
                            out.push((index, value));
                        }
                    } else {
                        let _ = map.next_value::<IgnoredAny>()?;
                    }
                }
                if out.len() > 1 {
                    out.sort_unstable_by_key(|&(index, _)| index);
                }
                Ok(StyleObject(Some(out)))
            }

            ignore_visits!(StyleObject(None), bool, num, str, null, seq);
        }

        deserializer.deserialize_any(StyleVisitor)
    }
}

struct DataObject<'a>(Vec<(Cow<'a, str>, String)>);

impl<'de> Deserialize<'de> for DataObject<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct DataVisitor;

        impl<'de> Visitor<'de> for DataVisitor {
            type Value = DataObject<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a data object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out: Vec<(Cow<'de, str>, String)> = Vec::new();
                while let Some((CowStr(key), JsString(value))) =
                    map.next_entry::<CowStr<'de>, JsString>()?
                {
                    if let Some(slot) = out.iter_mut().find(|(existing, _)| *existing == key) {
                        slot.1 = value;
                    } else {
                        out.push((key, value));
                    }
                }
                Ok(DataObject(out))
            }

            ignore_visits!(DataObject(Vec::new()), bool, num, str, null, seq);
        }

        deserializer.deserialize_any(DataVisitor)
    }
}

fn is_image_key(key: &str) -> bool {
    matches!(
        key,
        "path"
            | "alt"
            | "title"
            | "sizeUnits"
            | "width"
            | "height"
            | "preferredWidth"
            | "preferredHeight"
            | "imageRendering"
            | "pixelated"
            | "appearance"
            | "background"
            | "collapsed"
            | "collapsible"
            | "verticalAlign"
            | "border"
            | "borderRadius"
    )
}

#[derive(Default)]
pub(super) struct ImageData<'a> {
    pub(super) path: Option<Cow<'a, str>>,
    pub(super) alt: Option<Cow<'a, str>>,
    pub(super) title: Option<Cow<'a, str>>,
    pub(super) size_units: Option<Cow<'a, str>>,
    pub(super) width: Option<f64>,
    pub(super) height: Option<f64>,
    pub(super) preferred_width: Option<f64>,
    pub(super) preferred_height: Option<f64>,
    pub(super) image_rendering: Option<Cow<'a, str>>,
    pub(super) pixelated: Option<bool>,
    pub(super) appearance: Option<Cow<'a, str>>,
    pub(super) background: Option<bool>,
    pub(super) collapsed: Option<bool>,
    pub(super) collapsible: Option<bool>,
    pub(super) vertical_align: Option<Cow<'a, str>>,
    pub(super) border: Option<Cow<'a, str>>,
    pub(super) border_radius: Option<Cow<'a, str>>,
}

impl<'a> ImageData<'a> {
    fn set_field<'de, A: MapAccess<'de>>(
        &mut self,
        key: &str,
        map: &mut A,
    ) -> Result<bool, A::Error>
    where
        'de: 'a,
    {
        match key {
            "path" => self.path = map.next_value::<OptStr<'de>>()?.0,
            "alt" => self.alt = map.next_value::<OptStr<'de>>()?.0,
            "title" => self.title = map.next_value::<OptStr<'de>>()?.0,
            "sizeUnits" => self.size_units = map.next_value::<OptStr<'de>>()?.0,
            "width" => self.width = map.next_value::<OptF64>()?.0,
            "height" => self.height = map.next_value::<OptF64>()?.0,
            "preferredWidth" => self.preferred_width = map.next_value::<OptF64>()?.0,
            "preferredHeight" => self.preferred_height = map.next_value::<OptF64>()?.0,
            "imageRendering" => self.image_rendering = map.next_value::<OptStr<'de>>()?.0,
            "pixelated" => self.pixelated = map.next_value::<OptBool>()?.0,
            "appearance" => self.appearance = map.next_value::<OptStr<'de>>()?.0,
            "background" => self.background = map.next_value::<OptBool>()?.0,
            "collapsed" => self.collapsed = map.next_value::<OptBool>()?.0,
            "collapsible" => self.collapsible = map.next_value::<OptBool>()?.0,
            "verticalAlign" => self.vertical_align = map.next_value::<OptStr<'de>>()?.0,
            "border" => self.border = map.next_value::<OptStr<'de>>()?.0,
            "borderRadius" => self.border_radius = map.next_value::<OptStr<'de>>()?.0,
            _ => return Ok(false),
        }
        Ok(true)
    }
}

impl<'de> Deserialize<'de> for ImageData<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ImageVisitor;

        impl<'de> Visitor<'de> for ImageVisitor {
            type Value = ImageData<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an image object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut image = ImageData::default();
                while let Some(CowStr(key)) = map.next_key::<CowStr<'de>>()? {
                    if !image.set_field(&key, &mut map)? {
                        let _ = map.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(image)
            }

            ignore_visits!(ImageData::default(), bool, num, str, null, seq);
        }

        deserializer.deserialize_any(ImageVisitor)
    }
}

#[derive(Default)]
pub(super) struct ElementExtras<'a> {
    pub(super) open: bool,
    pub(super) col_span: Option<f64>,
    pub(super) row_span: Option<f64>,
    pub(super) href: Option<Cow<'a, str>>,
    pub(super) image: ImageData<'a>,
}

pub(super) struct ContentElement<'a> {
    pub(super) tag: Cow<'a, str>,
    pub(super) content: ContentNode<'a>,
    pub(super) lang: Option<Cow<'a, str>>,
    pub(super) data: Vec<(Cow<'a, str>, String)>,
    pub(super) style: Option<Vec<(u8, String)>>,
    pub(super) extras: Option<Box<ElementExtras<'a>>>,
}

pub(super) enum ContentNode<'a> {
    Text(Cow<'a, str>),
    Array(Vec<ContentNode<'a>>),
    Element(Box<ContentElement<'a>>),
    Null,
}

impl<'de> Deserialize<'de> for ContentNode<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ContentVisitor;

        impl<'de> Visitor<'de> for ContentVisitor {
            type Value = ContentNode<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("structured content")
            }

            visit_cow_str!(ContentNode::Text);

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0));
                while let Some(item) = seq.next_element::<ContentNode<'de>>()? {
                    items.push(item);
                }
                Ok(ContentNode::Array(items))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut element = ContentElement {
                    tag: Cow::Borrowed(""),
                    content: ContentNode::Null,
                    lang: None,
                    data: Vec::new(),
                    style: None,
                    extras: None,
                };
                while let Some(CowStr(key)) = map.next_key::<CowStr<'de>>()? {
                    match key.as_ref() {
                        "tag" => {
                            element.tag = map.next_value::<OptStr<'de>>()?.0.unwrap_or_default()
                        }
                        "content" => element.content = map.next_value::<ContentNode<'de>>()?,
                        "lang" => element.lang = map.next_value::<OptStr<'de>>()?.0,
                        "data" => element.data = map.next_value::<DataObject<'de>>()?.0,
                        "style" => element.style = map.next_value::<StyleObject>()?.0,
                        "open" => {
                            let open = map.next_value::<OptBool>()?.0 == Some(true);
                            element.extras.get_or_insert_with(Default::default).open = open;
                        }
                        "colSpan" => {
                            let span = map.next_value::<OptF64>()?.0;
                            element.extras.get_or_insert_with(Default::default).col_span = span;
                        }
                        "rowSpan" => {
                            let span = map.next_value::<OptF64>()?.0;
                            element.extras.get_or_insert_with(Default::default).row_span = span;
                        }
                        "href" => {
                            let href = map.next_value::<OptStr<'de>>()?.0;
                            element.extras.get_or_insert_with(Default::default).href = href;
                        }
                        other if is_image_key(other) => {
                            let extras = element.extras.get_or_insert_with(Default::default);
                            extras.image.set_field(other, &mut map)?;
                        }
                        _ => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(ContentNode::Element(Box::new(element)))
            }

            ignore_visits!(ContentNode::Null, bool, num, null);
        }

        deserializer.deserialize_any(ContentVisitor)
    }
}

pub(super) struct ImageGloss<'a> {
    pub(super) image: ImageData<'a>,
    pub(super) description: Option<Cow<'a, str>>,
}

pub(super) enum GlossItem<'a> {
    Text(Cow<'a, str>),
    Structured(Box<ContentNode<'a>>),
    Image(Box<ImageGloss<'a>>),
    Other,
}

impl<'de> Deserialize<'de> for GlossItem<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct GlossVisitor;

        impl<'de> Visitor<'de> for GlossVisitor {
            type Value = GlossItem<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a glossary item")
            }

            visit_cow_str!(GlossItem::Text);

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut kind: Option<Cow<'de, str>> = None;
                let mut content = ContentNode::Null;
                let mut description: Option<Cow<'de, str>> = None;
                let mut image: Option<ImageData<'de>> = None;

                while let Some(CowStr(key)) = map.next_key::<CowStr<'de>>()? {
                    match key.as_ref() {
                        "type" => kind = map.next_value::<OptStr<'de>>()?.0,
                        "content" => content = map.next_value::<ContentNode<'de>>()?,
                        "description" => description = map.next_value::<OptStr<'de>>()?.0,
                        other if is_image_key(other) => {
                            image
                                .get_or_insert_with(ImageData::default)
                                .set_field(other, &mut map)?;
                        }
                        _ => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }

                Ok(match kind.as_deref() {
                    Some("structured-content") => GlossItem::Structured(Box::new(content)),
                    Some("image") => GlossItem::Image(Box::new(ImageGloss {
                        image: image.unwrap_or_default(),
                        description,
                    })),
                    _ => GlossItem::Other,
                })
            }

            ignore_visits!(GlossItem::Other, bool, num, null, seq);
        }

        deserializer.deserialize_any(GlossVisitor)
    }
}
