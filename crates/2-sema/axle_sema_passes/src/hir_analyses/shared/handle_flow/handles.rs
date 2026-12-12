//! Which bindings of one function hold handles, and what an expression over
//! them names.
//!
//! A binding is tracked when its declared type is a `Future<T>` or an array
//! of them. An expression names a [`Target`] when it reads such a binding, or
//! indexes an array one; anything else — a field, a call result — is a handle
//! the walk does not follow.

use std::collections::HashMap;

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;

use super::flow::{Binding, Target};

/// Whether a tracked binding holds one handle or an array of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Handle,
    Array,
}

fn shape_of(ty: &HirType) -> Option<Shape> {
    if ty.is_future_handle() {
        return Some(Shape::Handle);
    }
    ty.array_element()
        .filter(|elem| elem.is_future_handle())
        .map(|_| Shape::Array)
}

/// The tracked bindings of one function, with the names the source gave them.
pub(super) struct Handles {
    tracked: HashMap<Binding, (String, Shape)>,
}

impl Handles {
    pub(super) fn of(f: &HirFunction) -> Self {
        let locals = f.locals.iter().filter_map(|l| {
            let shape = shape_of(&l.ty)?;
            Some((Binding::Local(l.id), (l.name.clone(), shape)))
        });
        let params = f.params.iter().filter_map(|p| {
            let shape = shape_of(&p.ty)?;
            Some((Binding::Param(p.id), (p.name.clone(), shape)))
        });
        Self {
            tracked: locals.chain(params).collect(),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.tracked.is_empty()
    }

    pub(super) fn tracks(&self, b: Binding) -> bool {
        self.tracked.contains_key(&b)
    }

    /// The name the source gave `b`, for a diagnostic.
    pub(super) fn name(&self, b: Binding) -> &str {
        self.tracked.get(&b).map_or("", |(name, _)| name.as_str())
    }

    /// The tracked binding `e` reads, if it reads one.
    pub(super) fn binding(&self, e: &HirExpr) -> Option<Binding> {
        let b = if let HirExprKind::Local(id) = e.kind {
            Binding::Local(id)
        } else if let HirExprKind::Param(id) = e.kind {
            Binding::Param(id)
        } else {
            return None;
        };
        self.tracks(b).then_some(b)
    }

    /// What consuming the value of `e` drains: a binding's handle, every
    /// element of an array binding, or one element of one.
    pub(super) fn target(&self, e: &HirExpr) -> Option<Target> {
        if let Some(b) = self.binding(e) {
            return self.tracked.get(&b).map(|(_, shape)| match shape {
                Shape::Handle => Target::Handle(b),
                Shape::Array => Target::EveryElement(b),
            });
        }
        let HirExprKind::Index(i) = &e.kind else {
            return None;
        };
        let b = self.binding(&i.receiver)?;
        if let HirExprKind::IntLiteral(at) = i.idx.kind {
            Some(Target::Element(b, at))
        } else {
            Some(Target::SomeElement(b))
        }
    }
}
