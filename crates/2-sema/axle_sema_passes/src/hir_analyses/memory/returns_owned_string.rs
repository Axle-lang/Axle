//! Per-function "returns an owned string" analysis.
//!
//! Stamps [`axle_hir::program::HirFunction::returns_owned_string`] on every
//! `String`-returning user function whose result is a freshly-allocated
//! buffer the caller may safely free.
//!
//! A function qualifies when **every** `return` (and the body tail) yields an
//! *owning producer*:
//!
//!   * a `StringConcat` (the concat runtime always allocates fresh),
//!   * a `Call` to a native `String` shim (malloc-backed result), awaited or not,
//!   * a `Call` to another function already proven `returns_owned_string`,
//!     awaited or not,
//!   * an `await` of a handle whose every launch is such a call,
//!   * a `StringLiteral` (rodata — freeing it no-ops, so it is safe for the
//!     caller to "free"),
//!   * a read of a local that *holds owned* — its initialiser is an owning
//!     producer and it is never reassigned, or it is an accumulator
//!     ([`super::string_accumulator`]) every store of which is one,
//!   * a never-written `own : string` parameter — the caller transferred its
//!     buffer into the callee, so the value handed back is that buffer coming
//!     home and the caller may release it.
//!
//! Any other return shape (a parameter read, a field, a reassigned or
//! borrowed local) leaves the function NOT owning, so a caller never frees
//! a value it does not own.
//!
//! An accumulator is the one reassigned local admitted, by the same predicate
//! `drop_insertion` takes it over by: that pass releases each value a store
//! supersedes and skips the returned one, which the caller then owns. The
//! result feeds [`super::ffi_string_ownership`] (which flags `let s = f(...)`)
//! and `materialize_temps` (which hoists such a call out of a concat).
//!
//! Computed as a monotone call-graph fixpoint (the owning set only grows),
//! so mutual recursion that cannot be proven owning stays `false`. Runs on
//! the pre-`materialize_temps` HIR — materialising temps only *adds* `let`
//! bindings and never changes which return paths are owning producers.

use std::collections::HashSet;

use axle_common::OwnershipKind;
use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, StorageOrigin};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::strings::{self, ProvenStrings};
use axle_sema_kernel::dataflow;

use super::launch_result::{AwaitedValues, CalleeVerdicts, ResultProofs};
use super::string_accumulator::{accumulator_locals, call_only_reads, StringCallees};

pub(crate) fn compute(program: &mut HirProgram) {
    // Attestation is coupled to the work: the bit is flipped here, in the
    // pass that does it, so the two cannot drift — set before the early
    // return so an empty-candidate module still records the pass as run.
    program.mark_analysis_ran(|ran| &mut ran.returns_owned_string);

    // Native shims that return a malloc-backed `AxleString` — the one
    // shared build (see `OwnedStringProducers`).
    let native_string_fns = strings::native_string_fns(program);

    // Only user functions that return `String` can transfer ownership.
    let candidates: Vec<u32> = program
        .functions
        .iter()
        .filter(|f| !f.is_native && matches!(f.return_type, HirType::String))
        .map(|f| f.id.0)
        .collect();
    if candidates.is_empty() {
        return;
    }

    // Shared resolver so the owning-producer predicate resolves a
    // static-method callee the same way `ffi_string_ownership` does.
    let facts = OwnershipFacts::build(program);

    // The bodiless callees an accumulator may be handed to and stay its own.
    let native_fns: HashSet<u32> = program
        .functions
        .iter()
        .filter(|f| f.is_native)
        .map(|f| f.id.0)
        .collect();

    // A `string` is judged by the strings proven here, so no sole-owner verdict
    // is read.
    let verdicts = CalleeVerdicts::new(program, HashSet::new());

    // Monotone fixpoint: a function joins `owning` once every return path is
    // an owning producer under the current set. The iterate-until-stable
    // loop is the kernel's; the transfer ([`OwningValues`], monotone in
    // `owning`) is the policy.
    let owning = dataflow::grow_fixpoint(&candidates, |id, owning| {
        let f = &program.functions[id as usize];
        // The kernel hands back bare `u32` ids with no bounds context, so
        // this indexing relies on `FunctionId.0 == functions vec index`.
        // Fail loud in debug if that ever diverges rather than silently
        // classifying the wrong function.
        debug_assert_eq!(
            f.id.0, id,
            "returns_owned_string indexes functions by FunctionId.0; index/id diverged"
        );
        let callees = Callees {
            strings: ProvenStrings {
                native: &native_string_fns,
                owned_returning: owning,
            },
            verdicts: &verdicts,
            facts: &facts,
            native_fns: &native_fns,
        };
        let owning = OwningValues::of(f, callees);
        f.returns_every(|value| owning.produces(value))
    });

    for f in program.functions.iter_mut() {
        f.set_returns_owned_string(owning.contains(&f.id.0));
    }
}

/// What one round of the fixpoint knows about callees (CONV-014).
#[derive(Clone, Copy)]
struct Callees<'a> {
    /// The native shims and the functions proven owning so far.
    strings: ProvenStrings<'a>,
    /// What a launch's proof reads about a callee besides its `string`.
    verdicts: &'a CalleeVerdicts,
    /// Call resolution.
    facts: &'a OwnershipFacts,
    /// The functions with no body here.
    native_fns: &'a HashSet<u32>,
}

impl StringCallees for Callees<'_> {
    fn mints(&self, target: &HirCallTarget) -> bool {
        self.strings.call_returns_owned(target, self.facts)
    }

    fn only_reads(&self, target: &HirCallTarget, index: usize) -> bool {
        call_only_reads(self.facts, self.native_fns, target, index)
    }
}

/// The values of one function that are a fresh owned `string`, under what the
/// round knows of its callees.
struct OwningValues<'a> {
    callees: Callees<'a>,
    /// The handles of the function whose launch hands its value over.
    awaited: AwaitedValues<'a>,
    /// The `own : string` parameters the function never writes: returning one
    /// hands the caller's own buffer back, so the result is the caller's to
    /// release.
    ///
    /// A written parameter is excluded: what it holds at the return may be a
    /// borrowed field or an alias, and a caller freeing that would release
    /// storage it does not own.
    handed_back: HashSet<ParamId>,
    /// The locals whose read is such a value: those a declaration fills with one
    /// and nothing writes again, and the accumulators, every store of which is
    /// one.
    held: HashSet<LocalId>,
}

impl<'a> OwningValues<'a> {
    fn of(f: &HirFunction, callees: Callees<'a>) -> Self {
        let writes = f.body.binding_writes();
        let proofs = ResultProofs {
            ownership: callees.facts,
            strings: callees.strings,
            callees: callees.verdicts,
        };
        let mut held = HeldStrings {
            rewritten: writes.locals,
            values: Self {
                callees,
                awaited: AwaitedValues::of(f, proofs),
                handed_back: f
                    .params
                    .iter()
                    .filter(|p| p.ownership == OwnershipKind::Owned)
                    .filter(|p| matches!(p.ty, HirType::String) && !writes.params.contains(&p.id))
                    .map(|p| p.id)
                    .collect(),
                held: accumulator_locals(f, &callees),
            },
        };
        walk_hir_block(&mut held, &f.body);
        held.values
    }

    /// `true` when `value` produces, or forwards, a freshly-owned buffer.
    fn produces(&self, value: &HirExpr) -> bool {
        match value.storage_origin() {
            // A literal is static storage: releasing it does nothing.
            StorageOrigin::StringConcat | StorageOrigin::StringLiteral => true,
            StorageOrigin::Call(call) => self.callees.mints(&call.target),
            StorageOrigin::Awaited => self.awaited.awaited_owned(value),
            StorageOrigin::LocalRead(local) => self.held.contains(&local),
            StorageOrigin::ParamRead(param) => self.handed_back.contains(&param),
            _ => false,
        }
    }
}

/// The forward pass that fills [`OwningValues::held`]. Source order is
/// declaration order, so an initialiser reads locals already judged.
struct HeldStrings<'a> {
    values: OwningValues<'a>,
    /// Locals written after their declaration, in any form.
    rewritten: HashSet<LocalId>,
}

impl HeldStrings<'_> {
    fn binds_an_owned_string(&self, decl: &HirVariableDecl) -> bool {
        matches!(decl.ty, HirType::String)
            && !self.rewritten.contains(&decl.local)
            && decl
                .init
                .as_ref()
                .is_some_and(|init| self.values.produces(init))
    }
}

impl HirVisit for HeldStrings<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if self.binds_an_owned_string(decl) {
                self.values.held.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, StringId};

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
    use axle_hir::program::HirProgram;
    use axle_hir::stmt::HirBlock;

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }
    fn s(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), HirType::String, kind)
    }
    fn lit() -> HirExpr {
        s(HirExprKind::StringLiteral(StringId::new(0)))
    }
    fn concat(a: HirExpr, b: HirExpr) -> HirExpr {
        s(HirExprKind::StringConcat { parts: vec![a, b] })
    }
    fn call(fid: u32) -> HirExpr {
        s(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(fid)),
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        }))
    }
    fn local(id: u32) -> HirExpr {
        s(HirExprKind::Local(LocalId::new(id)))
    }
    fn ret(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Return(Some(e)), sp())
    }
    fn decl(id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("t{id}"),
                ty: HirType::String,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }
    fn user_fn(stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            return_type: HirType::String,
            body: HirBlock::new(stmts, sp()),
            ..Default::default()
        }
    }

    /// Concat / held-local / owned-call returns are owning; a bare param
    /// (or borrowed) return and a call to a non-owning fn are not. The
    /// call-graph dependency is resolved by the fixpoint.
    #[test]
    fn test_returns_owned_classifies_producers_and_propagates() {
        let mut p = HirProgram::new();
        p.push_function(user_fn(vec![ret(concat(lit(), lit()))])); // 0: concat → owned
        p.push_function(user_fn(vec![ret(local(0))])); // 1: bare local (param) → NOT owned
        p.push_function(user_fn(vec![decl(0, concat(lit(), lit())), ret(local(0))])); // 2: held local → owned
        p.push_function(user_fn(vec![ret(call(0))])); // 3: forwards an owned call → owned
        p.push_function(user_fn(vec![ret(call(1))])); // 4: forwards a non-owning call → NOT owned

        compute(&mut p);

        let owned: Vec<bool> = p.functions.iter().map(|f| f.returns_owned_string).collect();
        assert_eq!(owned, vec![true, false, true, true, false]);
    }

    /// A function with a mixed return set (one owning, one borrowed) is NOT
    /// owning — the caller must not free a value it might not own.
    #[test]
    fn test_mixed_returns_are_not_owned() {
        let mut p = HirProgram::new();
        p.push_function(user_fn(vec![ret(concat(lit(), lit())), ret(local(0))]));
        compute(&mut p);
        assert!(!p.functions[0].returns_owned_string);
    }

    /// `returns_owned_string` of the function named `name` in `source`.
    fn owns_its_result(source: &str, name: &str) -> bool {
        crate::tests::analyze_code_uninlined(source)
            .functions
            .iter()
            .find(|f| f.name == name)
            .expect("the fixture declares the function")
            .returns_owned_string
    }

    /// A launched task's text belongs to whoever awaits it, whether the launch
    /// is written at the `await` or kept in a local first.
    #[test]
    fn test_returns_owned_string_awaited_launch_is_owned() {
        const LAUNCHES: [&str; 3] = [
            "return await spawn text(n);",
            "let h : Future<string> = spawn text(n);
             return await h;",
            "let h : Future<string> = spawn text(n);
             let s : string = await h;
             return s;",
        ];
        for body in LAUNCHES {
            let source = format!(
                "fn text(n : i32) : string {{ return \"v\" + n.toString(); }}
                 fn relay(n : i32) : string {{ {body} }}
                 fn main() : i32 {{ return relay(3).length; }}"
            );
            assert!(owns_its_result(&source, "relay"), "{body}");
        }
    }

    /// A task that hands back the text it was lent minted nothing.
    #[test]
    fn test_returns_owned_string_awaited_argument_is_not_owned() {
        assert!(!owns_its_result(
            "fn same(s : string) : string { return s; }
             fn relay(s : string) : string { return await spawn same(s); }
             fn main() : i32 { return relay(\"a\").length; }",
            "relay",
        ));
    }

    /// A returned accumulator holds a buffer of its own at every store, so the
    /// caller owns what the function hands back. Read as an ordinary
    /// reassigned local, it proved nothing and the caller leaked one buffer
    /// per call.
    #[test]
    fn test_returns_owned_string_returned_accumulator_is_owned() {
        assert!(owns_its_result(
            "fn grow(n : i32) : string {
    var s : string = \"x\";
    for (i of 0..n) { s = s + \"y\"; }
    return s;
}
fn main() : i32 {
    var t : string = grow(3);
    return t.length - 4;
}
",
            "grow",
        ));
    }

    /// A second name on the accumulator is a read that does not copy, so the
    /// local is not one: its stores may release a buffer the second name
    /// still holds, and nothing proves what the function hands back.
    #[test]
    fn test_returns_owned_string_renamed_accumulator_is_not_owned() {
        assert!(!owns_its_result(
            "fn renamed(n : i32) : string {
    var s : string = \"x\";
    for (i of 0..n) { s = s + \"y\"; }
    var t : string = s;
    return t;
}
fn main() : i32 {
    let r : string = renamed(3);
    return r.length - 4;
}
",
            "renamed",
        ));
    }

    /// An `own : string` parameter handed straight back is the caller's own
    /// buffer coming home: the caller transferred it in, so it owns the result
    /// and releases it. Without the fact the caller became nobody's owner and
    /// every forwarded buffer leaked.
    #[test]
    fn test_returns_owned_string_own_parameter_handed_back_is_owned() {
        assert!(owns_its_result(
            "fn echo(own s : string) : string {
    return s;
}
fn main() : i32 {
    let t : string = echo(\"x\" + \"y\");
    return t.length - 2;
}
",
            "echo",
        ));
    }

    /// A **borrowed** parameter handed back is not owned: the caller still
    /// holds the buffer, and freeing the result would free it twice.
    #[test]
    fn test_returns_owned_string_borrowed_parameter_handed_back_is_not_owned() {
        assert!(!owns_its_result(
            "fn peek(s : string) : string {
    return s;
}
fn main() : i32 {
    let t : string = \"x\" + \"y\";
    return peek(t).length - 2;
}
",
            "peek",
        ));
    }

    /// A written `own` parameter is not trusted: what it holds at the return is
    /// no longer provably the incoming buffer, and a caller freeing it could
    /// release storage it does not own.
    #[test]
    fn test_returns_owned_string_written_own_parameter_is_not_owned() {
        assert!(!owns_its_result(
            "fn shout(own s : string) : string {
    var curS = s;
    curS = curS + \"!\";
    return curS;
}
fn main() : i32 {
    let t : string = shout(\"x\" + \"y\");
    return t.length - 3;
}
",
            "shout",
        ));
    }

    /// A local initialised by a concat, then reassigned to a borrowed parameter,
    /// holds the caller's buffer at the return. It is not an accumulator (its
    /// store is a borrow), so only the reassignment check keeps it out of the
    /// owning set.
    #[test]
    fn test_returns_owned_reassigned_concat_local_holding_a_borrow_is_not_owned() {
        assert!(!owns_its_result(
            "fn pick(s : string) : string {
    var t : string = \"a\" + \"b\";
    t = s;
    return t;
}
fn main() : i32 {
    let r : string = pick(\"x\" + \"y\");
    return r.length - 2;
}
",
            "pick",
        ));
    }

    /// A local aliasing a **borrowed** parameter is not owned: the caller still
    /// holds that buffer, and a `let` of it is no transfer. A producer rule that
    /// accepted every parameter read would mark this owned.
    #[test]
    fn test_returns_owned_string_local_aliasing_a_borrowed_parameter_is_not_owned() {
        assert!(!owns_its_result(
            "fn alias(s : string) : string {
    let t : string = s;
    return t;
}
fn main() : i32 {
    let r : string = alias(\"x\" + \"y\");
    return r.length - 2;
}
",
            "alias",
        ));
    }

    /// Two functions that only return each other's result never reach a proof:
    /// the fixpoint starts from "not owning" and grows, so the cycle stays out.
    /// A greatest-fixpoint reading would mark both owned.
    #[test]
    fn test_returns_owned_mutually_recursive_callers_are_not_owned() {
        let src = "fn ping(n : i32) : string {
    return pong(n);
}
fn pong(n : i32) : string {
    return ping(n);
}
fn main() : i32 {
    let r : string = ping(1);
    return r.length;
}
";
        assert!(!owns_its_result(src, "ping"));
        assert!(!owns_its_result(src, "pong"));
    }

    /// A string literal is rodata, which the caller may "free" as a no-op, so a
    /// function returning one is owning. Without the literal arm it is not.
    #[test]
    fn test_returns_owned_string_literal_return_is_owned() {
        assert!(owns_its_result(
            "fn greeting() : string {
    return \"hi\";
}
fn main() : i32 {
    let r : string = greeting();
    return r.length - 2;
}
",
            "greeting",
        ));
    }
}
