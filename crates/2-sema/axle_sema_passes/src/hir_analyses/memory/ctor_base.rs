//! What a derived class's constructor inherits from its base constructor.
//!
//! A derived class lists the base's fields first, so a derived constructor that
//! calls a base constructor writing every base field, then writes the rest
//! itself, leaves nothing for the zero-fill to cover. This module answers the
//! one question that needs the base: how many leading fields does a `super(..)`
//! call hand back as written.
//!
//! Entry: a `super(..)` statement at the top level of a constructor, the
//! constructors already proven total, and the class shapes. Exit: the number of
//! leading fields it covers, `0` when it covers none.
//!
//! # Why the base must keep to its own fields
//!
//! Without the zero-fill, a field a method reads before it is written holds
//! allocator garbage. A base constructor that calls a method on `self` may reach
//! an override in the derived class, which reads derived fields the derived
//! constructor has not written yet. So the base constructor is credited only if
//! it touches `self` through field reads and writes alone: those cannot dispatch.
//! Any other use of `self` (a call, an argument, a capture) withdraws the credit,
//! which costs a memset and never a wrong answer.

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
use axle_hir::stmt::HirSuperCall;

use super::ctor_reads::WrittenFields;

/// The fields of a class or struct, in layout order, and the class it extends.
pub(super) struct ClassShape {
    pub(super) field_names: Vec<String>,
    pub(super) base: Option<TypeId>,
}

impl ClassShape {
    /// The shape of `def`, or `None` for a definition that has no constructor
    /// fields.
    pub(super) fn of(def: &HirTypeDef) -> Option<Self> {
        match def {
            HirTypeDef::Class { fields, base, .. } | HirTypeDef::Exception { fields, base, .. } => {
                Some(Self {
                    field_names: fields.iter().map(|f| f.name.clone()).collect(),
                    base: *base,
                })
            }
            HirTypeDef::Struct { fields, .. } => Some(Self {
                field_names: fields.iter().map(|f| f.name.clone()).collect(),
                base: None,
            }),
            _ => None,
        }
    }
}

/// How many leading fields of `derived` the call `super_call` leaves written.
pub(super) fn fields_written_by(
    super_call: &HirSuperCall,
    derived: &ClassShape,
    program: &HirProgram,
    shapes: &[Option<ClassShape>],
    total: &HashSet<FunctionId>,
) -> usize {
    let (Some(base_ctor), Some(base_class)) = (super_call.base_ctor, derived.base) else {
        return 0;
    };
    if !total.contains(&base_ctor) {
        return 0;
    }
    let Some(base_fn) = program.functions.get(base_ctor.0 as usize) else {
        return 0;
    };
    let Some(base_shape) = shapes.get(base_class.0 as usize).and_then(Option::as_ref) else {
        return 0;
    };
    let is_the_base_constructor =
        matches!(base_fn.kind, HirFunctionKind::Constructor { class, .. } if class == base_class);
    let layout_extends_base = derived.field_names.starts_with(&base_shape.field_names);
    match is_the_base_constructor
        && layout_extends_base
        && touches_self_only_through_fields(base_fn, base_shape.field_names.len())
    {
        true => base_shape.field_names.len(),
        false => 0,
    }
}

/// `true` when `ctor` uses `self` only as the receiver of a field read or write.
fn touches_self_only_through_fields(ctor: &HirFunction, field_count: usize) -> bool {
    let HirFunctionKind::Constructor { self_param, .. } = ctor.kind else {
        return false;
    };
    let every_field_readable = vec![true; field_count];
    let fields = WrittenFields {
        written: &every_field_readable,
        self_param,
    };
    !ctor
        .body
        .stmts
        .iter()
        .any(|stmt| fields.stmt_reads_unwritten_state(stmt))
        && !ctor
            .body
            .result
            .as_deref()
            .is_some_and(|result| fields.expr_reads_unwritten_state(result))
}
