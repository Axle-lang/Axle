//! Interprocedural parameter non-negativity — seed a free function's integer
//! parameters with the join of their proven call-site argument intervals, then
//! re-run the `range` interpretation on its body so an internal `/` / `%`
//! whose operands are non-negative *only because the parameter is* lowers
//! unsigned (`udiv` / `urem`, and the constant-power-of-two `lshr`).
//!
//! # Pipeline role
//!
//! Runs at the tail of the analyses schedule. Entry: a whole [`HirProgram`]
//! after [`super::range`] filled [`HirProgram::nonneg_values`] with every
//! non-negative call argument's proven interval, and after
//! [`super::address_taken`] filled [`HirProgram::address_taken`]. Exit:
//! additional `HirNodeId → Interval` entries unioned into `nonneg_values` for
//! the internal division operands of every stamped function — codegen's
//! `ops::arith` then reads them exactly as it reads an intraprocedural
//! non-negative operand (CONV-001: codegen re-derives nothing).
//!
//! # Soundness (paramount)
//!
//! The default is "parameter NOT seeded" → the signed lowering stays →
//! always correct. A wrongly-seeded parameter would let codegen pick `udiv` /
//! `lshr` on a value that is negative at run time — a silent miscompile — so a
//! seed is applied **only on proof**, never on the absence of evidence:
//!
//!   * The function is a plain **free** function (`kind == Free`), so its call
//!     arguments map 1:1 to its parameters with no implicit `self` to shift;
//!     it is non-native, not `main`, carries no `@link_name`, and is neither a
//!     generic template nor a carried / async body.
//!   * It is **not** [`HirProgram::address_taken`]. That set captures every
//!     reference other than a direct call (vtable slot, `spawn` thunk, async
//!     resume, function value), so its absence proves the only references are
//!     the direct `Call(Function)` sites this pass enumerates — no hidden
//!     caller can pass a negative through a fat pointer.
//!   * The whole compilation is a final binary carrying a `main` entry, and is
//!     not the stdlib blob. A final binary stamps LLVM-internal linkage on
//!     every non-`main` user function (`functions/declare.rs`), so no
//!     separately-compiled unit can call it; the stdlib blob keeps external
//!     linkage and is excluded outright.
//!
//! The seed is the **join of the callers' proven intervals**
//! (`nonneg_values` — a sound over-approximation of each argument's runtime
//! value) or a non-negative literal; a single site that is unproven, or passes
//! too few arguments, drops the whole parameter. Non-negativity is never
//! inferred from an argument's *shape*: `a * a` is not treated as non-negative
//! because it is a square (it wraps negative for large `a`) — its
//! non-negativity, when real, arrives through `range`'s interval on the
//! argument, which actually bounds `a`.
//!
//! # Fixpoint depth
//!
//! Seeding is repeated until a tour adds neither a non-negativity mark nor a
//! return summary, under a hard tour budget — both the convergence test and
//! the budget belong to [`axle_sema_kernel::dataflow::iterate_to_fixpoint`],
//! not to a loop written here. Each tour carries a proven fact one call **hop**
//! further, so the budget bounds call-chain depth rather than correctness.
//!
//! Repeating is monotone-safe — no seed is ever assumed optimistically, so a
//! recursive or mutually-recursive call whose argument no tour proved
//! non-negative simply leaves the parameter unseeded (correct, unoptimised),
//! and a later tour can only seed *more*, never invalidate an earlier seed.
//! That is also why an exhausted budget calls for no reaction: it means the
//! walk stopped one hop short of a further optimisation, never that a seed
//! already applied is in doubt.

use std::collections::HashMap;

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram,
    HirReturnBound, ParamId,
};
use axle_sema_kernel::dataflow::iterate_to_fixpoint;
use axle_sema_kernel::interval::Interval;

use crate::hir_analyses::enumerated_calls::EnumeratedCalls;
use crate::hir_analyses::{range, return_summary};

/// Seed the integer parameters of every fully-visible free function and merge
/// the resulting internal non-negativity marks into
/// [`HirProgram::nonneg_values`]. A no-op for a non-binary / stdlib-blob
/// compilation, or a program with no stampable parameter.
/// How many times the seeding is repeated. Each tour carries the fact one call
/// **hop** further, so this is a bound on call-chain depth, not on convergence:
/// the loop stops as soon as a tour adds nothing.
///
/// Eight is chosen against the shape that motivated raising it from one — a
/// helper reached through a few layers of orchestration
/// (`main → concoct → brew → stir` is three) — and against the cost, which is one
/// extra `range` interpretation of the *newly seeded* functions per tour and
/// nothing at all once the fixpoint is reached.
const MAX_SEED_TOURS: u32 = 8;

/// Seed parameters from their call sites, repeatedly.
///
/// # Why more than one tour
///
/// A seed is computed from the callers' proven intervals, so a parameter can only
/// be proven once its *caller's* parameter has been. One tour therefore reaches
/// exactly one hop from a proven argument: with
/// `main → concoct → brew → stir` threading a `keyspace`, only `concoct` was
/// seeded, and `brew` and `stir` kept a signed `%` with its divisor-zero and
/// `INT_MIN / -1` guards — for a value that never leaves `[0, 50_000]`.
///
/// Repeating is monotone-safe, which is what makes it a loop rather than a
/// redesign: a seed is applied **only on proof**, `nonneg_values` only ever
/// grows, and a later tour can therefore add seeds but never invalidate an
/// earlier one. Termination is by that growth (bounded by the node count), and
/// [`MAX_SEED_TOURS`] bounds the work rather than the correctness.
pub(crate) fn run(program: &mut HirProgram) {
    if program.is_stdlib_build || !is_final_binary(program) {
        return;
    }
    // The call graph does not change across tours, so the completeness answer is
    // computed once and re-read.
    let enumerated = EnumeratedCalls::build(program);
    // The convergence test and the tour budget both belong to the kernel: the
    // state is the pair of table sizes, and the fixpoint is a tour that adds
    // neither a mark nor a summary. Either one alone can unlock the other on the
    // next tour, which is why the state is a pair and not a single count.
    //
    // **A cap exhausted without convergence is sound and needs no reaction.**
    // Growth here is monotone — a seed is applied only on proof, and
    // `nonneg_values` only ever grows — so an unconverged run has simply stopped
    // one hop short: every seed it did apply is still proven, and the divisions
    // it did not reach keep their signed lowering and their guards. The flag
    // therefore reports lost optimisation, never lost correctness, and the run
    // does not branch on it.
    let init = state_of(program);
    iterate_to_fixpoint(init, MAX_SEED_TOURS, |_| {
        seed_one_tour(program, &enumerated);
        state_of(program)
    });
}

/// The convergence state of [`run`]: how many non-negativity marks and how many
/// return summaries the program carries. A tour that grows neither has nothing
/// left to derive from the facts it can see.
fn state_of(program: &HirProgram) -> (usize, usize) {
    (program.nonneg_values.len(), program.fn_return_bounds.len())
}

/// One seeding tour: compute every parameter seed from the current facts,
/// re-interpret the bodies that can consume one, and publish the return
/// summaries the next tour reads.
fn seed_one_tour(program: &mut HirProgram, enumerated: &EnumeratedCalls) {
    let seeds = compute_param_seeds(program, enumerated);
    let returns = program.fn_return_bounds.clone();
    if seeds.is_empty() && returns.is_empty() {
        // Nothing to seed and nothing to consume: leaving the state untouched
        // is what tells the engine this is the fixpoint.
        return;
    }
    // Compute the seeds fully (an immutable borrow) before touching bodies,
    // so the per-function re-interpretation can take `&mut` on each function
    // in turn. Node-ids are program-globally unique, so unioning the
    // per-function marks is a flat merge.
    let mut new_marks: HashMap<HirNodeId, Interval> = HashMap::new();
    for fid in bodies_to_reinterpret(program, &seeds, &returns) {
        // A function with no row is a function no parameter seed was proven
        // for — `bodies_to_reinterpret` also yields the callers of a summarised
        // callee, which need no seed of their own. The empty map is therefore
        // the fact, and it is the conservative fact either way: an
        // unseeded parameter reads as ⊤, the division keeps its signed
        // lowering and both its guards, and only the optimisation is lost.
        let param_seeds = seeds.get(&fid).cloned().unwrap_or_default();
        if let Some(f) = program.functions.get_mut(fid.0 as usize) {
            new_marks.extend(range::interpret_with_param_seeds(f, param_seeds, &returns).nonneg);
        }
    }
    program.nonneg_values.extend(new_marks);
    return_summary::publish(program);
}

/// Which bodies this tour re-interprets: the ones with a parameter seed, plus the
/// ones that **call** a summarised function.
///
/// The second half is the point, not an optimisation. A summary is consumed at the
/// call site, and the caller need not have a seed of its own — `main` never does
/// (its callers are outside the program, so it is excluded from seeding), and
/// `main` is where a driver loop threading `s = mix(s)` usually lives. Restricting
/// the walk to seeded functions left exactly that case out.
///
/// A body with neither is skipped: re-interpreting it would reproduce what the
/// intraprocedural `range` pass already recorded.
fn bodies_to_reinterpret(
    program: &HirProgram,
    seeds: &HashMap<FunctionId, HashMap<ParamId, Interval>>,
    returns: &HashMap<FunctionId, HirReturnBound>,
) -> Vec<FunctionId> {
    program
        .functions
        .iter()
        .filter(|f| seeds.contains_key(&f.id) || calls_a_summarised_fn(&f.body, returns))
        .map(|f| f.id)
        .collect()
}

/// `true` when `body` calls a function that carries a return summary.
fn calls_a_summarised_fn(
    body: &axle_hir::HirBlock,
    returns: &HashMap<FunctionId, HirReturnBound>,
) -> bool {
    struct W<'a> {
        returns: &'a HashMap<FunctionId, HirReturnBound>,
        found: bool,
    }
    impl HirVisit for W<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Call(c) = &expr.kind {
                if let HirCallTarget::Function(fid) = &c.target {
                    self.found |= self.returns.contains_key(fid);
                }
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut w = W {
        returns,
        found: false,
    };
    walk_hir_block(&mut w, body);
    w.found
}

/// `true` when this compilation produces a final binary — it carries a
/// non-native `main`. Only then does codegen stamp LLVM-internal linkage on
/// every other user function, which is what makes "all callers are the visible
/// direct calls" a sound premise (see the module soundness note).
fn is_final_binary(program: &HirProgram) -> bool {
    program
        .functions
        .iter()
        .any(|f| f.is_program_entry() && !f.is_native)
}

/// For each function whose callers are all enumerable, the seed interval of each
/// integer parameter proven non-negative at **every** call site. A parameter with
/// even one unproven site is absent; a function with no seeded parameter is
/// absent.
fn compute_param_seeds(
    program: &HirProgram,
    enumerated: &EnumeratedCalls,
) -> HashMap<FunctionId, HashMap<ParamId, Interval>> {
    let sites = collect_call_sites(program);
    let mut out: HashMap<FunctionId, HashMap<ParamId, Interval>> = HashMap::new();
    for f in &program.functions {
        if !is_stampable(enumerated, f) {
            continue;
        }
        let calls = match sites.get(&f.id) {
            Some(calls) if !calls.is_empty() => calls,
            // No visible direct call site: nothing to prove a parameter from,
            // and a function reached only by an unmodelled edge must not be
            // stamped. Skip.
            _ => continue,
        };
        let mut param_seeds: HashMap<ParamId, Interval> = HashMap::new();
        for (idx, p) in f.params.iter().enumerate() {
            if !p.ty.is_integer() {
                continue;
            }
            if let Some(iv) = joined_arg_interval(calls, idx) {
                param_seeds.insert(p.id, iv);
            }
        }
        if !param_seeds.is_empty() {
            out.insert(f.id, param_seeds);
        }
    }
    out
}

/// Whether `f`'s parameters may be seeded — the full visibility / shape gate
/// from the module soundness note.
fn is_stampable(calls: &EnumeratedCalls, f: &HirFunction) -> bool {
    // A method is stampable like a free function. What the seed needs is not the
    // callee's *shape* but the guarantee that every caller is one the collector
    // below saw, and that is what `EnumeratedCalls` answers — for a method it
    // additionally rules out an override and a trait slot, the two edges a search
    // for `(class, method)` cannot find. Without this a container's own grow
    // helper, the place where an allocation count or a probe bound actually
    // lives, was never seeded because it is spelled as a method.
    calls.complete(f.id)
}

/// The join of argument `idx`'s proven interval across every call in `calls`,
/// or `None` when any call leaves it unproven (absent argument, or an argument
/// `range` did not prove non-negative). The join of non-negative intervals is
/// non-negative, and carries a finite upper bound whenever every site does.
fn joined_arg_interval(calls: &[Vec<Option<Interval>>], idx: usize) -> Option<Interval> {
    let mut acc: Option<Interval> = None;
    for call in calls {
        let iv = (*call.get(idx)?)?;
        acc = Some(match acc {
            Some(a) => a.join(iv),
            None => iv,
        });
    }
    acc
}

/// Per direct-call target, one row per call site listing each positional
/// argument's proven non-negative interval (`None` when unproven).
///
/// Two target shapes are recorded, both because their arguments align 1:1 with
/// the callee's parameters: `Call(Function)` — the direct free-function edge — and
/// `Call(Method)`, where the receiver is `args[0]` exactly as `self` is
/// `params[0]`. Nothing else is: a trait-dispatched or indirect call names no
/// single callee, and a target reached that way is refused by the completeness
/// oracle anyway, so a missing row cannot turn into an unsound seed.
fn collect_call_sites(program: &HirProgram) -> HashMap<FunctionId, Vec<Vec<Option<Interval>>>> {
    let mut collector = SiteCollector {
        program,
        sites: HashMap::new(),
    };
    // The block walker descends into every statement expression, so a call
    // nested anywhere in a body is seen.
    // Lambdas live outside `functions` and carry call sites too — missing one
    // would call an incomplete set complete.
    for f in &program.functions {
        walk_hir_block(&mut collector, &f.body);
    }
    for l in &program.lambdas {
        walk_hir_block(&mut collector, &l.body);
    }
    collector.sites
}

struct SiteCollector<'a> {
    program: &'a HirProgram,
    sites: HashMap<FunctionId, Vec<Vec<Option<Interval>>>>,
}

impl SiteCollector<'_> {
    /// The single callee a target names, or `None` for a dispatch that names
    /// several (or none).
    fn direct_callee(&self, target: &HirCallTarget) -> Option<FunctionId> {
        match target {
            HirCallTarget::Function(fid) => Some(*fid),
            HirCallTarget::Method { class, method } => {
                self.program.resolve_method(*class, *method).map(|f| f.id)
            }
            _ => None,
        }
    }
}

impl HirVisit for SiteCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            if let Some(fid) = self.direct_callee(&call.target) {
                let facts: Vec<Option<Interval>> = call
                    .args
                    .iter()
                    .map(|a| arg_nonneg_interval(self.program, a))
                    .collect();
                self.sites.entry(fid).or_default().push(facts);
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// The proven non-negative interval of a call argument: its `range`-recorded
/// interval when present, or the singleton of a non-negative integer literal.
/// `None` when unproven — the argument's value could be negative, so the
/// parameter it feeds must not be seeded from this site.
///
/// A recorded entry is a bound the single reader (`hir_analyses::nonneg_facts`)
/// accepted where `range::carry` deposited it, so it denotes values that can
/// exist: the join below cannot be handed a contradiction to widen a parameter
/// seed from.
fn arg_nonneg_interval(program: &HirProgram, arg: &HirExpr) -> Option<Interval> {
    if let Some(iv) = program.nonneg_values.get(&arg.id) {
        return Some(*iv);
    }
    if let HirExprKind::IntLiteral(n) = &arg.kind {
        if *n >= 0 {
            return Some(Interval::constant(*n));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use crate::tests::analyze_code;
    use axle_hir::ArithOp;

    use super::*;
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirCallExpr, HirExpr, HirExprKind, HirFunction, HirNodeId, HirParameter,
        HirProgram, HirStmt, HirStmtKind, HirType,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// A free function `name` with one `i64` parameter and an empty body.
    fn free_fn_one_i64_param(id: u32, name: &str) -> HirFunction {
        HirFunction {
            id: FunctionId::new(id),
            name: name.into(),
            params: vec![HirParameter::new(
                ParamId::new(0),
                "n".into(),
                HirType::I64,
                OwnershipKind::Borrowed,
                sp(),
            )],
            return_type: HirType::I64,
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// A `main` that calls `callee(arg)` once, where `arg` is `arg_id`-noded.
    fn main_calling(callee: u32, arg: HirExpr) -> HirFunction {
        let call = HirExpr::new(
            HirNodeId::new(500),
            sp(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(callee)),
                args: vec![arg],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        HirFunction {
            id: FunctionId::new(0),
            name: "main".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        }
    }

    fn int_lit(id: u32, n: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            sp(),
            HirType::I64,
            HirExprKind::IntLiteral(n),
        )
    }

    /// A single non-negative-literal call site seeds the parameter with the
    /// literal's singleton interval.
    #[test]
    fn test_compute_param_seeds_nonneg_literal_site_seeds_the_param() {
        let mut p = HirProgram::new();
        p.push_function(main_calling(1, int_lit(600, 42)));
        p.push_function(free_fn_one_i64_param(1, "helper"));
        let seeds = compute_param_seeds(&p, &EnumeratedCalls::build(&p));
        let helper = seeds
            .get(&FunctionId::new(1))
            .expect("helper's param must be seeded from its one non-negative site");
        assert_eq!(
            helper.get(&ParamId::new(0)).copied(),
            Some(Interval::constant(42))
        );
    }

    /// A negative-literal site leaves the parameter unseeded — the soundness
    /// floor a wrong `udiv` would violate.
    #[test]
    fn test_compute_param_seeds_negative_literal_site_leaves_param_unseeded() {
        let mut p = HirProgram::new();
        p.push_function(main_calling(1, int_lit(600, -7)));
        p.push_function(free_fn_one_i64_param(1, "helper"));
        let seeds = compute_param_seeds(&p, &EnumeratedCalls::build(&p));
        assert!(
            !seeds.contains_key(&FunctionId::new(1)),
            "a negative argument must not seed the parameter"
        );
    }

    /// An address-taken function is never seeded, even when its one visible
    /// direct call passes a non-negative argument — an invisible indirect
    /// caller could pass a negative.
    #[test]
    fn test_compute_param_seeds_address_taken_function_is_not_seeded() {
        let mut p = HirProgram::new();
        p.push_function(main_calling(1, int_lit(600, 42)));
        p.push_function(free_fn_one_i64_param(1, "helper"));
        p.address_taken.insert(FunctionId::new(1));
        let seeds = compute_param_seeds(&p, &EnumeratedCalls::build(&p));
        assert!(
            !seeds.contains_key(&FunctionId::new(1)),
            "an address-taken function must not be seeded"
        );
    }

    /// A function with no visible call site is not seeded — nothing proves its
    /// parameter, and it may be an entry reached by an unmodelled edge.
    #[test]
    fn test_compute_param_seeds_uncalled_function_is_not_seeded() {
        let mut p = HirProgram::new();
        // main calls nobody (arg-less body via a bare literal statement).
        p.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "main".into(),
            return_type: HirType::I32,
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        });
        p.push_function(free_fn_one_i64_param(1, "helper"));
        let seeds = compute_param_seeds(&p, &EnumeratedCalls::build(&p));
        assert!(!seeds.contains_key(&FunctionId::new(1)));
    }

    /// Two sites join to the covering interval — the parameter's seed is the
    /// hull of both proven arguments.
    #[test]
    fn test_compute_param_seeds_two_sites_join_the_intervals() {
        let mut p = HirProgram::new();
        // Two calls to helper: one passing 10, one passing 40.
        let call_a = HirExpr::new(
            HirNodeId::new(500),
            sp(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![int_lit(600, 10)],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let call_b = HirExpr::new(
            HirNodeId::new(501),
            sp(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![int_lit(601, 40)],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        p.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "main".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![
                    HirStmt::new(HirStmtKind::Expression(call_a), sp()),
                    HirStmt::new(HirStmtKind::Expression(call_b), sp()),
                ],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });
        p.push_function(free_fn_one_i64_param(1, "helper"));
        let seeds = compute_param_seeds(&p, &EnumeratedCalls::build(&p));
        assert_eq!(
            seeds
                .get(&FunctionId::new(1))
                .and_then(|m| m.get(&ParamId::new(0)))
                .copied(),
            Some(Interval::range(10, 40))
        );
    }

    /// **The guard on the tour loop.** A fact must travel more than one call
    /// hop: `main → concoct → brew → stir` threads a proven-non-negative value
    /// down three levels, and only the deepest `%` says whether the loop ran
    /// more than once. With a single tour `stir`'s divisor operands stay
    /// unproven and it keeps a signed `srem` with both its guards.
    ///
    /// Reddens on a budget of one, on a convergence test that stops before the
    /// facts stop growing, and on a `state_of` that cannot see a tour's growth.
    #[test]
    fn test_run_carries_a_proven_argument_three_call_hops_deep() {
        const SRC: &str = r#"
fn stir(v : i64) : i64 {
    return v % 7;
}

fn brew(v : i64) : i64 {
    return stir(v / 3);
}

fn concoct(v : i64) : i64 {
    return brew(v);
}

fn main() : void {
    Console::println(concoct(50));
}
"#;
        let program = analyze_code(SRC).expect("the chain must lower cleanly");
        // `stir` is trivial, so `inline_trivial` folds it into `brew`: the `%`
        // that reaches codegen is the one in `brew`'s body, two hops from the
        // literal `main` passes. Its dividend is `brew`'s parameter, which no
        // intraprocedural reading bounds — only a second seeding tour does.
        let brew = program
            .functions
            .iter()
            .find(|f| f.name == "brew" || f.name.ends_with("brew"))
            .expect("`brew` must be lowered");
        let modulo = find_mod(&brew.body).expect("`brew`'s body carries the folded `%`");
        assert!(
            program.nonneg_values.contains_key(&modulo),
            "the seed must travel past the first call hop to reach `brew`"
        );
    }

    /// The `HirNodeId` of the first `Mod` dividend in `body`, or `None`.
    #[cfg(test)]
    fn find_mod(body: &axle_hir::HirBlock) -> Option<HirNodeId> {
        struct W(Option<HirNodeId>);
        impl HirVisit for W {
            fn visit_expr(&mut self, e: &HirExpr) {
                if self.0.is_none() {
                    if let HirExprKind::ArithBinary(b) = &e.kind {
                        if matches!(b.op, ArithOp::Mod) {
                            self.0 = Some(b.lhs.id);
                        }
                    }
                }
                walk_hir_expr(self, e);
            }
        }
        let mut w = W(None);
        walk_hir_block(&mut w, body);
        w.0
    }

    /// A library compilation (no `main`) seeds nothing — external callers are
    /// invisible, so `run` bails before computing seeds.
    #[test]
    fn test_run_library_without_main_seeds_nothing() {
        let mut p = HirProgram::new();
        p.push_function(free_fn_one_i64_param(0, "helper"));
        run(&mut p);
        assert!(p.nonneg_values.is_empty());
    }
}
