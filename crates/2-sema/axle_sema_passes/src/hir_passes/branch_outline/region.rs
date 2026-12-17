//! Which part of a body leaves it, and whether it may.
//!
//! A region is a run of top-level statements — the **tail** after an early-return
//! guard, or the **block of an `if`** (its `then`, or a terminal `else`) — ending
//! with its block's parked `result`. It leaves only when it allocates and captures
//! nothing that depends on staying where it is; every refusal leaves the body as
//! written.
//!
//! [`Region::first_of`] takes the first region of a function that may leave it and reports
//! where it sat ([`RegionAt`]) and what it reads from outside (a `Capture`, in the
//! order the outlined function takes it), from the shared `outlining::scan`. A `Tail` is admitted only behind a
//! `{ return; }` guard whose other side is the rest of the body
//! ([`Region::returns_at_once`]); the `if`'s two blocks are asked directly.
//!
//! A capture reaches the new function **by value**, so a region that writes one
//! would edit its own copy. Reads of non-owning types and writes to locals the
//! region declares are the admitted cases; every other outer write refuses.
//!
//! The two classifiers are exhaustive, so a new statement or expression kind is
//! refused until someone decides otherwise.

use std::collections::{BTreeSet, HashSet};

use axle_common::OwnershipKind;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::SelfAbiKind;

use axle_hir::expr::HirExpr;
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirElse, HirStmt, HirStmtKind};
use axle_hir::visitor::HirVisit;

use crate::hir_passes::outlining::scan::{owns_nothing, Capture, Scan};

/// Where the region sits in the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RegionAt {
    /// Top-level statements `start..` — the rest of the body after a guard
    /// that returns.
    Tail { start: usize },
    /// The `then` block of the `if` at top-level statement `stmt`.
    Then { stmt: usize },
    /// The terminal `else` block of the `if` at top-level statement `stmt`.
    Else { stmt: usize },
}

/// An admitted region.
#[derive(Debug)]
pub(super) struct Region {
    pub(super) at: RegionAt,
    pub(super) captures: Vec<Capture>,
    /// The locals the region declares, which move with it.
    pub(super) declared: HashSet<LocalId>,
}

impl RegionAt {
    /// The block the region ends: the body for a tail, the branch for a block.
    pub(super) fn block_in(self, caller: &mut HirFunction) -> Option<&mut HirBlock> {
        let stmt = match self {
            RegionAt::Tail { .. } => return Some(&mut caller.body),
            RegionAt::Then { stmt } | RegionAt::Else { stmt } => stmt,
        };

        let HirStmtKind::If(branch) = &mut caller.body.stmts.get_mut(stmt)?.kind else {
            return None;
        };

        match (self, &mut branch.else_arm) {
            (RegionAt::Then { .. }, _) => Some(&mut branch.then_block),
            (_, Some(HirElse::Block(block))) => Some(block),
            (_, Some(HirElse::ElseIf(_)) | None) => None,
        }
    }
}

impl Region {
    /// The first region of `f` that may leave it, or `None`.
    pub(super) fn first_of(program: &HirProgram, f: &HirFunction) -> Option<Self> {
        let stmts = &f.body.stmts;
        for (i, stmt) in stmts.iter().enumerate() {
            let HirStmtKind::If(branch) = &stmt.kind else {
                continue;
            };

            let rest = &stmts[i + 1..];
            let has_rest = !rest.is_empty() || f.body.result.is_some();
            let guards = Self::returns_at_once(&branch.then_block);
            if f.return_type == HirType::Unit && guards && has_rest {
                let tail = RegionAt::Tail { start: i + 1 };
                if let Some(region) = Self::admit(program, f, rest, f.body.result.as_deref(), tail)
                {
                    return Some(region);
                }
            }

            if let Some(region) =
                Self::admit_block(program, f, &branch.then_block, RegionAt::Then { stmt: i })
            {
                return Some(region);
            }

            if let Some(HirElse::Block(block)) = &branch.else_arm {
                if let Some(region) =
                    Self::admit_block(program, f, block, RegionAt::Else { stmt: i })
                {
                    return Some(region);
                }
            }
        }
        None
    }

    /// `{ return; }`, possibly after statements that only clean up — the guard
    /// whose other side is the tail.
    fn returns_at_once(block: &HirBlock) -> bool {
        block.result.is_none()
            && matches!(block.stmts.last(), Some(s) if matches!(s.kind, HirStmtKind::Return(None)))
    }

    fn admit_block(
        program: &HirProgram,
        f: &HirFunction,
        block: &HirBlock,
        at: RegionAt,
    ) -> Option<Self> {
        Self::admit(program, f, &block.stmts, block.result.as_deref(), at)
    }

    /// `stmts` then `result` as a region of `f`, when every condition in the
    /// module doc holds.
    fn admit(
        program: &HirProgram,
        f: &HirFunction,
        stmts: &[HirStmt],
        result: Option<&HirExpr>,
        at: RegionAt,
    ) -> Option<Self> {
        let mut scan = Scan::of(program, f, stmts);

        if let Some(result) = result {
            scan.visit_expr(result);
        }

        if scan.is_refused() || !scan.heavy {
            return None;
        }

        // The closure is the caller's bindings the region reads **and** writes: a
        // written local is captured by value like a read one. Every outer write
        // refuses below, so the union is what reaches a write never read back.
        let mut outer: BTreeSet<LocalId> = scan.read_locals.clone();
        outer.extend(scan.written_locals.iter().copied());
        let outer: Vec<LocalId> = outer
            .into_iter()
            .filter(|l| !scan.declared.contains(l))
            .collect();

        let admitted_locals = outer.iter().all(|l| {
            let local = f.locals.iter().find(|local| local.id == *l);
            !scan.written_locals.contains(l)
                && local.is_some_and(|local| owns_nothing(program, &local.ty))
        });

        // A moved branch reads its parameters, as it reads its locals.
        let admitted_params = scan.written_params.is_empty()
            && scan.read_params.iter().all(|p| {
                let param = f.params.iter().find(|param| param.id == *p);
                param.is_some_and(|param| {
                    param.ownership != OwnershipKind::Owned || owns_nothing(program, &param.ty)
                })
            });

        let admitted_self = !scan.reads_self || f.self_abi == SelfAbiKind::Pointer;
        let cleanups_inner = scan.direct_locals.iter().all(|l| scan.declared.contains(l));
        if !(admitted_locals && admitted_params && admitted_self && cleanups_inner) {
            return None;
        }

        let mut captures: Vec<Capture> = Vec::new();
        if scan.reads_self {
            captures.push(Capture::SelfValue);
        }
        captures.extend(scan.read_params.iter().map(|p| Capture::Param(*p)));
        captures.extend(outer.into_iter().map(Capture::Local));

        Some(Self {
            at,
            captures,
            declared: scan.declared,
        })
    }
}
