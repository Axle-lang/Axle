//! The module-level export shapes: a module's contents, its types and its
//! constants.

use serde::{Deserialize, Serialize};

use axle_hir_core::naming::Visibility;

use super::class_export::{HirClassExport, HirTraitExport};
use super::function_export::HirFunctionExport;
use super::type_ref::HirTypeRef;

/// Export view of one HIR module. Deliberately flat and
/// tree-allocation-free — the full bodies of non-native functions
/// live inside `stdlib.bc`, not here.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HirModuleExport {
    pub types: Vec<HirTypeExport>,
    pub functions: Vec<HirFunctionExport>,
    pub classes: Vec<HirClassExport>,
    /// `#[serde(default)]` so older blobs without this field
    /// deserialise as "no traits".
    #[serde(default)]
    pub traits: Vec<HirTraitExport>,
    /// Module-level `pub const` declarations. `#[serde(default)]` so a blob
    /// built before they crossed deserialises as "no constants".
    #[serde(default)]
    pub consts: Vec<HirConstExport>,
}

/// A type declared in a stdlib module (`struct`, `enum`,
/// `type` alias, …).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HirTypeExport {
    pub name: String,
    pub kind: HirTypeExportKind,
    /// Raw `/** … */` doc text recovered from the `.axle` source at
    /// build time (description + `@tag` lines, framing stripped),
    /// surfaced by the LSP on hover / completion. `None` when the
    /// declaration carries no doc block.
    #[serde(default)]
    pub doc: Option<String>,
}

/// Flavour of a declared type.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HirTypeExportKind {
    /// Struct with its declared fields, in layout order.
    ///
    /// The field record carries what a *literal* of the struct needs on the
    /// other side of the boundary, which is more than the type: the rung
    /// that decides whether a user may name the field, and the constant a
    /// field left out of the literal falls back to. Without the second, a
    /// stdlib struct is only writable by naming every field (E0743), which
    /// is exactly what a defaulted record exists to avoid.
    Struct { fields: Vec<HirStructFieldExport> },
    /// Enum with its backing integer type and `(variant, discriminant)`
    /// pairs in declaration order. The discriminants are carried (not
    /// re-derived positionally) so an explicit `Red = 5` survives the
    /// round-trip into a user compilation unit.
    Enum {
        backing: HirTypeRef,
        variants: Vec<(String, i128)>,
    },
    /// Type alias to another type.
    Alias { target: HirTypeRef },
    /// Opaque: user code never sees the inside — e.g. runtime
    /// handles represented as `i64` or `i32`.
    Opaque,
}

/// One field of an exported struct.
///
/// Separate from [`HirFieldExport`], which a class uses: a class's fields are
/// written by its constructor, so no default crosses with them. A struct's are
/// written by a literal, and the literal is on the other side.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HirStructFieldExport {
    pub name: String,
    pub ty: HirTypeRef,
    pub visibility: Visibility,
    /// The declaration's `= <literal>`, when it has one.
    ///
    /// A constant and not an expression: what crosses is a value the
    /// consuming side re-materialises as a literal at each construction
    /// site, and an arbitrary expression would need its whole environment —
    /// the names it reads, the functions it calls — to come with it. A
    /// stdlib struct whose default is not a literal is refused at build
    /// time rather than exported half-way.
    #[serde(default)]
    pub default: Option<ConstDefault>,
}

/// A field default that survives the boundary: one literal.
///
/// The four shapes a stdlib option record needs. Anything else is a build
/// error where the struct is declared, so the refusal names the field rather
/// than surfacing as a missing default in somebody's user program.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ConstDefault {
    Int(i128),
    Float(f64),
    Bool(bool),
    Text(String),
}

/// A module-level `pub const` a stdlib module declares.
///
/// The fourth thing a `use` leaf can name, after a function, a class and a
/// type. Without it a constant is reachable only from the module that
/// declares it, so a sibling that needs the value copies it — the drift the
/// constant exists to prevent.
///
/// The value crosses as a [`ConstDefault`], for the reason a field default
/// does: what the consuming side re-materialises is a literal, and an
/// arbitrary expression would need its whole environment to come with it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HirConstExport {
    pub name: String,
    pub ty: HirTypeRef,
    pub value: ConstDefault,
    /// Raw `/** … */` doc text, for the LSP.
    #[serde(default)]
    pub doc: Option<String>,
}
