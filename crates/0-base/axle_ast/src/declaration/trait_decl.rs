//! Trait declarations — the named, open capability contract.
//!
//! A `trait` names the method signatures a type must provide, optionally
//! with a default body. A type satisfies it through its `:` supertype chain,
//! or through an `impl` block declared inside the trait for a concrete type
//! that cannot carry the clause itself.

use axle_diagnostics::Span;

use super::annotation::Annotation;
use super::function::{GenericParam, HasGenericParams, Parameter};
use crate::expression::Expression;
use crate::statement::{Block, Statement, StatementKind};
use crate::types::AxleType;
use crate::NodeId;

/// `trait Name<...> : Super1, Super2 { … }`.
#[derive(Debug, Clone)]
pub struct TraitDecl {
    pub name: String,
    pub generic_params: Vec<GenericParam>,
    /// Capabilities a conforming type must also satisfy.
    pub supertraits: Vec<AxleType>,
    /// Method signatures, each optionally carrying a default body.
    pub methods: Vec<TraitMethod>,
    /// `impl Type : Trait { method => body }` blocks — the trait's home
    /// implementations.
    pub impls: Vec<TraitImpl>,
    pub annotations: Vec<Annotation>,
    /// Span of the trait identifier (LSP goto-definition / outline).
    pub span: Span,
}

impl HasGenericParams for TraitDecl {
    fn generic_params(&self) -> &[GenericParam] {
        &self.generic_params
    }
}

/// One `impl Type : Trait { … }` block.
#[derive(Debug, Clone)]
pub struct TraitImpl {
    /// The trait named after `:`; sema requires it to be the enclosing trait.
    pub trait_name: String,
    /// The receiver type this block equips.
    pub target: AxleType,
    pub methods: Vec<TraitImplMethod>,
    pub span: Span,
}

impl TraitImpl {
    /// The arm answering `name`, if the block writes one.
    pub fn arm(&self, name: &str) -> Option<&TraitImplMethod> {
        self.methods.iter().find(|m| m.name == name)
    }

    /// The contract methods this block does not name an arm for.
    pub fn unanswered<'a>(
        &'a self,
        contract: &'a [TraitMethod],
    ) -> impl Iterator<Item = &'a TraitMethod> + 'a {
        contract.iter().filter(move |m| self.arm(&m.name).is_none())
    }

    /// Every method pass 1 reserves a slot for: the block's arms, then the
    /// defaulted contract methods it omits.
    pub fn reserved_methods<'a>(&'a self, contract: &'a [TraitMethod]) -> Vec<(&'a str, Span)> {
        let mut reserved: Vec<(&str, Span)> = self
            .methods
            .iter()
            .map(|m| (m.name.as_str(), m.span))
            .collect();
        reserved.extend(
            self.unanswered(contract)
                .filter(|m| m.default_body.is_some())
                .map(|m| (m.name.as_str(), m.span)),
        );
        reserved
    }
}

/// One `method => body` arm of an impl block.
#[derive(Debug, Clone)]
pub struct TraitImplMethod {
    pub name: String,
    pub body: TraitImplBody,
    pub span: Span,
}

/// The right side of an impl-block arm.
#[derive(Debug, Clone)]
pub enum TraitImplBody {
    /// `method => expr`
    Expr(Expression),
    /// `method => { … }`
    Block(Block),
    /// `method => unsupported "msg"` — satisfies the bound, is not callable.
    Unsupported(String),
}

impl TraitImplBody {
    /// The arm as a returnable block; `None` for `unsupported`.
    pub fn as_block(&self, span: Span) -> Option<Block> {
        match self {
            Self::Block(block) => Some(block.clone()),
            Self::Expr(expr) => Some(Block::new(
                vec![Statement::new(
                    StatementKind::Return(Some(expr.clone())),
                    span,
                    NodeId::new(0),
                )],
                span,
            )),
            Self::Unsupported(_) => None,
        }
    }
}

/// A type-level pattern — the left side of a `match type` arm. Sema decides
/// which `<...>` arguments of a constructor pattern are fresh binders.
#[derive(Debug, Clone)]
pub enum TypePattern {
    /// An exact type or a constructor pattern binding type variables:
    /// `i32`, `User`, `Vec<E>`, `HashMap<K, V>`, `T?`.
    Type(AxleType),
    /// A `|`-separated alternation: `i8 | i16 | i32 | i64`.
    AnyOf(Vec<AxleType>),
    /// `_` — the catch-all, lowest specificity.
    Wildcard,
    /// `_ where Self: A + B` — a blanket guarded by trait bounds.
    WildcardWhere(Vec<AxleType>),
}

/// One method on a trait: a required signature, optionally with a default
/// body shared by every implementer that does not override it.
#[derive(Debug, Clone)]
pub struct TraitMethod {
    pub name: String,
    pub params: Vec<Parameter>,
    pub return_type: AxleType,
    /// Exception types the method may throw.
    pub throws: Vec<AxleType>,
    /// `Some` when the trait supplies a default body.
    pub default_body: Option<Block>,
    pub span: Span,
}
