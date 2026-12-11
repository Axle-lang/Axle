//! The two rules' driver: runs E0740 and E0777 over every constructor of the
//! program. Entry: a checked `HirProgram`; exit: errors appended, nothing
//! mutated.

use axle_hir_core::ids::TypeId;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::program::HirProgram;
use axle_hir::query::indices::TypeIndices;

use super::facts::{CtorFieldInit, CtorRules};
use super::fields::{inherited_field_indices, required_fields};
use super::no_constructor::report_classes_with_no_constructor;
use crate::error::SemanticError;
use crate::hir_checks::flow::assignment_flow::AssignmentFlow;
use crate::hir_checks::harness;

/// Run both rules over every constructor in `program`.
///
/// Skipping native constructors is what this wants: one is the FFI-facing
/// declaration of a body in another module, and its empty body completes
/// nothing — walking it would report every required field as unassigned. The
/// definition carrying the real stores is a separate `HirFunction`.
pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    report_classes_with_no_constructor(program, errors);
    // One index for the whole run: the super rule asks a class's constructor
    // set, and rebuilding the index per constructor would pay `O(T + F)` each.
    let indices = TypeIndices::compute(program);
    harness::for_each_user_function(program, errors, |f, errors| {
        let HirFunctionKind::Constructor { class, .. } = f.kind else {
            return;
        };
        let required = required_fields(program, class);
        let base_needs_super = super_required(program, &indices, class)
            .map(|base| program.type_def(base).name().to_owned());
        if required.is_empty() && base_needs_super.is_none() {
            return;
        }
        let inherited = inherited_field_indices(program, class);
        let rules = CtorRules {
            required: &required,
            super_required: base_needs_super.as_deref(),
            inherited: &inherited,
        };
        let mut flow = AssignmentFlow::new(CtorFieldInit::new(
            class,
            program.type_def(class).name().to_owned(),
            rules,
            errors,
        ));
        flow.visit_scope(&f.body);
        // The fall-through exit is a normal completion too — unless the whole
        // body diverges (every path returns / throws before the end), in which
        // case there is no fall-through to check.
        if !f.body.leaves_join() {
            flow.complete_at(f.body.span);
        }
    });
}

/// The base class whose `super(...)` this class's constructors must reach, or
/// `None` when reaching one is not required.
///
/// A zero-argument constructor **the call could name** is what makes the call
/// unnecessary: the builder writes it (`hir_builder::function::implicit_super`).
/// The set is read off the nearest ancestor that declares constructors —
/// exactly as `super(...)` resolves (`hir_builder::expr::mem::ctor_check`). A zero-argument constructor further
/// up is one no `super()` can name, so it does not complete this class's
/// construction.
fn super_required(
    program: &HirProgram,
    indices: &TypeIndices<'_>,
    class: TypeId,
) -> Option<TypeId> {
    let direct_base = program.class_base(class)?;
    let mut cursor = Some(direct_base);
    while let Some(id) = cursor {
        let ctors = indices.constructors_of(id);
        if !ctors.is_empty() {
            let zero_arg = ctors.iter().any(|ctor| {
                program
                    .functions
                    .get(ctor.0 as usize)
                    // The receiver is the first parameter.
                    .is_some_and(|f| f.params.len() <= 1)
            });
            return (!zero_arg).then_some(direct_base);
        }
        cursor = program.class_base(id);
    }
    None
}
