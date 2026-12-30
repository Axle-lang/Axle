//! Unit tests of the relation: hand-built places, one operation at a time.

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{AccessBytes, LoadAbiAttrs};

use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr};

use super::super::field_chain::FieldChain;
use super::*;

const OWNER: BindingKey = BindingKey::Local(LocalId::new(0));
const VIEW: BindingKey = BindingKey::Local(LocalId::new(1));
const SECOND_VIEW: BindingKey = BindingKey::Local(LocalId::new(2));

#[test]
fn test_released_with_follows_an_inside_edge_one_way() {
    let mut edges = Dependents::default();
    edges.rebind(VIEW, &[Source::inside(OWNER)]);
    assert_eq!(edges.released_with(OWNER), vec![VIEW]);
    assert!(edges.released_with(VIEW).is_empty());
}

#[test]
fn test_released_with_follows_a_whole_edge_both_ways() {
    let mut edges = Dependents::default();
    edges.rebind(VIEW, &[Source::whole(OWNER)]);
    assert_eq!(edges.released_with(OWNER), vec![VIEW]);
    assert_eq!(edges.released_with(VIEW), vec![OWNER]);
}

#[test]
fn test_released_with_follows_a_chain_of_views() {
    let mut edges = Dependents::default();
    edges.rebind(VIEW, &[Source::inside(OWNER)]);
    edges.rebind(SECOND_VIEW, &[Source::whole(VIEW)]);
    assert_eq!(edges.released_with(OWNER), vec![VIEW, SECOND_VIEW]);
    assert_eq!(edges.released_with(SECOND_VIEW), vec![VIEW]);
}

#[test]
fn test_names_ended_with_skips_a_view_inside_the_object() {
    let mut edges = Dependents::default();
    edges.rebind(VIEW, &[Source::whole(OWNER)]);
    edges.rebind(SECOND_VIEW, &[Source::inside(OWNER)]);
    assert_eq!(edges.names_ended_with(OWNER), vec![VIEW]);
}

#[test]
fn test_names_ended_with_ignores_what_two_names_have_in_common() {
    let mut edges = Dependents::default();
    edges.rebind(VIEW, &[Source::inside(OWNER)]);
    edges.rebind(SECOND_VIEW, &[Source::whole(VIEW)]);
    assert_eq!(edges.names_ended_with(VIEW), vec![SECOND_VIEW]);
    assert!(edges.names_ended_with(OWNER).is_empty());
}

#[test]
fn test_holder_of_an_inside_view_is_its_owner() {
    let mut edges = Dependents::default();
    edges.rebind(VIEW, &[Source::inside(OWNER)]);
    assert_eq!(edges.owners_of(VIEW), vec![OWNER]);
    assert_eq!(edges.holder_of(VIEW), Some(OWNER));
    assert_eq!(edges.holder_of(OWNER), None);
}

#[test]
fn test_holder_of_a_second_name_for_the_whole_object_is_none() {
    let mut edges = Dependents::default();
    edges.rebind(VIEW, &[Source::whole(OWNER)]);
    assert_eq!(edges.owners_of(VIEW), vec![OWNER]);
    assert_eq!(edges.holder_of(VIEW), None);
}

#[test]
fn test_holder_of_follows_a_whole_alias_of_an_inside_view() {
    let mut edges = Dependents::default();
    edges.rebind(VIEW, &[Source::inside(OWNER)]);
    edges.rebind(SECOND_VIEW, &[Source::whole(VIEW)]);
    assert_eq!(edges.owners_of(SECOND_VIEW), vec![OWNER, VIEW]);
    assert_eq!(edges.holder_of(SECOND_VIEW), Some(OWNER));
}

#[test]
fn test_rebind_to_a_fresh_value_ends_the_alias_in_both_directions() {
    let mut edges = Dependents::default();
    edges.rebind(VIEW, &[Source::whole(OWNER)]);
    edges.rebind(OWNER, &[]);
    assert!(edges.released_with(OWNER).is_empty());
    assert!(edges.released_with(VIEW).is_empty());
}

#[test]
fn test_rebind_to_a_part_of_itself_keeps_what_it_was_inside() {
    let mut edges = Dependents::default();
    edges.rebind(VIEW, &[Source::inside(OWNER)]);
    edges.rebind(VIEW, &[Source::inside(VIEW)]);
    assert_eq!(edges.released_with(OWNER), vec![VIEW]);
}

#[test]
fn test_union_keeps_the_edges_of_both_branches() {
    let mut taken = Dependents::default();
    taken.rebind(VIEW, &[Source::inside(OWNER)]);
    let skipped = Dependents::default();
    assert_eq!(taken.union(&skipped).released_with(OWNER), vec![VIEW]);
    assert_eq!(skipped.union(&taken), taken.union(&skipped));
}

#[test]
fn test_forget_locals_ends_the_edges_of_a_scope() {
    let mut edges = Dependents::default();
    edges.rebind(VIEW, &[Source::whole(OWNER)]);
    edges.forget_locals(&[LocalId::new(1)]);
    assert!(edges.released_with(OWNER).is_empty());
}

/// The field `index` of the object `local` holds, or of the object its field 0
/// holds when `depth` is [`Depth::Inner`].
fn field_place(local: LocalId, index: u32, depth: Depth) -> BindingKey {
    let node = |kind| HirExpr::new(HirNodeId::new(0), Span::new(0, 1), HirType::I32, kind);
    let base = node(HirExprKind::Local(local));
    let receiver = match depth {
        Depth::Outer => base,
        Depth::Inner => node(HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(base),
            index: FieldIndex::new(OUTER_FIELD),
            origin: CLASS,
            load_attrs: LoadAbiAttrs::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
        })),
    };
    let (root, chain) = FieldChain::of(&receiver, CLASS, FieldIndex::new(index))
        .expect("a short chain on a local is keyed");
    BindingKey::Field { root, chain }
}

#[derive(Clone, Copy)]
enum Depth {
    Outer,
    Inner,
}

const CLASS: TypeId = TypeId::new(7);
const OUTER_FIELD: u32 = 0;
const SIBLING_FIELD: u32 = 1;

fn outer_field() -> BindingKey {
    field_place(LocalId::new(0), OUTER_FIELD, Depth::Outer)
}

/// `let view = owner.field;` as the walk states it.
fn bind_to_the_field(edges: &mut Dependents, view: BindingKey) {
    edges.rebind(view, &[Source::inside(OWNER), Source::whole(outer_field())]);
}

#[test]
fn test_names_of_a_second_name_are_mutual_and_leave_the_holder_out() {
    let mut edges = Dependents::default();
    bind_to_the_field(&mut edges, VIEW);
    edges.rebind(SECOND_VIEW, &[Source::whole(VIEW)]);
    assert_eq!(edges.names_of(VIEW), vec![SECOND_VIEW, outer_field()]);
    assert_eq!(edges.names_of(outer_field()), vec![VIEW, SECOND_VIEW]);
    assert!(edges.names_of(OWNER).is_empty());
    assert_eq!(edges.holder_of(SECOND_VIEW), Some(OWNER));
}

#[test]
fn test_names_of_an_element_view_is_empty() {
    let mut edges = Dependents::default();
    edges.rebind(VIEW, &[Source::inside(OWNER)]);
    assert!(edges.names_of(VIEW).is_empty());
}

#[test]
fn test_rebind_of_the_name_in_the_middle_keeps_what_the_others_denote() {
    let mut edges = Dependents::default();
    edges.rebind(VIEW, &[Source::whole(OWNER)]);
    edges.rebind(SECOND_VIEW, &[Source::whole(VIEW)]);
    edges.rebind(VIEW, &[]);
    assert_eq!(edges.names_of(SECOND_VIEW), vec![OWNER]);
    assert!(edges.names_of(VIEW).is_empty());
}

#[test]
fn test_forget_locals_keeps_what_the_others_denote_through_a_scope() {
    let mut edges = Dependents::default();
    edges.rebind(VIEW, &[Source::inside(OWNER)]);
    edges.rebind(SECOND_VIEW, &[Source::whole(VIEW)]);
    edges.forget_locals(&[LocalId::new(1)]);
    assert_eq!(edges.owners_of(SECOND_VIEW), vec![OWNER]);
    assert!(edges.names_of(SECOND_VIEW).is_empty());
}

#[test]
fn test_refill_parts_the_field_from_the_names_of_its_old_object() {
    let mut edges = Dependents::default();
    bind_to_the_field(&mut edges, VIEW);
    bind_to_the_field(&mut edges, SECOND_VIEW);
    edges.refill(outer_field());
    assert!(edges.names_of(outer_field()).is_empty());
    assert_eq!(edges.names_of(VIEW), vec![SECOND_VIEW]);
}

#[test]
fn test_refill_ends_the_places_inside_the_field_and_spares_its_siblings() {
    let inner = field_place(LocalId::new(0), SIBLING_FIELD, Depth::Inner);
    let sibling = field_place(LocalId::new(0), SIBLING_FIELD, Depth::Outer);
    let mut edges = Dependents::default();
    edges.rebind(VIEW, &[Source::whole(inner)]);
    edges.rebind(SECOND_VIEW, &[Source::whole(sibling)]);
    edges.refill(outer_field());
    assert!(edges.names_of(VIEW).is_empty());
    assert_eq!(edges.names_of(SECOND_VIEW), vec![sibling]);
}

#[test]
fn test_rebind_of_the_holder_ends_its_field_places() {
    let mut edges = Dependents::default();
    bind_to_the_field(&mut edges, VIEW);
    edges.rebind(OWNER, &[]);
    assert!(edges.names_of(VIEW).is_empty());
    assert!(edges.owners_of(VIEW).is_empty());
}

#[test]
fn test_rebind_to_its_own_field_states_no_edge_on_itself() {
    let mut edges = Dependents::default();
    edges.rebind(OWNER, &[Source::inside(SECOND_VIEW)]);
    edges.rebind(
        OWNER,
        &[Source::inside(OWNER), Source::whole(outer_field())],
    );
    assert!(edges.names_of(OWNER).is_empty());
    assert_eq!(edges.owners_of(OWNER), vec![SECOND_VIEW]);
}
