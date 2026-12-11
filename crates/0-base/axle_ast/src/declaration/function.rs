//! Function declarations and their parameter / generic shapes.

use axle_common::abi::fn_name;
use axle_diagnostics::Span;

use super::annotation::Annotation;
use super::extern_abi::ExternLink;
use super::variable::OwnershipKind;
use super::Visibility;
use crate::statement::Block;
use crate::types::AxleType;

/// The receiver-parameter name a method declares (`self`). The parser
/// emits exactly this string for a `self` / `mut self` / `own self`
/// receiver, so every AST-side receiver derivation reads it from here.
///
/// The spelling itself is anchored once in
/// [`axle_common::abi::fn_name::SELF_RECEIVER`], shared with the HIR and
/// codegen sides so the three can never disagree on it.
pub const SELF_RECEIVER_NAME: &str = fn_name::SELF_RECEIVER;

/// The separator between a trait path and the method name a type body gives
/// it (`fn geo::Shape::v`), the path separator of the language.
pub const TRAIT_PATH_SEP: &str = "::";

/// The receiver a method declares in its first parameter position.
///
/// First-class encoding of what today is spread across a `self`-named,
/// [`AxleType::Inferred`] parameter carrying an [`OwnershipKind`]. Deriving
/// the receiver from that spelling (name + sentinel type) is fragile — the
/// property "this method has a `mut self` receiver" is what consumers need,
/// not "the first param happens to be named `self`". [`ReceiverKind`] names
/// that property directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiverKind {
    /// No receiver — a free function or an associated (`static fn`) function.
    None,
    /// `self` — read-only borrow receiver (the caller keeps ownership).
    Borrowed,
    /// `mut self` — mutable borrow receiver.
    Mut,
    /// `own self` — ownership-transfer receiver (the receiver is consumed).
    Own,
}

/// The `extern "<abi>" from "<lib>" { … }` block an imported function was
/// written in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternBlockOrigin {
    /// The library the block named.
    pub lib: String,
    /// How many of the function's leading [`FunctionDecl::annotations`] the
    /// block wrote, ahead of the member's own.
    ///
    /// The parser copies the block's annotations onto every member so sema
    /// reads one shape; this count is what lets a formatter put them back on
    /// the block head instead of repeating them on each member.
    pub block_annotation_count: usize,
    /// The whole block: from its first annotation, or its `extern` keyword when
    /// it has none, through the closing `}`.
    ///
    /// Every member of one block carries the same span and no two blocks do,
    /// which is what makes it the block's identity — the desugared members
    /// share nothing else a consumer could group them by without comparing
    /// what the author happened to write on both.
    pub block: Span,
}

#[derive(Debug, Clone)]
pub struct FunctionDecl {
    pub name: String,
    /// From the member's first token — an annotation, a modifier or `fn` —
    /// through its body. The body's own span starts at `{`; a consumer that
    /// measures the blank lines above the member or attaches a trailing
    /// comment needs the member's region instead.
    pub span: Span,
    pub params: Vec<Parameter>,
    pub return_type: AxleType,
    /// The source wrote the `: T` clause. `return_type` is `Void` for both
    /// `fn f()` and `fn f() : void`, so only this tells them apart.
    pub return_clause_written: bool,
    pub body: Block,
    /// Exception types that can be thrown (must be classes extending Exception).
    pub throws: Vec<AxleType>,
    pub is_synchronized: bool,
    pub is_async: bool,
    /// `extern "C" fn …` — the function sits on the C boundary, and which
    /// way it crosses.
    ///
    /// The direction is decided by the presence of a body, at the one
    /// place that can see it (the parser): `;` imports a foreign symbol,
    /// `{ … }` exports one. It rides here with the ABI rather than in a
    /// second field, so a declaration cannot be an import under one and an
    /// export under the other.
    pub extern_link: Option<ExternLink>,
    /// Class-level `static fn` — no implicit `self` parameter, dispatched
    /// via the class name (`Math.sqrt(x)`) rather than an instance. Always
    /// `false` for free functions; the parser sets it on class members
    /// declared with the `static` modifier. Sema and codegen treat it as a
    /// regular method; the flag is carried on the AST for a static-dispatch
    /// pass to read.
    pub is_static: bool,
    pub generic_params: Vec<GenericParam>,
    /// The `extern "<abi>" from "<lib>" { … }` block this function was
    /// written in, for the imports it expanded to.
    ///
    /// The block is sugar — each member becomes an ordinary
    /// [`ExternLink::Import`](crate::declaration::ExternLink) declaration, which is what
    /// keeps sema and codegen from needing a second path — and the library
    /// is the one thing the long form cannot say. Carried here so the
    /// desugaring is *reversible*: a formatter that could not tell which
    /// block a declaration came from would print the long form and drop
    /// the name, which is the link line's only source.
    pub extern_from: Option<ExternBlockOrigin>,

    /// Annotations written above this function.
    ///
    /// A free function's also sit on its enclosing [`crate::declaration::Declaration`]; a
    /// **class method** has no such wrapper, so this is the only place its
    /// annotations can live — and reading them here means one code path serves
    /// both.
    pub annotations: Vec<Annotation>,

    /// The rung this function sits at, from its optional leading marker.
    ///
    /// Lives here for the reason `annotations` does: a **class method** has no
    /// enclosing [`crate::declaration::Declaration`] to carry it, and a member's rung is
    /// read on the same path whether it was written on a method or a field.
    ///
    /// [`Visibility::Private`] is the absence of a marker, and what that
    /// smallest scope *is* depends on the declaration form — the declaring
    /// class for a `class` member, the declaring file for a `struct` one. That
    /// resolution happens when the declaration is lowered, so what a consumer
    /// reads here is the rung as written.
    pub visibility: Visibility,
}

impl FunctionDecl {
    /// The method's own name: `v` for `fn v` and for `fn geo::Shape::v`.
    ///
    /// A method of a type body may name the trait it serves before its name,
    /// so two traits that each declare `v` get one body each. `name` keeps the
    /// whole spelling, which is the member's key: two such methods are two
    /// members, and a bare call `c.v()` does not reach either by that key.
    pub fn member_name(&self) -> &str {
        match self.name.rsplit_once(TRAIT_PATH_SEP) {
            Some((_, member)) => member,
            None => &self.name,
        }
    }

    /// The trait path a method names before its own name (`geo::Shape` for
    /// `fn geo::Shape::v`), or `None` for a plain method.
    pub fn served_trait(&self) -> Option<&str> {
        self.name.rsplit_once(TRAIT_PATH_SEP).map(|(path, _)| path)
    }

    /// The receiver this function *syntactically* declares, independent of
    /// the `static` modifier. Reads the leading `self`-named,
    /// [`AxleType::Inferred`] parameter and maps its [`OwnershipKind`] to a
    /// [`ReceiverKind`]. Returns [`ReceiverKind::None`] when the first
    /// parameter is an ordinary argument.
    ///
    /// This is the single place the `self` sentinel is decoded: consumers
    /// read the receiver as a property instead of re-deriving it from the
    /// parameter's spelling. A `static fn foo(self)` still reports its
    /// spelled receiver here — use [`FunctionDecl::is_instance_method`] for
    /// the effective instance-vs-associated decision, which folds in
    /// [`FunctionDecl::is_static`].
    pub fn receiver_kind(&self) -> ReceiverKind {
        let Some(first) = self.params.first() else {
            return ReceiverKind::None;
        };
        if first.name != SELF_RECEIVER_NAME || !matches!(first.param_type, AxleType::Inferred) {
            return ReceiverKind::None;
        }
        match first.ownership {
            OwnershipKind::Borrowed => ReceiverKind::Borrowed,
            OwnershipKind::Mutable => ReceiverKind::Mut,
            OwnershipKind::Owned => ReceiverKind::Own,
        }
    }

    /// `true` when this function is an instance method: it declares a `self`
    /// receiver *and* is not an explicit `static fn`. This is the effective
    /// dispatch decision — an associated function (`static fn`, even one that
    /// spells `self`) returns `false`, matching the method-lowering gate.
    pub fn is_instance_method(&self) -> bool {
        !self.is_static && !matches!(self.receiver_kind(), ReceiverKind::None)
    }

    /// `true` for an `extern "C" fn m(self, …)`: a native declaration that is
    /// not `static`. This is the shape that makes a stdlib class's instances
    /// native `i64` handles — the paired Rust shim takes the handle as its
    /// first parameter — so the stdlib build reads it wherever it must agree
    /// with the compiler's handle verdict
    /// (`axle_sema_lowering::hir_builder::stdlib_class::handle_verdict`): when it
    /// writes the export's `is_native` flag that verdict reads, and when it
    /// refuses a handle class a fallible constructor.
    ///
    /// The receiver is deliberately **not** part of the predicate, unlike
    /// [`Self::is_instance_method`] one line up. The verdict this must agree
    /// with reads `is_native && !is_static` off the export and nothing else,
    /// so asking a third question here would key the build's refusal on a set
    /// the compiler's does not — which is the drift the pair exists to close.
    pub fn is_native_instance_method(&self) -> bool {
        matches!(self.extern_link, Some(ExternLink::Import(_))) && !self.is_static
    }
}

#[derive(Debug, Clone)]
pub struct Parameter {
    pub name: String,
    pub param_type: AxleType,
    pub ownership: OwnershipKind,
    pub span: Span,
    pub noalias: bool,
}

#[derive(Debug, Clone)]
pub struct GenericParam {
    pub name: String,
    /// The trait names of the bound list (`A` and `B` in `T : A + B<E>`).
    pub constraints: Vec<String>,
    /// The type arguments written on each bound, index-aligned with
    /// [`Self::constraints`]; an empty entry is a bound written bare. Sema reads
    /// the names alone, so the arguments exist for the consumer that prints the
    /// source back.
    pub constraint_args: Vec<Vec<AxleType>>,
    pub span: Span,
}

/// One trait bound as written: its name and the type arguments after it.
#[derive(Debug, Clone, Copy)]
pub struct TraitBound<'a> {
    /// The trait's name.
    pub name: &'a str,
    /// The type arguments written after the name; empty for a bare bound.
    pub arguments: &'a [AxleType],
}

impl GenericParam {
    /// The bound list as written, in order.
    pub fn bounds(&self) -> impl Iterator<Item = TraitBound<'_>> {
        trait_bounds(&self.constraints, &self.constraint_args)
    }
}

/// Pair a bound list's names with the arguments recorded beside them.
///
/// The two lists are written together by the parser, so a missing entry is a
/// bound with no arguments rather than a reason to drop the bound.
pub(crate) fn trait_bounds<'a>(
    names: &'a [String],
    arguments: &'a [Vec<AxleType>],
) -> impl Iterator<Item = TraitBound<'a>> {
    names.iter().enumerate().map(|(i, name)| TraitBound {
        name,
        arguments: arguments.get(i).map(Vec::as_slice).unwrap_or(&[]),
    })
}

/// A declaration that may carry a type-parameter clause (`<A, B : Bound>`).
pub trait HasGenericParams {
    /// The clause as written, in declaration order.
    fn generic_params(&self) -> &[GenericParam];

    /// The declared names, in declaration order — the positions a
    /// `TypeParam(i)` indexes.
    fn generic_param_names(&self) -> Vec<String> {
        self.generic_params()
            .iter()
            .map(|param| param.name.clone())
            .collect()
    }
}

impl HasGenericParams for FunctionDecl {
    fn generic_params(&self) -> &[GenericParam] {
        &self.generic_params
    }
}
