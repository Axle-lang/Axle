//! What a type gives access to — the reach question, as opposed to the shape
//! question `wrappers::peel` answers.
//!
//! The two are close enough to be confused and are not the same. A peeler asks
//! *what is this type* and stops the moment that is settled: a `Tuple`, a
//! `FunctionSig` and a `ptr<T>` are not class shapes, so every peeler answers
//! `None` for them and never looks inside. This module asks *does this type
//! hand somebody a route to an instance of that class*, and for that every
//! position counts — a shim taking `ptr<Rows>` reaches a `Rows` exactly as one
//! taking `Rows`.
//!
//! Entry: any [`HirType`]. Exit: the class ids it names, at any depth.
//! Exhaustive like the peelers, and for a sharper reason: the caller's failure
//! direction is to miss a route and keep a fact that route invalidates.

use std::collections::HashSet;

use crate::ids::TypeId;
use crate::ty::HirType;

impl HirType {
    /// Every class id this type names, at any depth, collected into `out`.
    ///
    /// The module header carries why this is not a peeler. What it means at a
    /// call site: the answer includes a class reached through a tuple element,
    /// a function signature's parameter or return, and a `ptr<T>` — every
    /// position a value of that class can travel in.
    pub fn collect_class_ids(&self, out: &mut HashSet<TypeId>) {
        match self {
            HirType::User(id) => {
                out.insert(*id);
            }
            // Both the contract and its arguments name types a value of this
            // shape travels as.
            HirType::TraitObject { trait_id, args } => {
                out.insert(*trait_id);
                for arg in args {
                    arg.collect_class_ids(out);
                }
            }
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::Nullable(inner)
            | HirType::Future(inner)
            | HirType::Range(inner)
            | HirType::ArenaRef(inner, _)
            | HirType::Array { elem: inner, .. }
            | HirType::Vec { elem: inner, .. } => inner.collect_class_ids(out),
            HirType::Ptr(inner) => {
                if let Some(inner) = inner {
                    inner.collect_class_ids(out);
                }
            }
            HirType::Tuple(shape) => {
                for e in &shape.elems {
                    e.collect_class_ids(out);
                }
            }
            HirType::Function(sig) => {
                for p in &sig.params {
                    p.collect_class_ids(out);
                }
                sig.return_type.collect_class_ids(out);
            }
            HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::U8
            | HirType::U16
            | HirType::U32
            | HirType::U64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
            | HirType::Unit
            | HirType::Error
            | HirType::Bounded { .. }
            | HirType::String
            | HirType::TypeParam(_) => {}
        }
    }
}
