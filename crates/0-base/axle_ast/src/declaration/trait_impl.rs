//! `impl Trait for Type { … }` — a module-level block that gives a type
//! declared elsewhere (a primitive, `string`, a type of another crate) a trait
//! of the current crate.
//!
//! A type declared in the crate never goes through it: it names its traits in
//! its own header (`struct Rect : Area`), so each case has one spelling. The
//! block's methods are ordinary methods, checked against the trait's contract
//! by sema.

use axle_diagnostics::Span;

use super::function::Parameter;
use super::trait_decl::TraitMethod;
use crate::statement::Block;
use crate::types::AxleType;

/// `impl Trait for Target { methods }`.
#[derive(Debug, Clone)]
pub struct TraitImpl {
    /// The trait implemented, as written after `impl`.
    pub trait_ref: AxleType,
    /// The type the block equips, written after `for`.
    pub target: AxleType,
    pub methods: Vec<TraitImplMethod>,
    pub span: Span,
}

impl TraitImpl {
    /// The trait's own name, the last segment of what `impl` names
    /// (`geo::Shape` names `Shape`), or `None` when it names no type.
    pub fn trait_name(&self) -> Option<&str> {
        match &self.trait_ref {
            AxleType::Named { name, .. } => name.rsplit("::").next(),
            _ => None,
        }
    }

    /// Whether the trait is named with type arguments (`impl Source<i32> for …`).
    pub fn applies_type_arguments(&self) -> bool {
        matches!(&self.trait_ref, AxleType::Named { generic_args, .. } if !generic_args.is_empty())
    }

    /// The method answering `name`, if the block writes one.
    pub fn method(&self, name: &str) -> Option<&TraitImplMethod> {
        self.methods.iter().find(|m| m.name == name)
    }

    /// The contract methods this block does not write.
    pub fn unanswered<'a>(
        &'a self,
        contract: &'a [TraitMethod],
    ) -> impl Iterator<Item = &'a TraitMethod> + 'a {
        contract
            .iter()
            .filter(move |m| self.method(&m.name).is_none())
    }

    /// Every method pass 1 reserves a slot for: the callable methods, then the
    /// defaulted contract methods the block omits. An `unsupported` method
    /// answers the contract without a body, so it has no slot, and a method
    /// written twice has one slot, at its first occurrence.
    pub fn reserved_methods<'a>(&'a self, contract: &'a [TraitMethod]) -> Vec<ReservedSlot<'a>> {
        let mut reserved: Vec<ReservedSlot<'a>> = Vec::new();
        let callable = self
            .methods
            .iter()
            .filter(|m| matches!(m.body, TraitImplBody::Block(_)))
            .map(|m| (m.name.as_str(), m.span));
        let defaulted = self
            .unanswered(contract)
            .filter(|m| m.default_body.is_some())
            .map(|m| (m.name.as_str(), m.span));
        for (name, span) in callable.chain(defaulted) {
            if reserved.iter().all(|slot| slot.name != name) {
                reserved.push(ReservedSlot { name, span });
            }
        }
        reserved
    }
}

/// The function slot pass 1 reserves for one method of an impl block.
#[derive(Debug, Clone, Copy)]
pub struct ReservedSlot<'a> {
    /// The contract method the slot's body answers.
    pub name: &'a str,
    /// Where the slot's error body is reported if the block is refused.
    pub span: Span,
}

/// One method of an impl block: `fn name(self, …) : Ret { body }`.
#[derive(Debug, Clone)]
pub struct TraitImplMethod {
    pub name: String,
    /// The parameters as written, the receiver included.
    pub params: Vec<Parameter>,
    pub return_type: AxleType,
    pub throws: Vec<AxleType>,
    pub body: TraitImplBody,
    pub span: Span,
}

impl TraitImplMethod {
    /// The method's own signature as a contract method, so its body is lowered
    /// against the parameter names its author wrote.
    pub fn signature(&self) -> TraitMethod {
        TraitMethod {
            name: self.name.clone(),
            params: self.params.clone(),
            return_type: self.return_type.clone(),
            throws: self.throws.clone(),
            default_body: None,
            span: self.span,
        }
    }
}

/// The body of an impl-block method.
#[derive(Debug, Clone)]
pub enum TraitImplBody {
    /// `{ … }`
    Block(Block),
    /// `{ unsupported "msg" }` — answers the contract, so the bound holds, and
    /// is never callable.
    Unsupported(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span() -> Span {
        Span::new(0, 1)
    }

    fn method(name: &str, body: TraitImplBody) -> TraitImplMethod {
        TraitImplMethod {
            name: name.to_string(),
            params: Vec::new(),
            return_type: AxleType::I32,
            throws: Vec::new(),
            body,
            span: span(),
        }
    }

    fn callable() -> TraitImplBody {
        TraitImplBody::Block(Block::new(Vec::new(), span()))
    }

    fn contract(name: &str, default_body: Option<Block>) -> TraitMethod {
        TraitMethod {
            name: name.to_string(),
            params: Vec::new(),
            return_type: AxleType::I32,
            throws: Vec::new(),
            default_body,
            span: span(),
        }
    }

    fn block_of(methods: Vec<TraitImplMethod>) -> TraitImpl {
        TraitImpl {
            trait_ref: AxleType::Named {
                name: "geo::T".to_string(),
                generic_args: Vec::new(),
                is_dyn: false,
            },
            target: AxleType::I32,
            methods,
            span: span(),
        }
    }

    fn names(block: &TraitImpl, contract: &[TraitMethod]) -> Vec<String> {
        block
            .reserved_methods(contract)
            .iter()
            .map(|slot| slot.name.to_string())
            .collect()
    }

    #[test]
    fn test_reserved_methods_skip_unsupported_methods_and_repeat_no_name() {
        let block = block_of(vec![
            method("a", callable()),
            method("a", callable()),
            method("b", TraitImplBody::Unsupported("no".to_string())),
        ]);
        let contract = [contract("a", None), contract("b", None)];
        assert_eq!(names(&block, &contract), vec!["a"]);
    }

    #[test]
    fn test_reserved_methods_add_the_defaulted_methods_the_block_omits() {
        let block = block_of(vec![method("a", callable())]);
        let defaulted = contract("c", Some(Block::new(Vec::new(), span())));
        let contract = [contract("a", None), defaulted, contract("d", None)];
        assert_eq!(names(&block, &contract), vec!["a", "c"]);
    }

    #[test]
    fn test_trait_name_is_the_last_segment_of_the_written_path() {
        assert_eq!(block_of(Vec::new()).trait_name(), Some("T"));
    }
}
