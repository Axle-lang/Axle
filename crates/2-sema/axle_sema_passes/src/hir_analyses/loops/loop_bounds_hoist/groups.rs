//! Sites gathered into groups, each group admitted or refused as a whole, and
//! the precheck of every admitted one.
//!
//! A group is the accesses of one array, at one level, whose canonical indices
//! differ by a literal: `pixels[source]`, `pixels[source + 1]`,
//! `pixels[source + 2]` are one group whose window is `[0, 2]`. Two cursors
//! into one array (`upper`, `lower`) are two groups, each with its precheck.
//!
//! # What a group owes
//!
//! - **An unconditional member.** The window is drawn only from accesses that
//!   run on every iteration: a failing precheck must mean one of *them* would
//!   have trapped. A conditional access is covered only when its offset lies
//!   inside that window — every index the precheck passed is in bounds, and
//!   one that is never formed costs nothing.
//! - **One width.** The canonical value is an integer; the machine forms it
//!   modulo each node's width. A group whose nodes compute in one signed width
//!   is exact under a ceiling the kernel names; a narrow node extended into a
//!   wider one is not its residue any more, so a group mixing widths — or
//!   computing in an unsigned one, which wraps into the valid range instead of
//!   below it — keeps its guards. An index that computes nothing (an
//!   induction, a place) is exact outright.
//! - **The kernel's bounds.** [`admit`] refuses a stride, a window or a depth
//!   the `i128` span cannot hold, and states the ceiling.
//!
//! # What a covered access carries
//!
//! Its guard, `Elided`, and on the root `+` / `-` of its index the overflow
//! claim the precheck's range and its operands' signs together justify
//! ([`exactness`](super::exactness)). Only the root: an inner node such as
//! `a * k` in `a * k - b` can wrap on the way to an index that does not, and
//! the step that moves a cursor past the last iteration forms a value no
//! access reads.

use std::collections::HashSet;

use axle_common::span_width::SpanWidth;
use axle_common::word_access::{WordAccess, WordGuard};
use axle_common::IntKind;
use axle_hir_core::ids::LocalId;
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::tables::builtins;
use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource, HirPrecheckWindow};

use axle_hir::build::refresh_subtree_ids;
use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::NodeIdAllocator;
use axle_hir::query::place::Place;
use axle_hir::stmt::{HirBlock, HirBoundsPrecheck, HirPrecheckLevel};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_lvalue_mut, HirVisitMut};

use axle_sema_decisions::record;
use axle_sema_facts::loops::canon::AtomKey;
use axle_sema_kernel::induction::{admit, span_width, LevelId, Poly};

use super::base::at_first_iteration;
use super::exactness::mark_exact;
use super::nest::Nest;
use super::sites::Site;
use super::unconditional::{access_id, checked_word_read, AccessId};
use super::verdict::{self, Coverage};

/// What a nest's hoist produces: the prechecks, and the accesses they cover.
#[derive(Default)]
pub(super) struct Hoist {
    pub(super) prechecks: Vec<HirBoundsPrecheck>,
    pub(super) covered: HashSet<AccessId>,
}

/// What makes two sites one group.
#[derive(PartialEq, Eq)]
struct GroupKey {
    shape: Shape,
    width: Option<IntKind>,
}

/// Everything about a group but the width its index computes in.
#[derive(Clone, PartialEq, Eq)]
struct Shape {
    array: Place,
    level: LevelId,
    len_source: HirLenSource,
    extent: u32,
    invariant: Poly<AtomKey>,
    strides: Vec<(LevelId, i128)>,
}

/// One site read for grouping: its shape, the width it computes in (`None`
/// for an exact index), and its offset.
struct Keyed<'s> {
    site: &'s Site,
    shape: Shape,
    width: Option<IntKind>,
    offset: i128,
}

/// A site that has a group: its key and its offset in it.
struct Member<'s> {
    site: &'s Site,
    offset: i128,
}

struct Group<'s> {
    key: GroupKey,
    members: Vec<Member<'s>>,
}

/// Group `sites`, admit what can be admitted, and build the prechecks. Cloned
/// expressions are re-stamped from `ids` (I-SEMA-5).
pub(super) fn hoist(nest: &Nest<'_>, sites: &[Site], ids: &mut NodeIdAllocator) -> Hoist {
    let keyed: Vec<Keyed<'_>> = sites.iter().filter_map(keyed).collect();
    let mut groups: Vec<Group<'_>> = Vec::new();
    for k in &keyed {
        let key = GroupKey {
            shape: k.shape.clone(),
            width: k
                .width
                .or_else(|| sole_width(&keyed, &k.shape).filter(|w| exact_fits(k.site, *w))),
        };
        let member = Member {
            site: k.site,
            offset: k.offset,
        };
        match groups.iter_mut().find(|g| g.key == key) {
            Some(group) => group.members.push(member),
            None => groups.push(Group {
                key,
                members: vec![member],
            }),
        }
    }
    let mut out = Hoist::default();
    for group in &groups {
        if let Some(precheck) = precheck(nest, group, &mut out.covered, ids) {
            out.prechecks.push(precheck);
        }
    }
    for site in sites {
        let coverage = Coverage::of(out.covered.contains(&site.id));
        let node = site.node;
        record(move || verdict::access(node, coverage));
    }
    out
}

/// The one width the sites of `shape` compute in, when they agree on one.
///
/// An exact index (an induction, a place) forms its value whatever width it is
/// read in, so it joins its shape's group under that width: the ceiling the
/// width owes only adds a check, and `a[i]` beside `a[i + 2]` is one group, not
/// two.
fn sole_width(keyed: &[Keyed<'_>], shape: &Shape) -> Option<IntKind> {
    let mut widths = keyed
        .iter()
        .filter(|k| &k.shape == shape)
        .filter_map(|k| k.width);
    let first = widths.next()?;
    widths.all(|w| w == first).then_some(first)
}

/// Whether an exact index can read as a value of `width`: a signed type no
/// wider, so its first value lies in the window the width's argument starts
/// from.
fn exact_fits(site: &Site, width: IntKind) -> bool {
    site.idx
        .ty
        .int_kind()
        .is_some_and(|k| k.is_signed() && k.bits() <= width.bits())
}

/// A site's shape, width and offset, or `None` when its index has no
/// canonical form or computes in more than one width.
fn keyed(site: &Site) -> Option<Keyed<'_>> {
    let canon = site.canon.as_ref()?;
    let width = match canon.widths.split_first() {
        None => None,
        Some((first, rest)) => {
            let root_signed = site.idx.ty.int_kind().is_some_and(IntKind::is_signed);
            if rest.iter().any(|w| w != first) || !first.is_signed() || !root_signed {
                return None;
            }
            Some(*first)
        }
    };
    let invariant = canon.value.invariant_part();
    Some(Keyed {
        site,
        shape: Shape {
            array: site.array.clone(),
            level: site.level,
            len_source: site.len_source,
            extent: site.extent,
            invariant: invariant.without_constant(),
            strides: canon.value.strides().collect(),
        },
        width,
        offset: invariant.constant_term(),
    })
}

/// The precheck of `group`, recording the accesses it covers, or `None` when
/// the group owes something it cannot give (see the module doc).
fn precheck(
    nest: &Nest<'_>,
    group: &Group<'_>,
    covered: &mut HashSet<AccessId>,
    ids: &mut NodeIdAllocator,
) -> Option<HirBoundsPrecheck> {
    let unconditional = group.members.iter().filter(|m| m.site.unconditional);
    let reference = unconditional.clone().min_by_key(|m| m.offset)?;
    let lo = reference.offset;
    let hi = unconditional.map(|m| m.offset).max()?;
    let path = nest.path(group.key.shape.level);
    let strides: Vec<i128> = path
        .iter()
        .map(|&l| {
            group
                .key
                .shape
                .strides
                .iter()
                .find(|(id, _)| *id == l)
                .map_or(0, |(_, s)| *s)
        })
        .collect();
    let reach = hi.checked_sub(lo)?;
    let index_limit = match admit(group.key.width.map(IntKind::bits), &strides, (0, reach)).ok()? {
        Some(limit) => Some(i64::try_from(limit).ok()?),
        None => None,
    };
    let window = HirPrecheckWindow {
        lo: 0,
        hi: i64::try_from(reach).ok()?,
    };
    let site = reference.site;
    let mut base = at_first_iteration(nest, &path, &site.positions, &site.idx)?;
    let mut receiver = site.receiver.clone();
    let mut levels = Vec::with_capacity(path.len());
    for (&l, &stride) in path.iter().zip(&strides) {
        let shape = &nest.level(l).shape;
        let mut first = shape.first.clone();
        let mut limit = shape.limit.clone();
        refresh_subtree_ids(&mut first, ids);
        refresh_subtree_ids(&mut limit, ids);
        levels.push(HirPrecheckLevel {
            first,
            limit,
            step: shape.step,
            stride: i64::try_from(stride).ok()?,
        });
    }
    refresh_subtree_ids(&mut base, ids);
    refresh_subtree_ids(&mut receiver, ids);
    covered.extend(
        group
            .members
            .iter()
            .filter(|m| (lo..=hi).contains(&m.offset))
            .map(|m| m.site.id),
    );
    let mut precheck = HirBoundsPrecheck {
        receiver,
        len_source: site.len_source,
        levels,
        base,
        window,
        extent: group.key.shape.extent,
        index_limit,
        width: SpanWidth::default(),
    };
    precheck.width = width_of(&precheck);
    Some(precheck)
}

/// The width `precheck`'s span holds exactly in, read off the values it adds.
pub(crate) fn width_of(precheck: &HirBoundsPrecheck) -> SpanWidth {
    let strides: Vec<i128> = precheck
        .levels
        .iter()
        .map(|l| i128::from(l.stride))
        .collect();
    span_width(
        precheck.operand_bits(),
        &strides,
        (
            i128::from(precheck.window.lo),
            i128::from(precheck.window.hi),
        ),
        precheck.extent,
    )
}

/// The unchecked builtin performing what `target`'s checked word access does:
/// the guard is a property of the call, and the proof the precheck carries is
/// what licenses dropping it.
fn unguarded_twin(target: &HirCallTarget) -> Option<HirCallTarget> {
    let HirCallTarget::Builtin(id) = target else {
        return None;
    };
    let access = builtins::word_intrinsic(*id)?.access;
    builtins::word_builtin(WordAccess {
        guard: WordGuard::Unchecked,
        ..access
    })
    .map(HirCallTarget::Builtin)
}

/// Flip every covered access in `body` to `Elided` — a word read to its
/// unchecked builtin — and stamp the overflow claim on the root of its index.
///
/// `nonneg` holds the locals `≥ 0` everywhere in the enclosing function, read
/// off its whole body.
pub(super) fn flip(body: &mut HirBlock, covered: &HashSet<AccessId>, nonneg: &HashSet<LocalId>) {
    if covered.is_empty() {
        return;
    }
    GuardFlipper { covered, nonneg }.visit_block(body);
}

/// The verdict on an access the preheader precheck covers.
const HOISTED: Stamped<BoundsCheckPolicy> = Stamped {
    value: BoundsCheckPolicy::Elided,
    by: PassId::LoopBoundsHoist,
    why: Reason::HoistedPrecheck,
};

struct GuardFlipper<'a> {
    covered: &'a HashSet<AccessId>,
    /// The locals the body's non-negativity facts hold, the operand signs the
    /// overflow claim rests on.
    nonneg: &'a HashSet<LocalId>,
}

impl HirVisitMut for GuardFlipper<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        match &mut expr.kind {
            HirExprKind::Index(i) => {
                if self.covered.contains(&access_id(&i.idx)) {
                    i.set_check(HOISTED);
                    mark_exact(&mut i.idx, self.nonneg);
                }
            }
            HirExprKind::Call(call) => {
                let covered = checked_word_read(call)
                    .is_some_and(|word| self.covered.contains(&access_id(word.idx)));
                if covered {
                    if let Some(unguarded) = unguarded_twin(&call.target) {
                        call.target = unguarded;
                        if let Some(idx) = call.args.get_mut(1) {
                            mark_exact(idx, self.nonneg);
                        }
                    }
                }
            }
            _ => {}
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        let covered = match lvalue {
            HirLValue::Index { idx, .. } => self.covered.contains(&access_id(idx)),
            HirLValue::Local(_)
            | HirLValue::Param(_)
            | HirLValue::Field { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => false,
        };
        if covered {
            lvalue.set_index_check(HOISTED);
            if let HirLValue::Index { idx, .. } = lvalue {
                mark_exact(idx, self.nonneg);
            }
        }
        walk_hir_lvalue_mut(self, lvalue);
    }
}
