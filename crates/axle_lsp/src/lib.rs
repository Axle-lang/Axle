//! Axle Language Server (L.0 scaffold).
//!
//! This crate provides the [`AxleLanguageServer`] implementation of
//! [`tower_lsp::LanguageServer`] together with the per-document state,
//! analysis pipeline, and LSP feature modules.
//!
//! L.0 delivers:
//!
//! - `initialize` / `initialized` / `shutdown` plumbing,
//! - `textDocument/{didOpen,didChange,didClose}` updating an in-memory
//!   document store,
//! - an empty `textDocument/publishDiagnostics` pushed on open/change
//!   so clients verify the round-trip.
//!
//! Every other handler returns `Ok(None)` or `Ok(default)` so future
//! phases (L.1 stdlib, L.2 diagnostics / hover / go-to-def, L.3
//! completion / references / rename) can fill them in without
//! destabilising the scaffold.

pub mod analysis;
pub mod completion;
pub mod diagnostics;
pub mod document;
pub mod goto;
pub mod hover;
pub mod server;
pub mod stdlib;

pub use server::AxleLanguageServer;
