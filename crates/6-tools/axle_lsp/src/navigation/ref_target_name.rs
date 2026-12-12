//! What a [`RefTarget`] is called, and whether another symbol already answers
//! to a proposed new name.
//!
//! A target's spelling is the ground truth a rename checks the cursor and every
//! edited range against: a range whose text differs from it is not an
//! occurrence of the symbol, whatever span the HIR handed over. The collision
//! test is scoped to where the name would be looked up — the function plus the
//! program's globals and free functions for a local or parameter, the declaring
//! type for a field, that type and its inheritance line for a method, the
//! program (globals and free functions) for a function, the program for a type.
//!
//! Entry: a target and the program. Exit: a spelling, or a yes / no.

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::program::HirProgram;

use super::references::RefTarget;
use super::type_refs;

/// Whether a global or a free function other than `except` answers to `name`:
/// a local or parameter renamed to it would capture every read of that symbol
/// in its own scope, and a function renamed to it would declare the name twice.
fn shadows_program_name(hir: &HirProgram, name: &str, except: Option<FunctionId>) -> bool {
    let is_global = hir.globals.iter().any(|g| g.name == name);
    let is_free_function = hir.functions.iter().any(|f| {
        Some(f.id) != except
            && matches!(f.kind, HirFunctionKind::Free)
            && naming::short_method_name(&f.name) == name
    });
    is_global || is_free_function
}

/// The classes on the same inheritance line as `class`: its ancestors and every
/// class that descends from it. Sema pairs an override with the method it
/// shadows by name along exactly this line.
fn inheritance_relatives(hir: &HirProgram, class: TypeId) -> Vec<TypeId> {
    let mut relatives: Vec<TypeId> = hir.ancestors(class).collect();
    let descendants = hir
        .types
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| *id != class && hir.ancestors(*id).any(|ancestor| ancestor == class));
    relatives.extend(descendants);
    relatives
}

/// Whether `class` declares a method spelled `name` in its own method table.
fn declares_method_named(hir: &HirProgram, class: TypeId, name: &str) -> bool {
    hir.types.get(class.0 as usize).is_some_and(|(_, def)| {
        def.method_slots()
            .iter()
            .filter_map(|fid| hir.functions.get(fid.0 as usize))
            .any(|f| naming::short_method_name(&f.name) == name)
    })
}

impl RefTarget {
    /// The bare spelling of the target in source (`inc` for method `C.inc`,
    /// `Box` for `mathx::Box<i32>`); `None` when its id is not in the program.
    pub(crate) fn name_in(&self, hir: &HirProgram) -> Option<String> {
        match *self {
            RefTarget::Local { fn_id, local } => {
                let f = hir.functions.get(fn_id.0 as usize)?;
                f.locals
                    .iter()
                    .find(|l| l.id == local)
                    .map(|l| l.name.clone())
            }
            RefTarget::Param { fn_id, param } => {
                let f = hir.functions.get(fn_id.0 as usize)?;
                f.params
                    .iter()
                    .find(|p| p.id == param)
                    .map(|p| p.name.clone())
            }
            RefTarget::Function(fid) => {
                let f = hir.functions.get(fid.0 as usize)?;
                Some(naming::short_method_name(&f.name).to_string())
            }
            RefTarget::Method { class, method } => {
                let f = hir.resolve_method(class, method)?;
                Some(naming::short_method_name(&f.name).to_string())
            }
            RefTarget::Field { origin, index } => {
                let (_, def) = hir.types.get(origin.0 as usize)?;
                let field = def.declared_fields().get(usize::try_from(index).ok()?)?;
                Some(field.name.clone())
            }
            RefTarget::Type(id) => type_refs::type_short_name(hir, id),
        }
    }

    /// Whether the target is a method sharing its name with a method of a class
    /// on its inheritance line: an override or what it overrides. Sema pairs
    /// the two by name, and the collector finds only the exact `(class, method)`
    /// occurrences, so renaming one half would silently end the override.
    pub(crate) fn is_override_family_member(&self, hir: &HirProgram) -> bool {
        let RefTarget::Method { class, .. } = *self else {
            return false;
        };
        let Some(name) = self.name_in(hir) else {
            return false;
        };
        inheritance_relatives(hir, class)
            .into_iter()
            .any(|relative| declares_method_named(hir, relative, &name))
    }

    /// Whether renaming the target to `new_name` would land on a name another
    /// symbol of the same scope already holds, silently merging the two.
    pub(crate) fn collides_with(&self, hir: &HirProgram, new_name: &str) -> bool {
        match *self {
            RefTarget::Local { fn_id, local } => {
                hir.functions.get(fn_id.0 as usize).is_some_and(|f| {
                    f.locals.iter().any(|l| l.id != local && l.name == new_name)
                        || f.params.iter().any(|p| p.name == new_name)
                        || shadows_program_name(hir, new_name, None)
                })
            }
            RefTarget::Param { fn_id, param } => {
                hir.functions.get(fn_id.0 as usize).is_some_and(|f| {
                    f.params.iter().any(|p| p.id != param && p.name == new_name)
                        || f.locals.iter().any(|l| l.name == new_name)
                        || shadows_program_name(hir, new_name, None)
                })
            }
            RefTarget::Function(fid) => {
                let is_free = hir
                    .functions
                    .get(fid.0 as usize)
                    .is_some_and(|f| matches!(f.kind, HirFunctionKind::Free));
                is_free && shadows_program_name(hir, new_name, Some(fid))
            }
            RefTarget::Method { class, method } => {
                let Some((_, def)) = hir.types.get(class.0 as usize) else {
                    return false;
                };
                let in_own_table = def
                    .method_slots()
                    .iter()
                    .enumerate()
                    .filter(|(slot, _)| *slot != method.0 as usize)
                    .filter_map(|(_, fid)| hir.functions.get(fid.0 as usize))
                    .any(|f| naming::short_method_name(&f.name) == new_name);
                // A relative declaring the name would turn the renamed method
                // into its override, or into what it overrides.
                in_own_table
                    || inheritance_relatives(hir, class)
                        .into_iter()
                        .any(|relative| declares_method_named(hir, relative, new_name))
            }
            RefTarget::Field { origin, index } => {
                let Some((_, def)) = hir.types.get(origin.0 as usize) else {
                    return false;
                };
                def.declared_fields()
                    .iter()
                    .enumerate()
                    .any(|(slot, f)| slot != index as usize && f.name == new_name)
            }
            RefTarget::Type(id) => {
                type_refs::type_by_name(hir, new_name).is_some_and(|other| other != id)
            }
        }
    }
}
