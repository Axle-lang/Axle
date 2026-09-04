//! Rendering for the extracted [`Module`] — the JSON model the Svelte
//! docs site consumes.
//!
//! Entry: an extracted [`crate::extract::Module`]. Exit: one
//! `{slug}.json` per module plus an `index.json`, carrying the
//! description, the parsed `@param` / `@return` / `@throws` tags, the
//! plain-text signatures, and the folded generic instantiations.
//!
//! Internal split:
//! - [`json`]: serialises a `Module` to `{slug}.json` + `index.json`.
//! - [`group`]: classifies free functions, routing class-construction
//!   factory shims to their class's constructor list.
//! - [`doc_block`]: the `DocBlock` doc-comment parser (`@param` /
//!   `@return` / `@throws` / …).
//! - [`markdown`]: the doc-comment Markdown subset, rendered to HTML.
//! - [`util`]: signature splitting, over the Markdown renderer.

mod doc_block;
mod group;
mod json;
mod markdown;
mod util;

pub use json::{render_index_json, render_module_json};
