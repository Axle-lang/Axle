//! Pass 2.5 — order-independent inherited field layouts.
//!
//! Pass 3 (`lower_declarations`) lowers each class's method/ctor bodies
//! immediately after recording its field layout, resolving every
//! `self.field` / `e.field` access to a slot index off
//! `field_layouts[class]`. A subclass declared *before* its base would
//! therefore see an own-only layout (the base layout isn't recorded
//! yet) and fail inherited access with "field not found".
//!
//! This pass records every user class's flattened layout in base-first
//! order *before* any body lowers, so `class_def`'s prepend always
//! finds the base and inherited field access reads the complete layout
//! regardless of source declaration order. `class_def` still recomputes
//! and overwrites these entries with the canonical full-resolution
//! layout; this pass only guarantees availability.
//!
//! Field types are resolved through `resolve_type_silent` — the
//! informational path pass 2 already uses — so this pass emits no
//! type-resolution diagnostics and triggers no stdlib synthesis; pass 3
//! remains the single source of those. The one diagnostic it does own is
//! E0742: a declared base whose layout is unavailable, which cannot be
//! absorbed by a default because the field *order* is the GEP offset
//! codegen emits.

use std::collections::{HashMap, HashSet};

use axle_ast::declaration::{ClassBody, ClassMember};
use axle_ast::Program;
use axle_common::limits::MAX_INHERITANCE_DEPTH;
use axle_diagnostics::Span;
use axle_hir::TypeId;

use crate::error::SemanticError;
use crate::hir_builder::ctx::{FieldLayoutEntry, LowerCtx};
use crate::hir_builder::type_def::{as_named, layout};
use crate::hir_builder::types::resolve_type_silent;

/// One user class-body declaration reachable by `TypeId`, with the span the
/// diagnostic points at.
type ClassEntry<'a> = (ClassBody<'a>, Span);

/// Record the flattened field layout of every user class in base-first
/// order. See the module docs.
pub(in crate::hir_builder) fn preregister_field_layouts(ctx: &mut LowerCtx, ast: &Program) {
    // Map each user class's registered `TypeId` to its declaration so
    // the base-first recursion can reach a base declared later in
    // source. Duplicate names collapse onto one id — that's already an
    // E0003 diagnosed elsewhere.
    let classes: HashMap<TypeId, ClassEntry> = ast
        .declarations
        .iter()
        .filter_map(|d| {
            let body = d.class_body()?;
            let id = ctx.naming.ids.lookup_type(body.name)?;
            Some((id, (body, d.span)))
        })
        .collect();

    let mut done: HashSet<TypeId> = HashSet::new();
    for (&id, &(decl, span)) in &classes {
        ensure_layout(ctx, id, (decl, span), &classes, &mut done, 0);
    }
}

/// Record `id`'s flattened layout, recursing into a user base first so
/// its layout is available for the prepend. Bounded by
/// `MAX_INHERITANCE_DEPTH` and the `done` set against a malformed cyclic
/// chain.
fn ensure_layout(
    ctx: &mut LowerCtx,
    id: TypeId,
    entry: ClassEntry,
    classes: &HashMap<TypeId, ClassEntry>,
    done: &mut HashSet<TypeId>,
    depth: usize,
) {
    let (decl, span) = entry;
    if depth > MAX_INHERITANCE_DEPTH || !done.insert(id) {
        return;
    }
    let base_name = decl.base.and_then(as_named);
    let base_id = base_name.and_then(|n| ctx.naming.ids.lookup_type(n));
    // A user base must be flattened first; a stdlib base's layout was
    // already written by `stdlib_class::synthesize`, which runs for every
    // referenced stdlib type during the earlier base/import synthesis.
    if let Some(bid) = base_id {
        if let Some(&bentry) = classes.get(&bid) {
            ensure_layout(ctx, bid, bentry, classes, done, depth + 1);
        }
    }
    let own_layout: Vec<FieldLayoutEntry> = decl
        .members
        .iter()
        .filter_map(|m| match m {
            // Class-level storage takes no instance slot — see `class_def`.
            ClassMember::Field(f) if f.is_static => None,
            ClassMember::Field(f) => Some(FieldLayoutEntry {
                name: f.name.clone(),
                ty: resolve_type_silent(ctx, &f.field_type, f.span),
                visibility: f.visibility,
                declared_in: ctx.current_module,
                declared_by: Some(id),
                // Carried here as well as in the canonical layout `class_def`
                // overwrites this with: two builders of one entry that
                // disagree about a field is the drift the single-source rule
                // exists to prevent, and "this one is provisional" is not a
                // property a later reader can see.
                default: f.default.as_deref().cloned(),
                is_readonly: f.is_readonly,
            }),
            _ => None,
        })
        .collect();
    // A base that resolves to a `TypeId` but carries no recorded layout
    // means the chain could not be flattened: the depth bound was hit, the
    // chain is circular, or a stdlib base was never synthesised. Composing
    // without it is not "a base with no fields" — it moves every own field
    // of this class down by the number of inherited ones, and codegen
    // transcribes those positions into GEP offsets with no diagnostic.
    // Refuse loudly and record nothing rather than record a shifted layout.
    // An *unresolved* base name (`base_id == None`) is a different problem,
    // already diagnosed by the name resolution in pass 3.
    let base_layout = match base_id.zip(base_name) {
        Some((bid, base)) => match ctx.naming.sigs.field_layouts.get(&bid).cloned() {
            Some(l) => l,
            None => {
                ctx.err(SemanticError::base_layout_unavailable(
                    decl.name, base, span,
                ));
                return;
            }
        },
        None => Vec::new(),
    };
    let flattened = layout::prepend_base_layout(&base_layout, &own_layout);
    ctx.naming.sigs.field_layouts.insert(id, flattened);
}

#[cfg(test)]
mod tests {
    use axle_ast::declaration::StructField;
    use axle_ast::{AxleType, Visibility};

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn field(name: &str) -> ClassMember {
        ClassMember::Field(StructField {
            is_static: false,
            name: name.to_string(),
            field_type: AxleType::I32,
            annotations: Vec::new(),
            visibility: Visibility::Public,
            is_shared: false,
            mutability: Default::default(),
            is_volatile: false,
            is_readonly: false,
            default: None,
            span: sp(),
        })
    }

    /// A declaration reduced to what this pass reads: the name, the base, and
    /// the members. Owned by the caller, since [`ClassBody`] borrows.
    struct Decl {
        name: String,
        base: Option<AxleType>,
        members: Vec<ClassMember>,
    }

    fn class(name: &str, base: Option<&str>, fields: &[&str]) -> Decl {
        Decl {
            name: name.to_string(),
            base: base.map(|b| AxleType::Named {
                name: b.to_string(),
                generic_args: Vec::new(),
                is_dyn: false,
            }),
            members: fields.iter().map(|f| field(f)).collect(),
        }
    }

    fn body(d: &Decl) -> ClassBody<'_> {
        ClassBody {
            name: &d.name,
            base: d.base.as_ref(),
            traits: &[],
            members: &d.members,
        }
    }

    /// A base whose `TypeId` resolves but whose layout was never recorded
    /// (an unsynthesised stdlib base, a chain the depth bound cut) must be
    /// a diagnostic. Absorbing it into an empty layout silently moves every
    /// own field of the derived class into an inherited slot, and codegen
    /// transcribes those positions into GEP offsets.
    #[test]
    fn test_ensure_layout_missing_base_layout_emits_a_diagnostic() {
        let mut ctx = LowerCtx::new();
        ctx.naming
            .ids
            .insert_type("Base".to_string(), TypeId::new(0));
        ctx.naming
            .ids
            .insert_type("Derived".to_string(), TypeId::new(1));
        let derived = class("Derived", Some("Base"), &["own"]);
        let classes = HashMap::new();
        let mut done = HashSet::new();
        ensure_layout(
            &mut ctx,
            TypeId::new(1),
            (body(&derived), sp()),
            &classes,
            &mut done,
            0,
        );
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0742),
            "a base with no recorded layout must be reported, not defaulted"
        );
        assert!(
            !ctx.naming.sigs.field_layouts.contains_key(&TypeId::new(1)),
            "no shifted layout may be recorded for a class that could not be composed"
        );
    }

    /// The property the bug violates, stated without reference to the
    /// mechanism: a derived class's own field sits *after* every inherited
    /// one, so its slot index is the base's field count.
    #[test]
    fn test_ensure_layout_own_field_index_follows_the_base_length() {
        let mut ctx = LowerCtx::new();
        ctx.naming
            .ids
            .insert_type("Base".to_string(), TypeId::new(0));
        ctx.naming
            .ids
            .insert_type("Derived".to_string(), TypeId::new(1));
        let base = class("Base", None, &["a", "b"]);
        let derived = class("Derived", Some("Base"), &["own"]);
        let mut classes = HashMap::new();
        classes.insert(TypeId::new(0), (body(&base), sp()));
        let mut done = HashSet::new();
        ensure_layout(
            &mut ctx,
            TypeId::new(1),
            (body(&derived), sp()),
            &classes,
            &mut done,
            0,
        );
        assert!(ctx.errors.is_empty(), "a composable chain reports nothing");
        let layout = &ctx.naming.sigs.field_layouts[&TypeId::new(1)];
        assert_eq!(layout.len(), 3, "two inherited fields then the own one");
        assert_eq!(layout[2].name, "own");
    }
}
