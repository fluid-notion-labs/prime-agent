//! Text-size scale for merida's full-screen views.
//!
//! The transcript row size is the reference that anchors the scale. A view that
//! sets no text size of its own inherits gpui's 16px default and reads larger than
//! the chat; taking the reference size keeps it at the transcript's scale.

use gpui::{Pixels, px};

/// The transcript row size: the reference of the text-size scale.
pub(crate) const TRANSCRIPT: Pixels = px(13.0);
