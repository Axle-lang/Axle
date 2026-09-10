//! Fuse two parallel type-parameter arrays into one array of pairs, per
//! instantiation.
//!
//! A container written as struct-of-arrays — `keys : K[]` beside
//! `values : V[]` — keeps key and value at two addresses. That is the right shape
//! when the key array is *denser* than the alternative: for `K = string` its slot
//! is an 8-byte pointer where an inline `String` header would be 24, so halving
//! the key array pays for the extra array. For `K = V = i64` there is nothing to
//! halve.
//!
//! So when both element types are plain scalars, this replaces the pair of fields
//! with a single `entries : Entry[]`, where `Entry` is a two-field struct minted
//! for *this* instantiation — key and value in one slot, one cache line, and one
//! buffer where there were two.
//!
//! # What it actually buys
//!
//! Not what the cache-line argument predicts. On **one long-lived map** the gain
//! is almost nothing, and what there is peaks around L3 rather than growing with
//! the table: removing a cache line is worth little when that line comes from
//! L2, and past L3 the probe pays back what the hit saves — it now pulls a
//! 16-byte entry where it pulled 8 bytes of key.
//!
//! The win is **map churn**: one `malloc` and one `free` per map instead of two,
//! and one buffer to fill instead of two. A workload that creates and destroys
//! maps gains, and gains more as the maps grow. The control that says the win is
//! churn and not layout is the single long-lived map: same cache regime, no
//! churn, no gain.
//!
//! Which is worth stating plainly: the layout argument that motivated this is
//! real but small, and the allocation it removes is the part that pays.
//!
//! # Which way it declines
//!
//! Towards **not fusing**. Every step here is a recogniser, and anything it does
//! not recognise leaves the instantiation in its struct-of-arrays form, which is
//! what compiles today. A missed fusion costs a cache line; a wrong one reads the
//! wrong bytes, so the recognisers are narrow by construction and
//! [`verify_uses`] runs over the **template** — before anything is minted or
//! rewritten — rather than trusting a shape mid-rewrite.//!
//! # Layout of this module
//!
//! Three files, in the order the pass runs them, because each answers a
//! different question and the middle one exists to make the third safe:
//!
//! | file | question |
//! |---|---|
//! | `mod.rs` | is this instantiation a candidate, and what does the fused layout look like? |
//! | [`verify`] | is **every** use of the pair one the rewrite handles? |
//! | [`rewrite`] | re-point the cloned bodies onto the fused array |

mod rewrite;
mod verify;

pub(super) use rewrite::rewrite;

use verify::uses_are_rewritable;

use axle_hir::{FunctionId, HirField, HirType, HirTypeDef, TypeId, Visibility};

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::module_key::ModuleKey;

/// The element type of a template field declared `T[]` over a type parameter,
/// or `None` for any other field shape.
///
/// Keying on "an array whose element is a type parameter" rather than on a field
/// *name* is what keeps this general: it is the property that makes two fields a
/// candidate pair, and it excludes the control-byte array (`meta : i8[]`, a
/// concrete element) without naming anything.
fn type_param_array(ty: &HirType) -> Option<u32> {
    match ty {
        HirType::Array { elem, .. } => match elem.as_ref() {
            HirType::TypeParam(i) => Some(*i),
            _ => None,
        },
        _ => None,
    }
}

/// The candidate pair: **exactly two** fields whose declared type is an array
/// over a type parameter, in declaration order.
///
/// Exactly two, not "the first two": a template with three such arrays is a
/// shape this pass has not been shown to handle, so it declines rather than
/// guessing which two travel together.
pub(super) fn candidate_pair(template_fields: &[HirField]) -> Option<(u32, u32)> {
    let mut found: Vec<u32> = Vec::new();
    for (idx, f) in template_fields.iter().enumerate() {
        if type_param_array(&f.ty).is_some() {
            found.push(idx as u32);
        }
    }
    match found.as_slice() {
        [a, b] => Some((*a, *b)),
        _ => None,
    }
}

/// `true` when both fused element types, after substitution, are plain scalars.
pub(super) fn args_qualify(substituted: &[HirField], key_idx: u32, val_idx: u32) -> bool {
    let elem = |i: u32| match substituted.get(i as usize).map(|f| &f.ty) {
        Some(HirType::Array { elem, .. }) => Some(elem.as_ref().clone()),
        _ => None,
    };
    match (elem(key_idx), elem(val_idx)) {
        (Some(k), Some(v)) => k.is_value_primitive() && v.is_value_primitive(),
        _ => false,
    }
}
/// The fusion decided for one instantiation.
pub(super) struct Plan {
    /// Template field index of the key array.
    key_idx: u32,
    /// Template field index of the value array.
    val_idx: u32,
    /// The `Entry` struct minted for this instantiation.
    entry_ty: TypeId,
    /// Instance field index the fused `entries` array lands at.
    entry_idx: u32,
    /// Template field index → instance field index. `None` for the two fused
    /// fields, which no longer exist on the instance and are reached through the
    /// entry projection instead.
    remap: Vec<Option<u32>>,
    /// The instance's field list, with the pair replaced by `entries`.
    pub(super) fields: Vec<HirField>,
}

/// Which half of an entry a rewritten access projects.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Half {
    Key,
    Value,
}

impl Half {
    fn field_index(self) -> u32 {
        match self {
            Half::Key => 0,
            Half::Value => 1,
        }
    }
}

/// Decide the fusion for one instantiation, minting the entry struct and building
/// the instance's field list. `None` leaves the instantiation struct-of-arrays.
///
/// Runs **before** the mint, so a shape this pass cannot rewrite is declined
/// while the instantiation is still untouched.
pub(super) fn plan(
    ctx: &mut LowerCtx,
    template_fields: &[HirField],
    substituted: &[HirField],
    template_methods: &[FunctionId],
    pretty_name: &str,
    span: axle_diagnostics::Span,
) -> Option<Plan> {
    let (key_idx, val_idx) = candidate_pair(template_fields)?;
    if !args_qualify(substituted, key_idx, val_idx) {
        return None;
    }
    // Every use of either field, in every template body, must be one this pass
    // rewrites. Checked here rather than mid-rewrite: an unrecognised use after
    // the fields are gone would leave the instance referring to a field that no
    // longer exists.
    if !uses_are_rewritable(ctx, template_methods, key_idx, val_idx) {
        return None;
    }

    let key_elem = array_elem(substituted, key_idx)?;
    let val_elem = array_elem(substituted, val_idx)?;
    let entry_ty = ctx.program.push_type(HirTypeDef::Struct {
        name: format!("{pretty_name}::Entry"),
        fields: vec![
            HirField {
                name: "k".into(),
                ty: key_elem,
                span,
                visibility: Visibility::Public,
            },
            HirField {
                name: "v".into(),
                ty: val_elem,
                span,
                visibility: Visibility::Public,
            },
        ],
        implements: Vec::new(),
        methods: Vec::new(),
        // Concrete by construction: the fusion only fires once `K` and `V` are
        // resolved, so the entry needs no parameters of its own.
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span,
    });

    // Drop the pair, append `entries`. Appending rather than reusing the key's
    // slot keeps the remap a single forward shift.
    let mut fields: Vec<HirField> = Vec::with_capacity(substituted.len() - 1);
    let mut remap: Vec<Option<u32>> = Vec::with_capacity(substituted.len());
    for (idx, f) in substituted.iter().enumerate() {
        let idx = idx as u32;
        if idx == key_idx || idx == val_idx {
            remap.push(None);
            continue;
        }
        remap.push(Some(fields.len() as u32));
        fields.push(f.clone());
    }
    let entry_idx = fields.len() as u32;
    fields.push(HirField {
        name: "entries".into(),
        ty: HirType::Array {
            elem: Box::new(HirType::User(entry_ty)),
            size: axle_hir::ArraySize::Dynamic,
        },
        span,
        visibility: Visibility::Private,
    });

    Some(Plan {
        key_idx,
        val_idx,
        entry_ty,
        entry_idx,
        remap,
        fields,
    })
}

/// The substituted element type of field `idx`, when it is an array.
fn array_elem(fields: &[HirField], idx: u32) -> Option<HirType> {
    match fields.get(idx as usize).map(|f| &f.ty) {
        Some(HirType::Array { elem, .. }) => Some(elem.as_ref().clone()),
        _ => None,
    }
}
/// Register the fused instance's field layout, which the access checks and the
/// relational class invariants read by index.
///
/// Built from the plan's own field list rather than cloned-and-remapped from the
/// template: the list is already the instance's, so there is one description of
/// the layout instead of two that must agree.
pub(super) fn install_field_layout(ctx: &mut LowerCtx, instance_id: TypeId, plan: &Plan) {
    let layout: Vec<_> = plan
        .fields
        .iter()
        .map(|f| crate::hir_builder::ctx::FieldLayoutEntry {
            name: f.name.clone(),
            ty: f.ty.clone(),
            visibility: axle_ast::Visibility::Private,
            // A stdlib template's instance is stdlib code, wherever the
            // `use` that materialised it was written.
            declared_in: ModuleKey::Stdlib,
            declared_by: Some(instance_id),
            is_readonly: false,
            // A generic instantiation's fields come from the template's
            // plan, which carries no declaration source.
            default: None,
        })
        .collect();
    ctx.naming.sigs.field_layouts.insert(instance_id, layout);
}
#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::Visibility;

    fn field(name: &str, ty: HirType) -> HirField {
        HirField {
            name: name.into(),
            ty,
            span: Span::dummy(),
            visibility: Visibility::Private,
        }
    }
    fn arr(elem: HirType) -> HirType {
        HirType::Array {
            elem: Box::new(elem),
            size: axle_hir::ArraySize::Dynamic,
        }
    }

    /// The control-byte array has a concrete element, so the pair is the two
    /// type-parameter arrays and nothing else — no field name is consulted.
    #[test]
    fn test_candidate_pair_skips_the_concrete_element_array() {
        let fields = vec![
            field("meta", arr(HirType::I8)),
            field("keys", arr(HirType::TypeParam(0))),
            field("values", arr(HirType::TypeParam(1))),
            field("cap", HirType::I64),
        ];
        assert_eq!(candidate_pair(&fields), Some((1, 2)));
    }

    /// Three such arrays is a shape this pass has not been shown to handle:
    /// declining beats picking two of them.
    #[test]
    fn test_candidate_pair_declines_three_type_param_arrays() {
        let fields = vec![
            field("a", arr(HirType::TypeParam(0))),
            field("b", arr(HirType::TypeParam(1))),
            field("c", arr(HirType::TypeParam(2))),
        ];
        assert_eq!(candidate_pair(&fields), None);
    }

    /// A single one is not a pair either.
    #[test]
    fn test_candidate_pair_declines_a_lone_type_param_array() {
        let fields = vec![field("a", arr(HirType::TypeParam(0)))];
        assert_eq!(candidate_pair(&fields), None);
    }

    /// Two scalars qualify; a pointer-shaped element does not, because its array
    /// carries a per-element release this fusion does not model.
    #[test]
    fn test_args_qualify_scalars_yes_string_no() {
        let scalars = vec![
            field("meta", arr(HirType::I8)),
            field("keys", arr(HirType::I64)),
            field("values", arr(HirType::F64)),
        ];
        assert!(args_qualify(&scalars, 1, 2));
        let stringy = vec![
            field("meta", arr(HirType::I8)),
            field("keys", arr(HirType::String)),
            field("values", arr(HirType::I64)),
        ];
        assert!(!args_qualify(&stringy, 1, 2));
    }
}
