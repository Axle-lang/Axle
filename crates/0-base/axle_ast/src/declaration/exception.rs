//! `exception Name [: Base [, Trait…]] { members }` declarations.
//!
//! Its own declaration rather than a flagged class. An exception is a distinct
//! circuit — rooted at `Exception`, never dispatched by reading an RTTI tag,
//! matched by `catch` through its own closure — and the keyword is the whole of
//! that fact. A consumer holding [`ExceptionDecl`] knows which circuit it has
//! without checking, and the exception path carries no field whose only fate is
//! to be diagnosed.
//!
//! The *body* grammar is a class's, which is why the members share
//! [`ClassMember`]. What differs is what the declaration may say around them.

use super::annotation::Annotation;
use super::class::ClassMember;
use super::function::{GenericParam, HasGenericParams};
use crate::types::AxleType;

#[derive(Debug, Clone)]
pub struct ExceptionDecl {
    pub name: String,
    /// The parent exception — an exception always derives an exception.
    /// `None` only for the root `Exception`, the one type that cannot derive
    /// itself.
    pub base: Option<AxleType>,
    /// The `:` entries of `exception E extends Base : Trait`. Sema
    /// refuses them (E0609): an exception keeps its `__type_id` in a trailing
    /// slot for the runtime `ExceptionPayload` ABI, and trait dispatch reads a
    /// leading one. They are parsed so the refusal can point at them.
    pub traits: Vec<AxleType>,
    pub members: Vec<ClassMember>,
    /// A `<T>` clause written on the declaration. Sema refuses it (E0001), and
    /// refuses it rather than dropping it: the fields are lowered first, so a
    /// silently dropped clause would leave them naming an unresolvable
    /// `TypeParam`.
    pub generic_params: Vec<GenericParam>,
    /// Annotations written above the declaration. Also present on the
    /// enclosing [`crate::declaration::Declaration`]; kept here so a consumer holding only
    /// this node reads them the same way, as a class and a struct do.
    pub annotations: Vec<Annotation>,
}

impl HasGenericParams for ExceptionDecl {
    fn generic_params(&self) -> &[GenericParam] {
        &self.generic_params
    }
}
