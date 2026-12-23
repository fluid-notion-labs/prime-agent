//! Markdown viewer: a renderer-neutral model ([`model`]) and a gpui view
//! ([`view`], feature `view`) that exposes real a11y roles.

pub mod model;
#[cfg(feature = "view")]
pub mod view;

pub use model::{Block, Doc, Inline, ListItem, Span, parse};
#[cfg(feature = "view")]
pub use view::{LinkHandler, MdEvent, MdView};
