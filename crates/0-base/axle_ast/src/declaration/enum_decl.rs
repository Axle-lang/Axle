//! Enum declarations and their variants.

use axle_diagnostics::Span;

use super::function::FunctionDecl;
use crate::expression::Expression;
use crate::types::AxleType;

#[derive(Debug, Clone)]
pub struct EnumDecl {
    pub name: String,
    /// Backing integer type controlling the tag width (`enum E as i32`).
    /// `None` defaults to `i32` at lowering.
    pub backing: Option<AxleType>,
    pub variants: Vec<EnumVariant>,
    /// Inherent methods declared in the enum body (`fn area(self) : i32 {…}`).
    /// A value type dispatched statically, mirroring the struct-body method
    /// path; the receiver is the enum value.
    pub methods: Vec<FunctionDecl>,
    /// Traits this enum implements (`enum E : Speaks { … }`), by
    /// name — resolved to `TypeId`s at lowering. Mirrors the struct-body
    /// `implements` list; the enum value is boxed into a tagged class-box
    /// when it flows into a trait-typed slot.
    pub implements: Vec<String>,
    /// Whether the parser added the `from(raw)` conversion to `methods`.
    pub raw_conversion: RawConversion,
}

/// Whether an enum carries the `E::from(raw) : E | null` conversion the parser
/// synthesises for an enum whose variants carry no payload.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RawConversion {
    /// `methods` holds the synthesised `from`; the formatter, which prints what
    /// the author wrote, leaves it out.
    Synthesised,
    /// The enum has a payload, so there is no representation to convert from.
    #[default]
    NotOffered,
}

/// The name of the conversion an enum receives, `E::from(raw)`.
pub const RAW_CONVERSION: &str = "from";

impl EnumDecl {
    /// The methods the author wrote: every method but a synthesised `from`.
    /// An enum that receives one cannot declare its own, so the static `from`
    /// of such an enum is the synthesised one, wherever it sits in the list.
    pub fn written_methods(&self) -> impl Iterator<Item = &FunctionDecl> {
        let synthesised = self.raw_conversion;
        self.methods.iter().filter(move |m| match synthesised {
            RawConversion::Synthesised => !(m.is_static && m.name == RAW_CONVERSION),
            RawConversion::NotOffered => true,
        })
    }
}

#[derive(Debug, Clone)]
pub struct EnumVariant {
    pub name: String,
    pub fields: Vec<AxleType>,
    /// Explicit discriminant initializer (`Red = 5`). `None` auto-increments
    /// from the previous variant (`prev + 1`, or `0` for the first).
    pub discriminant: Option<Expression>,
    pub span: Span,
}
