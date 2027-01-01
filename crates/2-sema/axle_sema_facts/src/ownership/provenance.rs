//! The one reading of an expression as a source of storage: where what it
//! evaluates to came from, given what the reader's body knows.
//!
//! [`Premises::provenance_of`] is one `match` over [`HirExpr::storage_origin`],
//! with no wildcard, and a walk into the parts of a literal and the branches of
//! a choice. What it answers is a [`StorageProvenance`], whose rules the
//! ownership engine states.
//!
//! # Premises
//!
//! An expression alone does not say who owns what a name or a call yields. What
//! differs from one reader to the next is what it knows about the body around
//! the expression, and that is all it supplies: which names are free to be taken
//! over, what a callee hands back, which types own nothing. Each premise only
//! turns a refusal into a claim, so a reader that knows less refuses more.
//!
//! Lowering is why a name needs a premise at all: it parks a producer in a temp
//! first (`let t = concat(a, b); S { t: t }`), so a literal's field reads a
//! local.
//!
//! Entry: an expression in value position. Exit: its provenance, or the fields
//! of a literal split by it ([`LiteralTakeover`]).

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirFieldInit, HirStructInit, StorageOrigin};
use axle_hir::stmt::HirBlock;

use axle_sema_ownership::provenance::{MadeShape, StorageProvenance, UnprovenStorage};

/// What a reader knows about the body an expression sits in.
///
/// A premise left out answers for a reader that holds only the expression.
pub trait Premises {
    /// What taking `local`'s value over obtains.
    fn of_local(&self, _local: LocalId) -> StorageProvenance {
        StorageProvenance::EXISTING
    }

    /// What taking `param`'s value over obtains.
    fn of_param(&self, _param: ParamId) -> StorageProvenance {
        StorageProvenance::EXISTING
    }

    /// `true` when a call to `target` is proven to hand its caller a value
    /// nothing else names.
    fn call_hands_over(&self, _target: &HirCallTarget) -> bool {
        false
    }

    /// `true` when a value of type `ty` holds no storage anyone releases: an
    /// enum without a payload, a struct of plain data.
    ///
    /// `User(id)` spells those and a struct holding a buffer alike. Left out, a
    /// read of such a value is taken for a borrow, which costs the release of
    /// the literal's other fields.
    fn owns_nothing(&self, _ty: &HirType) -> bool {
        false
    }

    /// What a value written into a field of a struct literal leaves the literal
    /// holding. A reader whose names are free to be taken over by one position
    /// and not by a field answers apart.
    fn of_field(&self, value: &HirExpr) -> StorageProvenance {
        self.provenance_of(value)
    }

    /// Where the storage `value` evaluates to came from.
    ///
    /// Read through the casts around it: the widening to `T | null` a nullable
    /// slot carries is the same storage under another type.
    fn provenance_of(&self, value: &HirExpr) -> StorageProvenance {
        let value = value.peel_casts();
        match value.storage_origin() {
            StorageOrigin::Object(_) => StorageProvenance::Made(MadeShape::Object),
            StorageOrigin::ZeroedBuffer
            | StorageOrigin::ArrayLiteral(_)
            | StorageOrigin::ArrayRepeat
            | StorageOrigin::ArrayConcat => StorageProvenance::Made(MadeShape::Array),
            StorageOrigin::StringConcat => StorageProvenance::Made(MadeShape::Text),

            StorageOrigin::StructLiteral(literal) => {
                let takeover = self.takeover_of(literal);
                StorageProvenance::of_parts(takeover.fields.iter().map(|field| field.provenance))
            }
            StorageOrigin::EnumLiteral(payload) => self.of_payload(payload),
            StorageOrigin::TupleLiteral => {
                StorageProvenance::Unproven(UnprovenStorage::BorrowedPart)
            }
            StorageOrigin::Branch => self.of_branches(value),
            StorageOrigin::Block(block) => self.of_block(value, block),

            StorageOrigin::Call(call) => match self.call_hands_over(&call.target) {
                true => StorageProvenance::HandedOver,
                false => StorageProvenance::Unproven(UnprovenStorage::CalleeMayAlias),
            },
            StorageOrigin::Awaited | StorageOrigin::Launch => {
                StorageProvenance::Unproven(UnprovenStorage::ResultOfLaunch)
            }
            StorageOrigin::LocalRead(local) => self.of_local(local),
            StorageOrigin::ParamRead(param) => self.of_param(param),
            StorageOrigin::Unshared | StorageOrigin::ThreadHandle => StorageProvenance::HandedOver,

            StorageOrigin::SharedObject
            | StorageOrigin::ShareOfOwned
            | StorageOrigin::WeakShare
            | StorageOrigin::Environment => StorageProvenance::Counted,
            StorageOrigin::FrameObject => StorageProvenance::FrameResident,
            StorageOrigin::StringLiteral => StorageProvenance::Static,
            StorageOrigin::Null | StorageOrigin::NoStorage => StorageProvenance::Nothing,
            StorageOrigin::Projection | StorageOrigin::OtherRead | StorageOrigin::Cast => {
                StorageProvenance::EXISTING
            }
        }
    }

    /// The provenance of an enum value, which lies in its slot and releases its
    /// payload.
    fn of_payload(&self, payload: &[HirExpr]) -> StorageProvenance {
        let taken_over = payload
            .iter()
            .filter(|operand| operand.ty.enum_payload_is_taken_over());
        StorageProvenance::of_parts(taken_over.map(|operand| self.provenance_of(operand)))
    }

    /// The provenance of a value one of several branches provides. A branch that
    /// leaves provides nothing.
    fn of_branches(&self, choice: &HirExpr) -> StorageProvenance {
        let branches = choice.value_children().unwrap_or_default();
        let provided = branches
            .into_iter()
            .map(|branch| match branch.leaves_join() {
                true => StorageProvenance::Nothing,
                false => self.provenance_of(branch),
            });
        StorageProvenance::of_choices(provided)
    }

    /// The provenance of a block's value: the buffer an array literal of
    /// pointers lowers to, or whatever the tail is. A tail that only carries the
    /// value past the block's releases is what its binding was made from.
    fn of_block(&self, value: &HirExpr, block: &HirBlock) -> StorageProvenance {
        match (value.fills_a_buffer_it_allocated(), &block.result) {
            (true, _) => StorageProvenance::Made(MadeShape::Array),
            (false, Some(tail)) => {
                self.provenance_of(block.value_only_its_tail_reads().unwrap_or(tail))
            }
            (false, None) => StorageProvenance::Nothing,
        }
    }

    /// Which owning fields of `literal` it takes over, which it only carries and
    /// which hold a count of their own.
    ///
    /// A field that can hold no storage anyone releases (a scalar, a type this
    /// reader vouches for) is left out.
    fn takeover_of(&self, literal: &HirStructInit) -> LiteralTakeover {
        let holds_storage = |field: &&HirFieldInit| {
            field.value.ty.can_carry_storage() && !self.owns_nothing(&field.value.ty)
        };
        LiteralTakeover {
            counted: literal
                .fields
                .iter()
                .filter(|field| field.value.ty.is_counted_handle())
                .map(|field| field.index)
                .collect(),
            fields: literal
                .fields
                .iter()
                .filter(holds_storage)
                .map(|field| FieldTakeover {
                    index: field.index,
                    provenance: self.of_field(&field.value),
                })
                .collect(),
        }
    }
}

/// The premises of a reader that holds only the expression.
pub struct NoPremises;

impl Premises for NoPremises {}

/// The premises of a store into a place that will own the value: a field, an
/// array slot.
///
/// The names the body has no other use for are given up to that place. A struct
/// literal's fields are asked of `literals` alone: a clean temp a literal's field
/// reads is still released under its own name, so the literal only carries it.
pub struct MoveInPremises<'a, L> {
    /// The locals holding one allocation, moved in at most once
    /// ([`clean_move_ins`](crate::ownership::clean_move_ins)).
    pub clean_temps: &'a HashSet<LocalId>,
    /// The parameters whose value the caller gave up to this store.
    pub own_params: &'a HashSet<ParamId>,
    /// What the body knows of a struct literal's fields.
    pub literals: L,
}

impl<L: Premises> Premises for MoveInPremises<'_, L> {
    fn of_local(&self, local: LocalId) -> StorageProvenance {
        match self.clean_temps.contains(&local) {
            true => StorageProvenance::HandedOver,
            false => StorageProvenance::EXISTING,
        }
    }

    fn of_param(&self, param: ParamId) -> StorageProvenance {
        match self.own_params.contains(&param) {
            true => StorageProvenance::HandedOver,
            false => StorageProvenance::EXISTING,
        }
    }

    fn call_hands_over(&self, target: &HirCallTarget) -> bool {
        self.literals.call_hands_over(target)
    }

    fn owns_nothing(&self, ty: &HirType) -> bool {
        self.literals.owns_nothing(ty)
    }

    fn of_field(&self, value: &HirExpr) -> StorageProvenance {
        self.literals.of_field(value)
    }
}

/// Which owning fields of a struct literal it takes over, which it only
/// carries, and which hold a count of their own.
///
/// The one per-field answer the readers of a literal share: the release of a
/// `let` (a literal that carries nothing is fresh), the value positions (a taken
/// field leaves by the field door, a carried one goes where the literal goes)
/// and the field plan (a carried field holds a value its own owner releases, so
/// a store into it must not release what it displaces).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiteralTakeover {
    fields: Vec<FieldTakeover>,
    /// The `Shared<T>` and `Weak<T>` fields, by flattened index. The literal
    /// holds one reference in each, whoever else holds others.
    counted: Vec<FieldIndex>,
}

/// One owning field of a literal, by its flattened index, and where its value
/// came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FieldTakeover {
    index: FieldIndex,
    provenance: StorageProvenance,
}

impl LiteralTakeover {
    /// The fields whose value the literal is the only holder of.
    pub fn taken(&self) -> impl Iterator<Item = FieldIndex> + '_ {
        self.fields
            .iter()
            .filter(|field| field.provenance.becomes_a_part())
            .map(|field| field.index)
    }

    /// The fields whose value another owner keeps releasing.
    pub fn carried(&self) -> impl Iterator<Item = FieldIndex> + '_ {
        self.fields
            .iter()
            .filter(|field| !field.provenance.becomes_a_part())
            .map(|field| field.index)
    }

    /// `true` when the literal owes a release of its own: for a value it took
    /// over, or for a reference it counts. One that only carries owes none.
    #[must_use]
    pub fn owes_a_release(&self) -> bool {
        self.taken().next().is_some() || !self.counted.is_empty()
    }
}

#[cfg(test)]
#[path = "provenance_tests.rs"]
mod tests;
