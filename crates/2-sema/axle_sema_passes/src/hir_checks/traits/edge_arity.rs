//! Type-argument arity of a class's trait clause — `E0001`.
//!
//! A class that lists a trait states how many type arguments it gives it, and
//! the trait states how many it declares: `class C : Iterator<i32, i32>` over
//! `trait Iterator<T>` gives two where one is declared, and a bare
//! `class C : Iterator` gives none.
//!
//! Entry: a lowered program whose class edges
//! ([`HirProgram::trait_edge_args`]) were recorded by the class's lowering.
//!
//! Exit: one diagnostic per edge whose count disagrees with its trait.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;

use axle_hir::program::{HirProgram, HirTypeDef, TraitEdgeArgs};

use crate::error::SemanticError;

/// Report every edge of `program` whose argument count differs from the
/// declared parameter count of its trait.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    errors.extend(
        program
            .trait_edge_args
            .iter()
            .filter_map(|edge| EdgeCheck { program, edge }.arity_mismatch()),
    );
}

/// The class a clause was written on and the trait it lists.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct EdgeKey {
    class: TypeId,
    trait_id: TypeId,
}

/// The class-to-trait edges whose clause gives the wrong number of type
/// arguments, instantiations included.
///
/// A signature read against the wrong arguments says nothing about the class, so
/// the conformance check consults this set and leaves such an edge to the
/// arity diagnostic alone. The set is asked about the class being checked, and
/// answers for the clause that class inherits when a base wrote it.
pub(crate) struct MismatchedEdges<'p> {
    program: &'p HirProgram,
    edges: HashSet<EdgeKey>,
}

impl<'p> MismatchedEdges<'p> {
    /// The edges of `program` whose count disagrees with their trait.
    pub(crate) fn of(program: &'p HirProgram) -> Self {
        let edges = program
            .trait_edge_args
            .iter()
            .filter(|edge| EdgeCheck { program, edge }.count_disagrees())
            .map(|edge| EdgeKey {
                class: edge.class,
                trait_id: edge.trait_id,
            })
            .collect();
        MismatchedEdges { program, edges }
    }

    /// Whether the clause by which `class` — or the nearest base that wrote
    /// one — lists `trait_id` has the wrong count.
    pub(crate) fn contains(&self, class: TypeId, trait_id: TypeId) -> bool {
        self.program.edge_of(class, trait_id).is_some_and(|edge| {
            self.edges.contains(&EdgeKey {
                class: edge.class,
                trait_id: edge.trait_id,
            })
        })
    }
}

/// One class-to-trait edge, read against the program that declares both ends.
struct EdgeCheck<'p> {
    program: &'p HirProgram,
    edge: &'p TraitEdgeArgs,
}

impl EdgeCheck<'_> {
    /// Whether the edge gives its trait a different number of arguments than the
    /// trait declares parameters. An edge to a non-trait agrees by default: the
    /// diagnostic belongs to whoever refused the clause.
    fn count_disagrees(&self) -> bool {
        match self.program.type_def(self.edge.trait_id) {
            HirTypeDef::Trait { type_params, .. } => self.edge.args.len() != type_params.len(),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => false,
        }
    }

    /// The diagnostic for this edge, or `None` when its count matches.
    ///
    /// An instantiation carries its template's edge with the arguments
    /// substituted, so only the template — the declaration the author wrote —
    /// is reported, once. An `exception` is a class on its own circuit and is
    /// held to the same count, so the arity is reported beside the refusal of
    /// its trait.
    fn arity_mismatch(&self) -> Option<SemanticError> {
        let HirTypeDef::Trait {
            name, type_params, ..
        } = self.program.type_def(self.edge.trait_id)
        else {
            return None;
        };
        let span = match self.program.type_def(self.edge.class) {
            HirTypeDef::Class {
                template_id: None,
                span,
                ..
            }
            | HirTypeDef::Exception { span, .. } => *span,
            HirTypeDef::Class {
                template_id: Some(_),
                ..
            }
            | HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => return None,
        };
        self.count_disagrees().then(|| {
            SemanticError::trait_arity_mismatch(name, type_params.len(), self.edge.args.len(), span)
        })
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ty::HirType;

    use super::*;

    fn trait_with(params: &[&str]) -> HirTypeDef {
        HirTypeDef::Trait {
            name: "Source".into(),
            type_params: params.iter().map(|p| p.to_string()).collect(),
            methods: Vec::new(),
            extends: Vec::new(),
            span: Span::new(0, 1),
        }
    }

    fn exception() -> HirTypeDef {
        HirTypeDef::Exception {
            name: "Boom".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            span: Span::new(0, 1),
        }
    }

    fn class(base: Option<TypeId>) -> HirTypeDef {
        HirTypeDef::Class {
            name: "C".into(),
            base,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::new(0, 1),
            facts: Default::default(),
        }
    }

    fn mismatches(args: Vec<HirType>, params: &[&str]) -> usize {
        let mut p = HirProgram::new();
        let source = p.push_type(trait_with(params));
        let class = p.push_type(exception());
        p.record_trait_edge_args(TraitEdgeArgs {
            class,
            trait_id: source,
            args,
        });
        let mut errors = Vec::new();
        check(&p, &mut errors);
        errors.len()
    }

    /// A bare clause on a one-parameter trait gives zero arguments where one is
    /// declared.
    #[test]
    fn test_bare_edge_on_a_generic_trait_is_a_mismatch() {
        assert_eq!(mismatches(Vec::new(), &["T"]), 1);
    }

    /// The exception circuit is held to the same count.
    #[test]
    fn test_exception_edge_with_too_many_arguments_is_a_mismatch() {
        assert_eq!(mismatches(vec![HirType::I32, HirType::I32], &["T"]), 1);
    }

    /// The set names the edge a clause got wrong and no other.
    #[test]
    fn test_mismatched_edges_name_only_the_wrong_clause() {
        let mut p = HirProgram::new();
        let source = p.push_type(trait_with(&["T"]));
        let wrong = p.push_type(exception());
        let right = p.push_type(exception());
        p.record_trait_edge_args(TraitEdgeArgs {
            class: wrong,
            trait_id: source,
            args: Vec::new(),
        });
        p.record_trait_edge_args(TraitEdgeArgs {
            class: right,
            trait_id: source,
            args: vec![HirType::I32],
        });
        let mismatched = MismatchedEdges::of(&p);
        assert!(mismatched.contains(wrong, source));
        assert!(!mismatched.contains(right, source));
    }

    /// The diagnostic names the trait and both counts, so the sample's bare
    /// E0001 code is backed by the text a user reads.
    #[test]
    fn test_arity_diagnostic_names_the_trait_and_both_counts() {
        let mut p = HirProgram::new();
        let source = p.push_type(trait_with(&["T"]));
        let class = p.push_type(exception());
        p.record_trait_edge_args(TraitEdgeArgs {
            class,
            trait_id: source,
            args: vec![HirType::I32, HirType::I32],
        });
        let mut errors = Vec::new();
        check(&p, &mut errors);
        let [error] = errors.as_slice() else {
            panic!("exactly one arity diagnostic expected: {errors:?}");
        };
        assert!(
            error.message.contains("`Source`")
                && error.message.contains("takes 1 type argument")
                && error.message.contains("got 2"),
            "{}",
            error.message
        );
    }

    /// A subclass inherits its base's clause, so the base's wrong count is the
    /// subclass's too.
    #[test]
    fn test_mismatched_edges_answer_for_the_clause_a_base_wrote() {
        let mut p = HirProgram::new();
        let source = p.push_type(trait_with(&["T"]));
        let base = p.push_type(class(None));
        let derived = p.push_type(class(Some(base)));
        p.record_trait_edge_args(TraitEdgeArgs {
            class: base,
            trait_id: source,
            args: Vec::new(),
        });
        assert!(MismatchedEdges::of(&p).contains(derived, source));
    }

    /// Matching counts, bare on a non-generic trait included, report nothing.
    #[test]
    fn test_matching_edge_counts_report_nothing() {
        assert_eq!(mismatches(vec![HirType::I32], &["T"]), 0);
        assert_eq!(mismatches(Vec::new(), &[]), 0);
    }

    /// The count is read against the trait's own parameters: one argument for a
    /// two-parameter trait is one short, however many the trait takes elsewhere.
    #[test]
    fn test_edge_arity_one_argument_for_a_two_parameter_trait_is_a_mismatch() {
        assert_eq!(mismatches(vec![HirType::I32], &["K", "V"]), 1);
    }

    #[test]
    fn test_edge_arity_two_arguments_for_a_two_parameter_trait_report_nothing() {
        assert_eq!(mismatches(vec![HirType::I32, HirType::I64], &["K", "V"]), 0);
    }

    /// An edge whose target is not a trait is refused by whoever owns that
    /// clause, so this check neither reports it nor names it as a mismatch.
    #[test]
    fn test_edge_arity_edge_to_a_non_trait_is_not_counted() {
        let mut p = HirProgram::new();
        let target = p.push_type(class(None));
        let owner = p.push_type(exception());
        p.record_trait_edge_args(TraitEdgeArgs {
            class: owner,
            trait_id: target,
            args: vec![HirType::I32, HirType::I32],
        });
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
        assert!(!MismatchedEdges::of(&p).contains(owner, target));
    }

    /// A clause the program never recorded is not a mismatched one, so the
    /// conformance check does not skip a class it has no reason to skip.
    #[test]
    fn test_mismatched_edges_answer_false_for_a_clause_never_recorded() {
        let mut p = HirProgram::new();
        let source = p.push_type(trait_with(&["T"]));
        let class_id = p.push_type(exception());
        assert!(!MismatchedEdges::of(&p).contains(class_id, source));
    }
}
