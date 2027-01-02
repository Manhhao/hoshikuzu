#[cfg(feature = "books")]
pub mod book;
mod breakable_positions;
#[cfg(feature = "c_api")]
pub mod c_api;
#[cfg(feature = "tools")]
pub mod css;
#[cfg(not(feature = "tools"))]
#[cfg_attr(not(all(feature = "books", feature = "popup")), allow(dead_code))]
#[allow(clippy::enum_variant_names)]
mod css;
pub mod decoration;
pub mod display;
pub mod font;
pub mod geom;
pub mod layout;
pub mod paint;
#[cfg(any(feature = "books", feature = "popup"))]
mod pictures;
#[cfg(feature = "tools")]
pub mod platform;
#[cfg(not(feature = "tools"))]
#[cfg_attr(not(feature = "popup"), allow(dead_code, unused_imports))]
mod platform;
#[cfg(feature = "popup")]
pub mod popup;
pub mod sentence;
pub mod settings;
pub mod shape;
#[cfg(feature = "tools")]
pub mod stats;
#[cfg(not(feature = "tools"))]
pub(crate) mod stats;
#[cfg(feature = "tools")]
pub mod style;
#[cfg(not(feature = "tools"))]
#[cfg_attr(not(feature = "books"), allow(dead_code))]
mod style;
#[cfg(any(feature = "books", feature = "popup"))]
mod svg;
#[cfg(feature = "tools")]
pub mod tree;
#[cfg(not(feature = "tools"))]
#[cfg_attr(not(feature = "books"), allow(dead_code))]
mod tree;
