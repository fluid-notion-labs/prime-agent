//! Markdown viewer: a renderer-neutral model ([`model`]) and a gpui view
//! ([`view`], feature `view`) that exposes real a11y roles.

// The view's flags are independent display toggles and its render body is one flat builder.
#![allow(clippy::struct_excessive_bools, clippy::too_many_lines)]

pub mod model;
#[cfg(feature = "view")]
pub mod view;

pub use model::{parse, Block, Doc, Inline, ListItem, Span};
#[cfg(feature = "view")]
pub use view::{LinkHandler, MdEvent, MdView};
