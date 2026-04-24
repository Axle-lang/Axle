//! Rust-style `use` declarations.
//!
//! `.claude/audit/AXLE_IMPORTS_MIGRATION_ROADMAP.md` tracks the
//! migration from the TS-shaped `import { X } from "std/io";` to
//! `use std::io::X;`. Phase 1 adds the lexer token (`Token::Use`),
//! the AST shapes below, and the parser. Sema keeps consuming the
//! legacy `ImportDecl` until a follow-up phase ports it to the new
//! shape — the two coexist during the rollout.
//!
//! # Shapes covered by the grammar
//!
//! ```text
//! use std::io;                              // Module
//! use std::io::println;                     // Leaf { alias: None }
//! use std::io::println as log;              // Leaf { alias: Some("log") }
//! use std::io::{println, eprintln};         // Group (two Leaves)
//! use std::io::{println, eprintln as err};  // Group with aliases
//! use std::{io, system};                    // Group of modules
//! use std::{io::println, system::sleep};    // Group with nested leafs
//! use std::{io::{println, eprintln}};       // Nested groups
//! ```
//!
//! The payload is deliberately more expressive than the legacy
//! `ImportDecl` so the migration can surface shapes that were
//! previously impossible (module-level binding for call-site paths
//! like `io::println(...)`).

use axle_common::Span;

/// A single path segment — one identifier between `::` separators.
#[derive(Debug, Clone)]
pub struct PathSegment {
    pub name: String,
    pub span: Span,
}

/// Top-level `use` declaration produced by `parser::parse_use`.
///
/// `path` is the sequence of identifiers before whichever shape the
/// `tree` represents. For `use std::io::{println, eprintln};`:
///   - `path = [std, io]`
///   - `tree = Group([Leaf{println}, Leaf{eprintln}])`
///
/// For `use std::io::println as log;`:
///   - `path = [std, io]`
///   - `tree = Leaf { name: "println", alias: Some("log") }`
///
/// For `use std::io;`:
///   - `path = [std]`
///   - `tree = Leaf { name: "io", alias: None }` **at parse time**.
///
/// Sema decides whether that final `Leaf` is a module-level binding
/// or a leaf symbol by consulting `StdlibMetadata` — the AST
/// consistently stores it as `Leaf { alias: None }` to keep the
/// parser shape-agnostic.
#[derive(Debug, Clone)]
pub struct UseDecl {
    pub path: Vec<PathSegment>,
    pub tree: UseTree,
    pub span: Span,
}

/// The tail of a `use` declaration after the shared path prefix.
#[derive(Debug, Clone)]
pub enum UseTree {
    /// A single symbol (or, at parse time, a module named like a
    /// symbol — sema disambiguates). `alias` corresponds to
    /// `as name`.
    Leaf {
        name: String,
        alias: Option<String>,
        span: Span,
    },
    /// `{ item1, item2, ... }` — a braced group. Empty groups are
    /// rejected by the parser with `ERR_USE_EMPTY_GROUP`.
    Group(Vec<UseItem>),
}

/// One entry inside a `{}` group.
#[derive(Debug, Clone)]
pub enum UseItem {
    /// `name` or `name as alias`.
    Leaf {
        name: String,
        alias: Option<String>,
        span: Span,
    },
    /// `segment::subtree` — a path prefix nested inside a group.
    ///
    /// ```text
    /// use std::{io::{println, eprintln}, system::sleep};
    /// //           ^^^^^^^^^^^^^^^^^^^^^  ^^^^^^^^^^^^^^
    /// //           Nested                 Nested
    /// ```
    Nested {
        segment: PathSegment,
        tree: UseTree,
    },
}
