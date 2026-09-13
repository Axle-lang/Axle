//! Class declarations, their members, and constructors.

use axle_diagnostics::Span;

use super::annotation::Annotation;
use super::extern_abi::ExternAbi;
use super::function::{FunctionDecl, GenericParam, Parameter};
use super::struct_decl::StructField;
use crate::statement::Block;
use crate::types::AxleType;
use crate::Visibility;

#[derive(Debug, Clone)]
pub struct ClassDecl {
    pub name: String,
    pub base_class: Option<AxleType>,
    pub traits: Vec<AxleType>,
    pub members: Vec<ClassMember>,
    pub generic_params: Vec<GenericParam>,
    /// Conditional method groups: `when T: Ord { … }` — methods that
    /// exist on an instantiation only when the gated type parameter
    /// satisfies the listed bounds. Empty for a non-generic class or one
    /// with no `when` block. Sema's bound-verification pass gates them.
    pub when_blocks: Vec<WhenBlock>,
    pub is_exception: bool,
    /// `extern "C" class Name { … }` — the layout is that ABI's, so nothing
    /// may reorder its fields or fold a child into it. What the marker is to a
    /// call, it is here to a layout: a declaration that the shape belongs to
    /// the other side of the boundary and is not the compiler's to improve.
    pub extern_abi: Option<ExternAbi>,
    /// Annotations written above this declaration.
    ///
    /// Also present on the enclosing [`crate::Declaration`]; kept here so a
    /// consumer holding only the `ClassDecl` — the stdlib build's metadata
    /// prediscovery, sema's type lowering — reads them the same way, and so a
    /// class is no different from a struct, which has carried its own since the
    /// beginning.
    pub annotations: Vec<Annotation>,
}

impl ClassDecl {
    /// The class's `static` fields — class-level storage, one slot for the
    /// class rather than one per instance, so they are excluded from the
    /// instance layout and registered as globals named `Class::FIELD`.
    ///
    /// A query about the declaration, so it lives on the declaration: every
    /// consumer that wants them otherwise re-spells the same
    /// `members.iter().filter_map(…)` over `ClassMember::Field`, and two
    /// spellings of one question drift the day a member kind is added.
    pub fn static_fields(&self) -> impl Iterator<Item = &StructField> {
        self.members.iter().filter_map(|m| match m {
            ClassMember::Field(f) if f.is_static => Some(f),
            _ => None,
        })
    }

    /// The `static` fields visible outside the class's own file — the ones a
    /// dependent crate may name. `pub(file)` and the unmarked rung are as
    /// private across a crate boundary as a `pub(file)` method is.
    pub fn public_static_fields(&self) -> impl Iterator<Item = &StructField> {
        self.static_fields()
            .filter(|f| f.visibility == Visibility::Public)
    }
}

/// A `when T: A + B { fn … }` conditional-method group inside a generic
/// class body. The methods are available only on instantiations whose
/// `type_param` argument satisfies every bound.
#[derive(Debug, Clone)]
pub struct WhenBlock {
    pub type_param: String,
    pub bounds: Vec<String>,
    pub methods: Vec<FunctionDecl>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ClassMember {
    Field(StructField),
    Method(FunctionDecl),
    Constructor(ConstructorDecl),
    Destructor(Block),
}

#[derive(Debug, Clone)]
pub struct ConstructorDecl {
    pub params: Vec<Parameter>,
    /// Exception types the constructor may raise, declared with the
    /// `! E1, E2` error set after the parameter list. A `new X(...)`
    /// expression propagates these to its caller exactly like a call.
    pub throws: Vec<AxleType>,
    pub body: Block,
}
