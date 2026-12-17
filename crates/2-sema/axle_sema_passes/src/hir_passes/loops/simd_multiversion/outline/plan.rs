//! The admission of one loop: what it captures, whether each capture may
//! cross the call, and the signature the admitted captures give.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use axle_common::OwnershipKind;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ParamPassing, SelfAbiKind};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter, HirProgram, NodeIdAllocator};
use axle_hir::stmt::HirStmt;

use axle_sema_facts::place::counts::{BufferCount, BufferCounts};

use super::journal;
use super::remat::Rematerialisation;
use super::select::{
    leaves_enough_around, outermost_loop_sizes, statements_in, HotBecause, HotLoop, HotLoops,
};
use super::stays::LoopStays;
use crate::hir_passes::loops::simd_multiversion::copyable::Candidate;
use crate::hir_passes::loops::simd_multiversion::gaining::GainingLoops;
use crate::hir_passes::outlining::capture::{Captured, Written};
use crate::hir_passes::outlining::scan::{owns_nothing, Capture, Scan};

/// One loop, admitted to move, and what crosses the call.
pub(super) struct LoopMove {
    /// The node that names the loop in its function.
    pub(super) anchor: HirNodeId,
    /// What the loop reads or writes from outside, in parameter order.
    pub(super) captures: Vec<Captured>,
    /// The one outer scalar the loop assigns whole, carried in and out.
    pub(super) result: Option<LocalId>,
    /// Why the loop is hot.
    pub(super) because: HotBecause,
    /// The locals the loop declares, which move with it.
    pub(super) declared: HashSet<LocalId>,
    /// Declarations of wide vector locals the loop reads, which the caller
    /// keeps and the new function defines again ahead of the loop.
    pub(super) copied: Vec<HirStmt>,
}

/// What [`LoopMove::signature`] computes.
pub(super) struct Signature {
    pub(super) params: Vec<HirParameter>,
    pub(super) args: Vec<HirExpr>,
    pub(super) map: HashMap<Capture, ParamId>,
    pub(super) result_param: Option<ParamId>,
    pub(super) returns: HirType,
    /// The element count of each array parameter whose argument the caller
    /// knows: what the new function's one caller passes, true at entry.
    pub(super) entry_buffer_counts: BTreeMap<ParamId, u64>,
}

impl LoopMove {
    /// The admitted moves of `f`, in body order.
    pub(super) fn all_of(
        program: &HirProgram,
        f: &HirFunction,
        gaining: &mut GainingLoops,
        entered: &HashSet<FunctionId>,
    ) -> Vec<Self> {
        let total = f.body.stmt_count();
        let whole_copy = (Candidate { program, f }).is_copyable();

        // A copyable function moves only a loop with enough besides it: when no
        // loop of the body could be surrounded so, nothing moves, and the
        // vectoriser need not be asked.
        let could_move = !whole_copy
            || outermost_loop_sizes(&f.body)
                .into_iter()
                .any(|inside| leaves_enough_around(total, inside));
        if !could_move {
            return Vec::new();
        }

        let hot = HotLoops::of(program, f, gaining.of(f), entered);
        if hot.is_empty() {
            return Vec::new();
        }

        let remat = Rematerialisation::of(program, f);
        hot.into_iter()
            .filter_map(|hot| {
                let inside = statements_in(&hot.stmt);
                let surrounded = leaves_enough_around(total, inside);
                if !surrounded && whole_copy {
                    return None;
                }
                match Self::of(program, f, &remat, &hot) {
                    Ok(planned) => Some(planned),
                    Err(stays) => {
                        journal::file_stays(program, f, hot.anchor, hot.because, &stays);
                        None
                    }
                }
            })
            .collect()
    }

    /// The move of `stmt` out of `f`, when the module doc's rules admit it.
    fn of(
        program: &HirProgram,
        f: &HirFunction,
        remat: &Rematerialisation,
        hot: &HotLoop,
    ) -> Result<Self, LoopStays> {
        let HotLoop {
            anchor,
            stmt,
            because,
        } = hot;
        let alone = Scan::of(program, f, std::slice::from_ref(stmt));
        let copied = remat.copies_for(&alone);
        let scan = match copied.is_empty() {
            true => alone,
            false => Scan::of(program, f, &Self::run_after(&copied, stmt)),
        };

        let admission = Admission { program, f, scan };
        admission.stays_whole()?;

        let result = admission.carried_result()?;
        let mut captures = Vec::new();
        captures.extend(admission.receiver_capture()?);
        captures.extend(admission.param_captures()?);
        captures.extend(admission.local_captures(result)?);
        let copied_locals: HashSet<LocalId> = copied
            .iter()
            .filter_map(HirStmt::as_variable_decl)
            .map(|decl| decl.local)
            .collect();
        let declared = admission
            .scan
            .declared
            .difference(&copied_locals)
            .copied()
            .collect();
        Ok(Self {
            anchor: *anchor,
            because: *because,
            captures,
            result,
            declared,
            copied,
        })
    }

    /// The loop with the copied declarations ahead of it: scanned as one run,
    /// a copied vector reads as declared inside it and its operands as
    /// ordinary captures.
    fn run_after(copied: &[HirStmt], stmt: &HirStmt) -> Vec<HirStmt> {
        copied
            .iter()
            .cloned()
            .chain(std::iter::once(stmt.clone()))
            .collect()
    }

    /// The parameters the loop's captures become, the arguments the call
    /// passes, and the result it hands back.
    pub(super) fn signature(
        &self,
        caller: &HirFunction,
        ids: &mut NodeIdAllocator,
    ) -> Option<Signature> {
        let span = caller.span;
        let caller_counts = BufferCounts::of_function(caller);
        let mut params = Vec::new();
        let mut args = Vec::new();
        let mut map = HashMap::new();
        let mut entry_buffer_counts = BTreeMap::new();

        for (position, captured) in (0u32..).zip(&self.captures) {
            let id = ParamId::new(position);
            let bound = captured.bind(caller)?;
            if let Some(count) = Self::known_count(captured, &bound.param.ty, &caller_counts) {
                entry_buffer_counts.insert(id, count);
            }
            map.insert(captured.capture, id);
            args.push(HirExpr::new(
                ids.fresh(),
                span,
                bound.param.ty.clone(),
                bound.arg,
            ));
            params.push(HirParameter { id, ..bound.param });
        }

        let (result_param, returns) = match self.result {
            Some(r) => {
                let local = caller.local(r)?;
                let id = ParamId::new(u32::try_from(params.len()).ok()?);
                params.push(HirParameter {
                    id,
                    name: local.name.clone(),
                    ty: local.ty.clone(),
                    ownership: OwnershipKind::Borrowed,
                    span: local.span,
                    ..Default::default()
                });
                args.push(HirExpr::new(
                    ids.fresh(),
                    span,
                    local.ty.clone(),
                    HirExprKind::Local(r),
                ));
                (Some(id), local.ty.clone())
            }
            None => (None, HirType::Unit),
        };

        Some(Signature {
            params,
            args,
            map,
            result_param,
            returns,
            entry_buffer_counts,
        })
    }

    /// The element count of the buffer `captured` passes, when it is a dynamic
    /// array the caller never re-binds, so it still holds the buffer its
    /// count was read off when the call runs. The loop moves out of the
    /// caller's body, which `caller_counts` was read over, so a re-binding
    /// inside the loop withholds the count too.
    fn known_count(
        captured: &Captured,
        param_ty: &HirType,
        caller_counts: &BufferCounts,
    ) -> Option<u64> {
        if !param_ty.is_dynamic_array() {
            return None;
        }

        let known = match captured.capture {
            Capture::Local(local) => caller_counts.count(local),
            Capture::Param(param) => caller_counts.param_count(param),
            Capture::SelfValue => None,
        };

        match known {
            Some(BufferCount::Trusted(count)) => Some(count),
            Some(BufferCount::Rebound) | None => None,
        }
    }
}

/// One loop of `f`, scanned, being asked what crosses the call.
struct Admission<'p> {
    program: &'p HirProgram,
    f: &'p HirFunction,
    scan: Scan<'p>,
}

impl Admission<'_> {
    /// Whether the loop leaves nothing behind that the caller must finish: no
    /// refused construct, no cleanup of an outer local, and a receiver that is
    /// the caller's object.
    fn stays_whole(&self) -> Result<(), LoopStays> {
        let scan = &self.scan;
        if let Some(construct) = scan.refusal {
            return Err(LoopStays::Construct(construct));
        }
        if !scan.direct_locals.iter().all(|l| scan.declared.contains(l)) {
            return Err(LoopStays::CleansUpAnOuterLocal);
        }
        self.receiver_moves()
    }

    /// A receiver read through a pointer is the caller's object; one passed by
    /// value would be a copy, and a write through it would land there.
    fn receiver_moves(&self) -> Result<(), LoopStays> {
        let f = self.f;
        let first_is_the_receiver = f.params.first().map(|p| p.id) == f.receiver_param();
        let moves =
            !self.scan.reads_self || (f.self_abi == SelfAbiKind::Pointer && first_is_the_receiver);
        match moves {
            true => Ok(()),
            false => Err(LoopStays::ReceiverIsNotThePointerFirst),
        }
    }

    fn is_outer(&self, local: LocalId) -> bool {
        !self.scan.declared.contains(&local)
    }

    /// A wide vector passed in would give the loop a signature the build's
    /// level and the copy disagree on, and it could not be an entry.
    fn is_narrow(&self, ty: &HirType) -> bool {
        !self.program.passes_wide_vector(ty)
    }

    /// The one outer scalar the loop assigns whole, if any. A second one, or
    /// one that is not a plain value, cannot come back through a return.
    fn carried_result(&self) -> Result<Option<LocalId>, LoopStays> {
        let mut rebound: Vec<LocalId> = self
            .scan
            .rebound_locals
            .iter()
            .copied()
            .filter(|l| self.is_outer(*l))
            .collect();
        rebound.sort();

        match rebound.as_slice() {
            [] => Ok(None),
            [only] => {
                let local = self.f.local(*only).ok_or(LoopStays::UnknownBinding)?;
                match local.ty.is_value_primitive() {
                    true => Ok(Some(*only)),
                    false => Err(LoopStays::CarriesAValueThatIsNotPlain(*only)),
                }
            }
            _ => Err(LoopStays::ReassignsSeveralOuterLocals(rebound)),
        }
    }

    /// The receiver, when the loop reads it. A by-address receiver is the
    /// caller's storage: the moved call would have to lend it, and
    /// `param_passing` has already run.
    fn receiver_capture(&self) -> Result<Option<Captured>, LoopStays> {
        if !self.scan.reads_self {
            return Ok(None);
        }

        let receiver = self.f.receiver_param().ok_or(LoopStays::UnknownBinding)?;
        let param = self.param(receiver)?;
        match param.passing == ParamPassing::ByAddress {
            true => Err(LoopStays::ReceiverByAddress),
            false => Ok(Some(Captured {
                capture: Capture::SelfValue,
                written: Written::No,
            })),
        }
    }

    /// Every parameter the loop touches. One that owns something stays with
    /// the caller, and a by-address one is refused for the receiver's reason:
    /// the moved call forwards a bare parameter where the slot expects the
    /// caller's address.
    fn param_captures(&self) -> Result<Vec<Captured>, LoopStays> {
        self.scan
            .touched_params()
            .into_iter()
            .map(|id| {
                let param = self.param(id)?;
                let owns_something = param.ownership == OwnershipKind::Owned
                    && !owns_nothing(self.program, &param.ty);
                let by_address = param.passing == ParamPassing::ByAddress;

                if owns_something {
                    return Err(LoopStays::OwnsAParameter(id));
                }
                if by_address {
                    return Err(LoopStays::ReadsAParameterByAddress(id));
                }
                if !self.is_narrow(&param.ty) {
                    return Err(LoopStays::TakesAWideParameter(id));
                }
                Ok(Captured {
                    capture: Capture::Param(id),
                    written: Written::from(self.scan.written_params.contains(&id)),
                })
            })
            .collect()
    }

    /// Every outer local the loop reaches, `result` aside: an array crosses as
    /// its pointer, anything else by value when the loop only reads it and a
    /// copy duplicates nothing.
    fn local_captures(&self, result: Option<LocalId>) -> Result<Vec<Captured>, LoopStays> {
        let scan = &self.scan;
        let mut reached: BTreeSet<LocalId> = scan.read_locals.clone();
        reached.extend(scan.written_locals.iter().copied());
        reached
            .into_iter()
            .filter(|l| self.is_outer(*l) && Some(*l) != result)
            .map(|l| {
                let ty = &self.f.local(l).ok_or(LoopStays::UnknownBinding)?.ty;
                let written = Written::from(scan.written_locals.contains(&l));
                let by_value =
                    written == Written::No && owns_nothing(self.program, ty) && self.is_narrow(ty);
                match (ty.is_dynamic_array() || by_value, written) {
                    (true, _) => Ok(Captured {
                        capture: Capture::Local(l),
                        written,
                    }),
                    (false, Written::Yes) => Err(LoopStays::WritesAnOuterLocal(l)),
                    (false, Written::No) if !self.is_narrow(ty) => {
                        Err(LoopStays::ReadsAWideOuterLocal(l))
                    }
                    (false, Written::No) => Err(LoopStays::ReadsAnOuterLocalThatOwns(l)),
                }
            })
            .collect()
    }

    fn param(&self, id: ParamId) -> Result<&HirParameter, LoopStays> {
        self.f
            .params
            .iter()
            .find(|param| param.id == id)
            .ok_or(LoopStays::UnknownBinding)
    }
}
