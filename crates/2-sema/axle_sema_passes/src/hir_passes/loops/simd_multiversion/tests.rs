//! The copy and the switch, on programs the front end lowered: a function is
//! copied only when it gains, the switch can enter it and no call crosses two
//! levels with a vector they pass differently; the copy is stamped for its
//! level and held to the original's answer, and a copy calls copies. A function
//! holding a 512-bit vector also gets an `x86-64-v4` copy, tested first.

use axle_common::abi::fn_name;
use axle_common::limits;
use axle_common::target::features as target_features;
use axle_common::target::Arch;
use axle_common::SimdCapabilities;
use axle_hir_core::ids::{BuiltinId, FunctionId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::tables::builtins;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{FpMode, HirFunctionKind, InlineHint, InlineRequest};

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram, TargetTier};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::place::counts::{BufferCount, BufferCounts};
use axle_sema_kernel::pass::Changed;

use super::copyable::{Candidate, Uncopyable};
use super::run;
use crate::hir_passes::loops::auto_vectorize::{self, LaneKind};
use crate::hir_passes::transform::Transform;
use crate::tests::{analyze_code, analyze_code_without_transforms};

/// The capabilities of a default x86-64 build: the portable level, with a v3
/// copy to switch to.
pub(super) fn portable_x86() -> SimdCapabilities {
    SimdCapabilities::from_target(Arch::X86_64, Some("x86-64-v2"), None)
}

pub(super) fn analysed(src: &str) -> HirProgram {
    analyze_code(src).expect("the fixture compiles")
}

pub(super) fn function<'a>(program: &'a HirProgram, name: &str) -> Option<&'a HirFunction> {
    program.functions.iter().find(|f| f.name == name)
}

/// The suffix a copy's name carries (`naming::x86_v3_copy`).
const COPY_SUFFIX: &str = "$v3";

/// The suffix the `x86-64-v4` copy's name carries (`naming::x86_v4_copy`).
const V4_COPY_SUFFIX: &str = "$v4";

pub(super) fn copy_name(name: &str) -> String {
    format!("{name}{COPY_SUFFIX}")
}

pub(super) fn v4_copy_name(name: &str) -> String {
    format!("{name}{V4_COPY_SUFFIX}")
}

/// The builtin `condition` calls, if it is a call to one.
fn switch_builtin(condition: &HirExpr) -> Option<BuiltinId> {
    let HirExprKind::Call(call) = &condition.kind else {
        return None;
    };
    match call.target {
        HirCallTarget::Builtin(id) => Some(id),
        _ => None,
    }
}

/// The builtins the `if` statements opening `f` call, in order: the switches.
fn leading_switches(f: &HirFunction) -> Vec<BuiltinId> {
    f.body
        .stmts
        .iter()
        .map_while(|stmt| {
            let HirStmtKind::If(branch) = &stmt.kind else {
                return None;
            };
            switch_builtin(&branch.condition)
        })
        .collect()
}

/// The functions `f` calls directly.
fn callees(f: &HirFunction) -> Vec<FunctionId> {
    struct Calls {
        found: Vec<FunctionId>,
    }
    impl HirVisit for Calls {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Call(call) = &expr.kind {
                if let HirCallTarget::Function(callee) = call.target {
                    self.found.push(callee);
                }
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut calls = Calls { found: Vec::new() };
    calls.visit_block(&f.body);
    calls.found
}

/// A 256-bit loop over buffers: the signature carries addresses and a scalar,
/// the wide work is inside.
pub(super) const WIDE: &str = "
fn scale(src : f32[], mut dst : f32[], k : f32) : void {
    let factor : f32x8 = f32x8.splat(k);
    for (i of 0..2) {
        let at : i32 = i * 8;
        (f32x8.load(src, at) * factor).store(dst, at);
    }
}

fn main() : i32 {
    let src : f32[] = new f32[16];
    var dst : f32[] = new f32[16];
    scale(src, mut dst, 3.0);
    if (dst[0] == 0.0) { return 0; }
    return 1;
}
";

/// A 256-bit body runs as two halves at the portable level and as one register
/// at v3: it is copied, the copy is stamped, and the original opens on the
/// switch into it.
#[test]
fn test_simd_multiversion_wide_function_gets_a_stamped_copy_and_a_switch() {
    let mut program = analysed(WIDE);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);

    let copy = function(&program, &copy_name("scale")).expect("the copy exists");
    assert_eq!(program.target_tier(copy.id), TargetTier::X86V3);
    let copy_id = copy.id;

    let original = function(&program, "scale").expect("the original stays");
    assert_eq!(program.target_tier(original.id), TargetTier::Build);
    let first = original
        .body
        .stmts
        .first()
        .expect("the original opens on the switch");
    assert!(matches!(first.kind, HirStmtKind::If(_)), "{:?}", first.kind);
    assert_eq!(callees(original).first(), Some(&copy_id));
    assert!(program.uses_simd);
}

/// The entry's hot loop is the program's: it is copied like any function. The
/// original keeps the entry role (its prologue runs before the switch, its
/// exit returns the copy's answer), and the copy is an ordinary function.
#[test]
fn test_simd_multiversion_program_entry_is_copied_and_stays_the_entry() {
    let src = "
fn main() : i32 {
    var total : f32 = 0.0;
    for (i of 0..2) {
        let v : f32x8 = f32x8.splat(2.0);
        total += v.sum();
    }
    if (total == 32.0) { return 0; }
    return 1;
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    let copy = function(&program, &copy_name("main")).expect("main is copied");
    assert!(!copy.is_program_entry());
    let entries = program
        .functions
        .iter()
        .filter(|f| f.is_program_entry())
        .count();
    assert_eq!(entries, 1, "the copy must not become a second entry");
}

/// A build already at v3, and one whose features name AVX2 and FMA, have
/// nothing to switch to: the program is left as it was.
#[test]
fn test_simd_multiversion_build_without_an_upgrade_is_untouched() {
    for caps in [
        SimdCapabilities::baseline(),
        SimdCapabilities::from_target(Arch::X86_64, Some(target_features::X86_V3_CPU), None),
        SimdCapabilities::from_target(Arch::X86_64, Some("x86-64-v2"), Some("+avx2,+fma")),
        SimdCapabilities::from_target(Arch::Aarch64, None, None),
    ] {
        let mut program = analysed(WIDE);
        let before = program.functions.len();
        assert_eq!(run(&mut program, caps), Changed::No, "{caps:?}");
        assert_eq!(program.functions.len(), before, "{caps:?}");
    }
}

/// A 128-bit body with no `fma` compiles to the same instructions at both
/// levels: copying it would only grow the binary.
#[test]
fn test_simd_multiversion_narrow_body_without_fma_is_not_copied() {
    let src = "
fn twice(a : f32x4) : f32x4 {
    return a + a;
}

fn main() : i32 {
    let v : f32x4 = twice(f32x4.splat(1.0));
    if (v.sum() == 8.0) { return 0; }
    return 1;
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::No);
    assert!(function(&program, &copy_name("twice")).is_none());
}

/// A by-address parameter's slot holds the caller's address, and the switch
/// would forward a bare parameter: no pass lends the synthesized call, so the
/// function is not copied even when its body gains.
#[test]
fn test_simd_multiversion_mut_struct_param_blocks_the_copy() {
    let src = "
struct Pair {
    pub a : f64;
    pub b : f64;
}

fn widen(mut p : Pair) : Pair {
    let v : f64x4 = f64x4.splat(1.0);
    p.a = p.a + v.sum();
    return p;
}

fn main() : i32 {
    var p = Pair { a: 0.0, b: 0.0 };
    let q = widen(mut p);
    if (q.a == 0.0) { return 0; }
    return 1;
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::No);
    assert!(function(&program, &copy_name("widen")).is_none());
}

/// An exact `fma` is a kernel call at the portable level and one instruction
/// at v3, so even a 128-bit body that holds one gains; a 128-bit vector is
/// passed the same way at both levels, so the signature may carry it.
#[test]
fn test_simd_multiversion_narrow_fma_body_is_copied() {
    let src = "
fn madd(a : f32x4, b : f32x4, c : f32x4) : f32x4 {
    return a.fma(b, c);
}

fn main() : i32 {
    let one : f32x4 = f32x4.splat(1.0);
    let v : f32x4 = madd(one, one, one);
    if (v.sum() == 8.0) { return 0; }
    return 1;
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    assert!(function(&program, &copy_name("madd")).is_some());
}

/// A 256-bit vector is one register to a v3 body and two to a build-level one.
/// A function that takes or returns one gets an inner copy: no switch opens
/// its original, and only other copies call it, so every call that carries
/// the vector stays at one level.
#[test]
fn test_simd_multiversion_wide_signature_gets_an_inner_copy_without_a_switch() {
    let src = "
fn takes(a : f32x8) : f32 {
    let squared : f32x8 = a * a;
    return squared.sum();
}

fn gives(k : f32) : f32x8 {
    let v : f32x8 = f32x8.splat(k);
    return v * v;
}

fn drive(k : f32) : f32 {
    var total : f32 = 0.0;
    for (i of 0..4) {
        total += takes(gives(k));
    }
    return total;
}

fn main() : i32 {
    if (drive(1.0) == 32.0) { return 0; }
    return 1;
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    for name in ["takes", "gives"] {
        let original = function(&program, name).expect("the original stays");
        let opens_on_a_switch = original
            .body
            .stmts
            .first()
            .is_some_and(|s| matches!(s.kind, HirStmtKind::If(_)));
        assert!(!opens_on_a_switch, "{name} must not be entered by a switch");
        assert!(function(&program, &copy_name(name)).is_some(), "{name}");
    }
    let inner_copies: Vec<FunctionId> = ["takes", "gives"]
        .iter()
        .filter_map(|name| function(&program, &copy_name(name)))
        .map(|f| f.id)
        .collect();
    let drive_copy = function(&program, &copy_name("drive")).expect("drive is an entry");
    let called = callees(drive_copy);
    assert!(
        inner_copies.iter().all(|id| called.contains(id)),
        "the entry copy calls the inner copies: {called:?}"
    );
    let drive = function(&program, "drive").expect("the original stays");
    let original_calls = callees(drive);
    assert!(
        !inner_copies.iter().any(|id| original_calls.contains(id)),
        "the build-level body keeps calling the build-level callees: {original_calls:?}"
    );
}

/// A body no copy can stand for (one that may throw) runs at the build's level,
/// so a wide vector handed to it from a copy would cross the two conventions:
/// the caller, which catches and so could be copied itself, is left uncopied.
#[test]
fn test_simd_multiversion_wide_call_into_an_uncopyable_body_blocks_the_copy() {
    let src = "
exception Bad {
    constructor(message : string) {
        super(message);
    }
}

fn reduce(a : f32x8, k : i32) : f32 ! Bad {
    if (k < 0) { throw Bad(\"negative\"); }
    let squared : f32x8 = a * a;
    return squared.sum();
}

fn drive(src : f32[]) : f32 {
    var answer : f32 = 0.0;
    for (i of 0..2) {
        let v : f32x8 = f32x8.load(src, i * 8);
        try {
            answer = reduce(v + v, 1);
        } catch e : Bad {
            answer = 1.0;
        }
    }
    return answer;
}

fn widen(src : f32[], mut dst : f32[]) : void {
    for (i of 0..2) {
        let v : f32x8 = f32x8.load(src, i * 8);
        (v * v).store(dst, i * 8);
    }
}

fn main() : i32 {
    let src : f32[] = new f32[16];
    var dst : f32[] = new f32[16];
    widen(src, mut dst);
    if (drive(src) == 0.0) { return 0; }
    return 1;
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    assert!(function(&program, &copy_name("reduce")).is_none());
    assert!(function(&program, &copy_name("drive")).is_none());
    assert!(function(&program, &copy_name("widen")).is_some());
}

/// Inside a copy, a call to another copied function goes to that function's
/// copy, so a v3 call tree never passes back through a switch.
#[test]
fn test_simd_multiversion_copy_calls_the_callee_copy() {
    let src = "
fn inner(src : f32[], mut dst : f32[]) : void {
    for (i of 0..2) {
        let v : f32x8 = f32x8.load(src, i * 8);
        (v * v).store(dst, i * 8);
    }
}

fn outer(src : f32[], mut dst : f32[]) : void {
    for (i of 0..2) {
        inner(src, mut dst);
        let v : f32x8 = f32x8.load(dst, i * 8);
        (v + v).store(dst, i * 8);
    }
}

fn main() : i32 {
    let src : f32[] = new f32[16];
    var dst : f32[] = new f32[16];
    outer(src, mut dst);
    if (dst[0] == 0.0) { return 0; }
    return 1;
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    let inner_copy = function(&program, &copy_name("inner"))
        .expect("inner is copied")
        .id;
    let inner = function(&program, "inner").expect("inner stays").id;
    let outer_copy = function(&program, &copy_name("outer")).expect("outer is copied");
    let called = callees(outer_copy);
    assert!(called.contains(&inner_copy), "{called:?}");
    assert!(!called.contains(&inner), "{called:?}");
}

/// The default contract lets an `a * b + c` fuse, which the copy's FMA unit
/// would do and the original, compiled without one, cannot: every function is
/// held to one rounding per operation, a callee the copy inlines included, so
/// both answer the same bits.
#[test]
fn test_simd_multiversion_contract_bodies_are_strict_everywhere() {
    let mut program = analysed(WIDE);
    let original_mode = function(&program, "scale")
        .expect("scale is lowered")
        .fp_mode;
    assert_eq!(original_mode, FpMode::Contract);
    let _ = run(&mut program, portable_x86());
    let copy = function(&program, &copy_name("scale")).expect("the copy exists");
    assert_eq!(copy.fp_mode, FpMode::Strict);
    assert_eq!(
        function(&program, "scale")
            .expect("scale is lowered")
            .fp_mode,
        FpMode::Strict
    );
}

/// A body that may throw carries an unwind protocol the switch would have to
/// share with the copy: it is left alone.
#[test]
fn test_simd_multiversion_throwing_body_is_not_copied() {
    let src = "
exception Bad {
    constructor(message : string) {
        super(message);
    }
}

fn risky(src : f32[], k : i32) : f32 ! Bad {
    if (k < 0) { throw Bad(\"negative\"); }
    let v : f32x8 = f32x8.load(src, 0);
    return (v * v).sum();
}

fn main() : i32 {
    let src : f32[] = new f32[8];
    var result : i32 = 1;
    try {
        if (risky(src, 1) == 0.0) { result = 0; }
    } catch e : Bad {
        result = 2;
    }
    return result;
}
";
    let mut program = analysed(src);
    let _ = run(&mut program, portable_x86());
    assert!(function(&program, &copy_name("risky")).is_none());
}

/// A function that holds much besides its hot loops keeps one body: its float
/// loop moves into `<name>$loop<k>`, and that function alone takes the v3 copy.
/// Its integer loop gains only the register width at v3, which is not worth a
/// second body: it stays where it is.
#[test]
fn test_simd_multiversion_float_loop_of_a_large_function_moves_out_and_takes_the_copy() {
    let src = "
fn main() : i32 {
    let n : i32 = 64;
    let three : f32 = 3.0 as f32;
    var xs : f32[] = new f32[64];
    var ys : f32[] = new f32[64];
    var counts : i32[] = new i32[64];
    for (i of 0..64) {
        xs[i] = (i % 7) as f32;
        counts[i] = i % 5;
    }
    var total : i32 = 0;
    for (i of 0..n) {
        total = total + counts[i];
    }
    for (i of 0..n) {
        ys[i] = xs[i] * three;
    }
    let check : f32 = ys[5] + total as f32;
    if (check == 0.0 as f32) { return 1; }
    if (check < 0.0 as f32) { return 2; }
    return 0;
}
";
    // The loops stay as written, so the pass meets them as the build does:
    // after the restructuring passes and before the rewrite.
    let mut program = analyze_code_without_transforms(src, &[Transform::AutoVectorize])
        .expect("the fixture compiles");
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    assert!(
        function(&program, &copy_name("main")).is_none(),
        "main is not copied whole"
    );
    let outlined: Vec<&HirFunction> = program
        .functions
        .iter()
        .filter(|f| f.name.starts_with("main$loop") && !f.name.ends_with(COPY_SUFFIX))
        .collect();
    assert_eq!(outlined.len(), 1, "only the float loop moves");
    let float_loop = outlined[0];
    assert_eq!(
        float_loop.return_type,
        HirType::Unit,
        "the float loop carries nothing out"
    );
    assert!(
        function(&program, &copy_name(&float_loop.name)).is_some(),
        "the float loop takes the copy"
    );
}

/// A loop that reads a `mut` struct parameter stays in its function: the moved
/// call would forward the parameter bare where the by-address slot expects the
/// caller's address. The same loop over a by-value parameter moves out.
///
/// The loop is written on vectors: the vectoriser takes no field read, so a
/// loop it rewrites never touches a struct parameter.
#[test]
fn test_simd_multiversion_loop_reading_a_mut_struct_param_is_not_moved_out() {
    let source = |prefix: &str, write: &str| {
        format!(
            "
struct Gain {{
    pub k : f32;
    pub bias : f32;
}}

fn work({prefix}g : Gain) : i32 {{
    {write}
    let n : i32 = 64;
    var xs : f32[] = new f32[64];
    var ys : f32[] = new f32[64];
    var counts : i32[] = new i32[64];
    for (i of 0..64) {{
        xs[i] = (i % 7) as f32;
        counts[i] = i % 5;
    }}
    var total : i32 = 0;
    for (i of 0..n) {{
        total = total + counts[i];
    }}
    for (i of 0..8) {{
        let at : i32 = i * 8;
        (f32x8.load(xs, at) * f32x8.splat(g.k)).store(ys, at);
    }}
    let check : f32 = ys[5] + total as f32;
    if (check == 0.0 as f32) {{ return 1; }}
    if (check < 0.0 as f32) {{ return 2; }}
    return 0;
}}

fn main() : i32 {{
    var g = Gain {{ k: 3.0 as f32, bias: 0.0 as f32 }};
    return work({prefix}g);
}}
"
        )
    };
    let moved_loops = |prefix: &str, write: &str| {
        let mut program =
            analyze_code_without_transforms(&source(prefix, write), &[Transform::AutoVectorize])
                .expect("the fixture compiles");
        let _changed = run(&mut program, portable_x86());
        program
            .functions
            .iter()
            .filter(|f| f.name.starts_with("work$loop") && !f.name.ends_with(COPY_SUFFIX))
            .count()
    };
    assert_eq!(
        moved_loops("", ""),
        1,
        "the by-value control moves its vector loop"
    );
    assert_eq!(
        moved_loops("mut ", "g.bias = 1.0 as f32;"),
        0,
        "a by-address parameter keeps the loop"
    );
}

/// A result made of numbers needs no release decision, so the switch hands it
/// back as it is: a function returning one takes the copy. A result that owns
/// a string would be released twice, and keeps one body.
#[test]
fn test_simd_multiversion_inert_struct_result_is_copied_and_an_owning_one_is_not() {
    let src = "
struct Scan {
    nonzero : i64;
    widest : i32;
}

struct Named {
    name : string;
    widest : i32;
}

fn scan(src : i16[], at : i32) : Scan {
    var nonzero : i64 = 0;
    var widest : i32 = 0;
    for (i of 0..2) {
        let v : i16x32 = i16x32.load(src, at + i * 32);
        let zero : i16x32 = i16x32.splat(0);
        let zeros : i64 = v.eq(zero).movemask() as i64;
        nonzero += ~zeros;
        widest = v.max() as i32;
    }
    return Scan { nonzero: nonzero, widest: widest };
}

fn named(src : i16[], at : i32) : Named {
    var widest : i32 = 0;
    for (i of 0..2) {
        let v : i16x32 = i16x32.load(src, at + i * 32);
        widest = v.max() as i32;
    }
    return Named { name: \"scan\", widest: widest };
}

fn main() : i32 {
    let src : i16[] = new i16[128];
    let s : Scan = scan(src, 0);
    let n : Named = named(src, 64);
    return (s.widest + n.widest) as i32;
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    assert!(
        function(&program, &copy_name("scan")).is_some(),
        "a struct of numbers is handed back as it is"
    );
    assert!(
        function(&program, &copy_name("named")).is_none(),
        "a result owning a string keeps one body"
    );
}

/// Wide work threaded through a struct is wide work: a function that holds a
/// state of four `u32x16` but never names a bare wide vector takes the copy,
/// and the callee that takes and returns that state gets the inner copy.
#[test]
fn test_simd_multiversion_wide_state_in_a_struct_counts_as_gain() {
    let src = "
struct State {
    a : u32x16;
    b : u32x16;
}

fn rounds(s : State, n : i64) : State {
    var a : u32x16 = s.a;
    var b : u32x16 = s.b;
    for (i of 0..n) {
        a = a + b;
        b = b ^ a;
    }
    return State { a: a, b: b };
}

fn initial() : State {
    return State { a: u32x16.splat(1 as u32), b: u32x16.splat(2 as u32) };
}

fn drive(n : i64) : u32 {
    for (i of 0..n) {
        let start : State = initial();
        let end : State = rounds(start, n);
    }
    return 0 as u32;
}

fn main() : i32 {
    return drive(8) as i32;
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    assert!(
        function(&program, &copy_name("drive")).is_some(),
        "a function threading a wide struct gains from the copy"
    );
    assert!(
        function(&program, &copy_name("rounds")).is_some(),
        "the wide-signature callee gets the inner copy"
    );
}

/// A constructor's loop fills its object once: moving it out for a copy would
/// cost the copy's size and gain nothing, so it stays.
#[test]
fn test_simd_multiversion_constructor_loop_stays_in_its_constructor() {
    let src = "
class Table {
    values : f32[];

    constructor(n : i32, k : f32) {
        self.values = new f32[n];
        let kk : f32x8 = f32x8.splat(k);
        var i : i32 = 0;
        while (i + 8 <= n) {
            kk.fma(kk, kk).store(self.values, i);
            i = i + 8;
        }
    }
}

fn main() : i32 {
    let t : Table = new Table(16, 2.0);
    return 0;
}
";
    let mut program = analysed(src);
    let _ = run(&mut program, portable_x86());
    assert!(
        !program.functions.iter().any(|f| f.name.contains("$loop")),
        "a constructor keeps its loops"
    );
}

/// A method holding an `fma` takes a copy too: a free function under the
/// method's receiver ABI, whose body reads the receiver as its first parameter.
#[test]
fn test_simd_multiversion_method_with_fma_gets_a_free_copy_over_its_receiver() {
    let src = "
class Post {
    k : f32;
    constructor(k : f32) { self.k = k; }

    pub fn run(self, src : f32[], mut dst : f32[], n : i32) : void {
        let kk : f32x8 = f32x8.splat(self.k);
        var i : i32 = 0;
        while (i + 8 <= n) {
            f32x8.load(src, i).fma(kk, kk).store(dst, i);
            i = i + 8;
        }
    }
}

fn main() : i32 {
    let src : f32[] = new f32[16];
    var dst : f32[] = new f32[16];
    let p : Post = new Post(2.0);
    p.run(src, mut dst, 16);
    return 0;
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    let method = program
        .functions
        .iter()
        .find(|f| f.kind.self_param().is_some() && f.name.ends_with("run"))
        .expect("the method is lowered");
    let copy = function(&program, &copy_name(&method.name)).expect("the method is copied");
    assert_eq!(program.target_tier(copy.id), TargetTier::X86V3);
    assert_eq!(copy.kind, HirFunctionKind::Free);
    assert_eq!(copy.self_abi, method.self_abi);
    assert!(
        !reads_self(copy),
        "the copy reads its receiver as a parameter"
    );
}

/// A body that may throw cannot be copied; its `while` loop holding an `fma`
/// moves out and takes the copy alone.
#[test]
fn test_simd_multiversion_fma_loop_of_a_throwing_body_moves_out_and_takes_the_copy() {
    let src = "
exception Bad {
    constructor(message : string) {
        super(message);
    }
}

fn post(src : f32[], mut dst : f32[], n : i32, k : f32) : void ! Bad {
    if (n < 0) { throw Bad(\"negative\"); }
    var i : i32 = 0;
    while (i + 4 <= n) {
        let kk : f32x4 = f32x4.splat(k);
        f32x4.load(src, i).fma(kk, kk).store(dst, i);
        i = i + 4;
    }
}

fn main() : i32 {
    let src : f32[] = new f32[16];
    var dst : f32[] = new f32[16];
    var result : i32 = 0;
    try {
        post(src, mut dst, 16, 2.0);
    } catch e : Bad {
        result = 1;
    }
    return result;
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    assert!(
        function(&program, &copy_name("post")).is_none(),
        "a throwing body stays single"
    );
    let moved = function(&program, "post$loop0").expect("the loop moved out");
    assert_eq!(
        moved.return_type,
        HirType::I32,
        "the counter is carried back"
    );
    assert!(
        function(&program, &copy_name("post$loop0")).is_some(),
        "the loop takes the copy"
    );
}

/// The elements `KNOWN_COUNT_TEMPLATE` allocates.
const KNOWN_COUNT: u64 = 64;

/// A throwing body (so only its loop can reach v3) whose float loop runs over a
/// buffer it allocates with a known count; `REBIND` is the statement, if any,
/// that gives the buffer another size before the loop.
const KNOWN_COUNT_TEMPLATE: &str = "
exception Bad {
    constructor(message : string) {
        super(message);
    }
}

fn scale(k : f32, n : i32) : f32 ! Bad {
    if (n < 0) { throw Bad(\"negative\"); }
    var xs : f32[] = new f32[64];
    REBIND
    for (i of 0..64) {
        xs[i] = xs[i] * k;
    }
    return xs[3];
}

fn main() : i32 {
    var result : i32 = 1;
    try {
        if (scale(2.0, 1) == 0.0) { result = 0; }
    } catch e : Bad {
        result = 2;
    }
    return result;
}
";

/// The program with `scale`'s loop moved out, the loop as written.
fn with_scale_loop_moved(rebind: &str) -> HirProgram {
    let src = KNOWN_COUNT_TEMPLATE.replace("REBIND", rebind);
    let mut program = analyze_code_without_transforms(&src, &[Transform::AutoVectorize])
        .expect("the fixture compiles");
    let _ = run(&mut program, portable_x86());
    program
}

/// The caller knows the size of the buffer the loop runs over, and the loop's
/// one caller hands it that buffer: the moved function holds the size on its
/// parameter, and the door the bounds proofs read answers it.
#[test]
fn test_simd_multiversion_moved_loop_knows_the_count_of_the_buffer_its_caller_passes() {
    let program = with_scale_loop_moved("");
    let moved = function(&program, "scale$loop0").expect("the loop moved out");
    let buffer = moved
        .params
        .iter()
        .find(|p| p.name == "xs")
        .expect("the buffer crosses the call");
    assert_eq!(
        moved.entry_buffer_counts.get(&buffer.id),
        Some(&KNOWN_COUNT)
    );
    assert_eq!(
        BufferCounts::of_function(moved).param_count(buffer.id),
        Some(BufferCount::Trusted(KNOWN_COUNT))
    );
}

/// The count belongs to the first buffer: a caller that gives the local another
/// one before the loop passes a buffer of another size, so no count is known.
#[test]
fn test_simd_multiversion_moved_loop_knows_no_count_when_the_caller_rebinds_the_buffer() {
    let program = with_scale_loop_moved("xs = new f32[8];");
    let moved = function(&program, "scale$loop0").expect("the loop moved out");
    assert!(moved.entry_buffer_counts.is_empty());
}

/// A throwing body whose counted `while` runs over buffers of unknown size.
const COUNTED_WHILE_SOURCE: &str = "
exception Bad {
    constructor(message : string) {
        super(message);
    }
}

fn post(src : f32[], mut dst : f32[], n : i32, k : f32) : void ! Bad {
    if (n < 0) { throw Bad(\"negative\"); }
    var i : i32 = 0;
    while (i < n) {
        dst[i] = src[i] * k;
        i = i + 1;
    }
}

fn main() : i32 {
    let src : f32[] = new f32[16];
    var dst : f32[] = new f32[16];
    var result : i32 = 0;
    try {
        post(src, mut dst, 16, 2.0);
    } catch e : Bad {
        result = 1;
    }
    return result;
}
";

/// The counter a moved `while` carries in starts as the literal the caller
/// declared it with, so the vectoriser still reads a literal start in the new
/// function; from a parameter it could not, and a guarded access would keep the
/// loop scalar there.
#[test]
fn test_simd_multiversion_moved_counted_while_starts_at_the_callers_literal() {
    let mut program =
        analyze_code_without_transforms(COUNTED_WHILE_SOURCE, &[Transform::AutoVectorize])
            .expect("the fixture compiles");
    let _ = run(&mut program, portable_x86());
    let moved = function(&program, "post$loop0").expect("the counted while moved out");
    let accepted = auto_vectorize::accepted_loops(moved, portable_x86().upgraded());
    let lanes: Vec<LaneKind> = accepted.iter().map(|looped| looped.lanes).collect();
    assert_eq!(
        lanes,
        vec![LaneKind::Float],
        "the moved loop is still one the vectoriser rewrites"
    );
}

/// A wide loop whose counter starts from a parameter, so the moved body has no
/// literal seed and must carry the counter in through the parameter made for
/// it.
const COUNTER_FROM_PARAM: &str = "
exception Bad {
    constructor(message : string) {
        super(message);
    }
}

fn post(src : f32[], unused : f32, n : i32, k : f32, mut dst : f32[]) : void ! Bad {
    if (n < 0) { throw Bad(\"negative\"); }
    var i : i32 = n;
    while (i + 8 <= n) {
        let v : f32x8 = f32x8.load(src, i);
        (v * f32x8.splat(k)).store(dst, i);
        i = i + 8;
    }
}

fn main() : i32 {
    let src : f32[] = new f32[16];
    var dst : f32[] = new f32[16];
    var result : i32 = 0;
    try {
        post(src, 0.0, 16, 2.0, mut dst);
    } catch e : Bad {
        result = 1;
    }
    return result;
}
";

/// The carried counter's initial value names the parameter made for it, whose
/// type is the counter's. The init is written in the caller's `ParamId` space,
/// so a captured parameter whose id happens to equal the result parameter's
/// would be substituted for it — reading a buffer pointer as the counter, and
/// changing the trip count with no diagnostic.
#[test]
fn test_simd_multiversion_carried_counter_init_names_its_own_parameter() {
    let mut program =
        analyze_code_without_transforms(COUNTER_FROM_PARAM, &[Transform::AutoVectorize])
            .expect("the fixture compiles");
    let _ = run(&mut program, portable_x86());
    let moved = function(&program, "post$loop0").expect("the wide loop moved out");
    let counter = moved
        .body
        .stmts
        .iter()
        .filter_map(HirStmt::as_variable_decl)
        .find(|decl| decl.name == "i")
        .expect("the carried counter is declared in the new body");
    let init = counter.init.as_ref().expect("the counter is initialised");
    let HirExprKind::Param(param) = &init.kind else {
        panic!("the counter starts from a parameter: {:?}", init.kind);
    };
    let carried = moved
        .params
        .iter()
        .find(|candidate| candidate.id == *param)
        .expect("the parameter the init names belongs to the move");
    assert_eq!(
        carried.ty, counter.ty,
        "the carried counter reads the parameter made for it; a captured parameter \
         that shares its id would read a buffer pointer as the counter"
    );
}

/// A throwing body (so only its loop can reach v3) whose `fma` loop reads the
/// vector `SETUP` declares as `kk` from outside.
pub(super) const OUTER_VECTOR_TEMPLATE: &str = "
exception Bad {
    constructor(message : string) {
        super(message);
    }
}

fn post(src : f32[], mut dst : f32[], n : i32, k : f32) : void ! Bad {
    if (n < 0) { throw Bad(\"negative\"); }
    SETUP
    var i : i32 = 0;
    while (i + 8 <= n) {
        f32x8.load(src, i).fma(kk, kk).store(dst, i);
        i = i + 8;
    }
}

fn main() : i32 {
    let src : f32[] = new f32[16];
    var dst : f32[] = new f32[16];
    var result : i32 = 0;
    try {
        post(src, mut dst, 16, 2.0);
    } catch e : Bad {
        result = 1;
    }
    return result;
}
";

fn with_outer_vector(setup: &str) -> HirProgram {
    let mut program = analysed(&OUTER_VECTOR_TEMPLATE.replace("SETUP", setup));
    let _ = run(&mut program, portable_x86());
    program
}

/// A loop reading a `splat` declared outside it moves: the declaration is
/// recomputed in the new function, so the vector never crosses the call, and
/// the new function (no wide parameter) takes the copy.
#[test]
fn test_simd_multiversion_loop_reading_an_outer_wide_vector_moves_with_its_splat_rematerialised() {
    let program = with_outer_vector("let kk : f32x8 = f32x8.splat(k);");
    let moved = function(&program, "post$loop0").expect("the loop moved out");
    assert!(
        !moved
            .params
            .iter()
            .any(|p| program.passes_wide_vector(&p.ty)),
        "no vector crosses the call"
    );
    let defines_the_vector = moved
        .body
        .stmts
        .iter()
        .filter_map(HirStmt::as_variable_decl)
        .any(|decl| program.passes_wide_vector(&decl.ty));
    assert!(defines_the_vector, "the splat is declared in the new body");
    assert!(
        function(&program, &copy_name("post$loop0")).is_some(),
        "the loop takes the copy"
    );
    let caller = function(&program, "post").expect("the caller stays");
    let keeps_its_own = caller
        .body
        .stmts
        .iter()
        .filter_map(HirStmt::as_variable_decl)
        .any(|decl| program.passes_wide_vector(&decl.ty));
    assert!(keeps_its_own, "the caller keeps its declaration");
}

/// An operand that is an immutable local is an ordinary capture of the new
/// function, so the splat over it moves too.
#[test]
fn test_simd_multiversion_splat_over_an_immutable_local_moves_with_the_loop() {
    let program = with_outer_vector(
        "let half : f32 = k * (0.5 as f32);
    let kk : f32x8 = f32x8.splat(half);",
    );
    assert!(function(&program, "post$loop0").is_some());
}

/// A splat over a binding that changes between its declaration and the loop
/// would answer another value in a copy: the loop stays.
#[test]
fn test_simd_multiversion_splat_over_a_mutable_operand_keeps_its_loop() {
    let program = with_outer_vector(
        "var shifted : f32 = k;
    let kk : f32x8 = f32x8.splat(shifted);
    shifted = 3.0;",
    );
    assert!(function(&program, "post$loop0").is_none());
}

/// A vector read from memory cannot be recomputed: the buffer may have
/// changed, so the loop stays.
#[test]
fn test_simd_multiversion_wide_vector_loaded_outside_keeps_its_loop() {
    let program = with_outer_vector("let kk : f32x8 = f32x8.load(src, 0);");
    assert!(function(&program, "post$loop0").is_none());
}

/// A 512-bit loop over buffers: the signature carries addresses, the 512-bit
/// work is inside.
pub(super) const AVX512_BODY: &str = "
fn mix(src : u32[], mut dst : u32[]) : void {
    for (i of 0..2) {
        let a : u32x16 = u32x16.load(src, i * 16);
        (a + a).store(dst, i * 16);
    }
}

fn main() : i32 {
    let src : u32[] = new u32[32];
    var dst : u32[] = new u32[32];
    mix(src, mut dst);
    return dst[0] as i32;
}
";

/// A function holding a 512-bit vector takes a v3 copy and a v4 copy, each
/// stamped with its own level, and its original asks for v4 first and v3
/// second: a host at both takes the wider copy.
#[test]
fn test_simd_multiversion_avx512_function_gets_a_v3_copy_and_a_v4_copy_tested_v4_first() {
    let mut program = analysed(AVX512_BODY);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);

    let v3 = function(&program, &copy_name("mix")).expect("the v3 copy exists");
    let v4 = function(&program, &v4_copy_name("mix")).expect("the v4 copy exists");
    assert_eq!(program.target_tier(v3.id), TargetTier::X86V3);
    assert_eq!(program.target_tier(v4.id), TargetTier::X86V4);
    assert_eq!(v4.fp_mode, FpMode::Strict);

    let original = function(&program, "mix").expect("the original stays");
    assert_eq!(program.target_tier(original.id), TargetTier::Build);
    let asks_v4 = builtins::id_for(fn_name::SIMD_HOST_RUNS_V4).expect("the v4 test is a builtin");
    let asks_v3 = builtins::id_for(fn_name::SIMD_HOST_RUNS_V3).expect("the v3 test is a builtin");
    assert_eq!(leading_switches(original), vec![asks_v4, asks_v3]);
    assert_eq!(callees(original).first(), Some(&v4.id));
}

/// A 256-bit body is one register at v3 and at v4 alike: it gains from the v3
/// copy and has nothing a v4 copy would change, so the binary does not grow.
#[test]
fn test_simd_multiversion_256_bit_function_gets_no_v4_copy() {
    let mut program = analysed(WIDE);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    assert!(function(&program, &copy_name("scale")).is_some());
    assert!(function(&program, &v4_copy_name("scale")).is_none());
    assert!(program.x86_v4_copies.is_empty());
    let original = function(&program, "scale").expect("the original stays");
    let asks_v3 = builtins::id_for(fn_name::SIMD_HOST_RUNS_V3).expect("the v3 test is a builtin");
    assert_eq!(leading_switches(original), vec![asks_v3]);
}

/// A signature carrying a 512-bit vector is entered by no switch and called
/// only from bodies of its own level: the v4 inner copies are called by the v4
/// entry alone, the v3 ones by the v3 entry, and nothing else names a v4 copy.
#[test]
fn test_simd_multiversion_avx512_signature_is_called_only_from_its_own_level() {
    let src = "
fn takes(a : u32x16) : u32 {
    let doubled : u32x16 = a + a;
    return doubled.max();
}

fn gives(k : u32) : u32x16 {
    return u32x16.splat(k);
}

fn drive(k : u32) : u32 {
    var total : u32 = 0 as u32;
    for (i of 0..2) {
        total = takes(gives(k));
    }
    return total;
}

fn main() : i32 {
    if (drive(1 as u32) == 2 as u32) { return 0; }
    return 1;
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);

    for name in ["takes", "gives"] {
        let original = function(&program, name).expect("the original stays");
        assert!(leading_switches(original).is_empty(), "{name} has a switch");
    }
    let v4_inner: Vec<FunctionId> = ["takes", "gives"]
        .iter()
        .map(|name| {
            function(&program, &v4_copy_name(name))
                .expect("the 512-bit signature has an inner v4 copy")
                .id
        })
        .collect();
    let drive_v4 = function(&program, &v4_copy_name("drive")).expect("drive is a v4 entry");
    let called = callees(drive_v4);
    assert!(
        v4_inner.iter().all(|id| called.contains(id)),
        "the v4 entry calls the v4 inner copies: {called:?}"
    );

    for f in &program.functions {
        let calls_a_v4_inner = callees(f).iter().any(|id| v4_inner.contains(id));
        let is_v4 = program.target_tier(f.id) == TargetTier::X86V4;
        assert!(
            !calls_a_v4_inner || is_v4,
            "{} reaches a v4 copy from another level",
            f.name
        );
    }
    let drive_v3 = function(&program, &copy_name("drive")).expect("drive is a v3 entry");
    let v3_called = callees(drive_v3);
    assert!(
        !v4_inner.iter().any(|id| v3_called.contains(id)),
        "the v3 body keeps to the v3 copies: {v3_called:?}"
    );
}

/// A 256-bit vector is the same register at v3 and v4: a v4 body that hands one
/// to a function with no v4 copy calls its v3 copy, never the build's body.
#[test]
fn test_simd_multiversion_v4_body_calls_the_v3_copy_for_a_256_bit_callee() {
    let src = "
fn half(a : f32x8) : f32 {
    let squared : f32x8 = a * a;
    return squared.sum();
}

fn drive(k : f32, src : u32[], mut dst : u32[]) : f32 {
    var total : f32 = 0.0;
    for (i of 0..2) {
        let wide : u32x16 = u32x16.load(src, i * 16);
        (wide + wide).store(dst, i * 16);
        total = half(f32x8.splat(k));
    }
    return total;
}

fn main() : i32 {
    let src : u32[] = new u32[32];
    var dst : u32[] = new u32[32];
    if (drive(1.0, src, mut dst) == 8.0) { return 0; }
    return 1;
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    assert!(function(&program, &v4_copy_name("half")).is_none());
    let half_v3 = function(&program, &copy_name("half"))
        .expect("half is a v3 inner copy")
        .id;
    let half = function(&program, "half").expect("half stays").id;
    let drive_v4 = function(&program, &v4_copy_name("drive")).expect("drive is a v4 entry");
    let called = callees(drive_v4);
    assert!(called.contains(&half_v3), "{called:?}");
    assert!(!called.contains(&half), "{called:?}");
}

/// A body with no loop and a handful of wide operations runs them once per
/// call: the copy is entered through a call no caller of the build's level can
/// inline, and the fixed cost of that call is more than 128-bit registers
/// cost for so little work. Left whole, it stays inlinable.
#[test]
fn test_simd_multiversion_loop_free_wide_body_under_the_floor_is_not_copied() {
    let src = "
fn faces(a : u32[], b : u32[], mut out : u32[]) : void {
    let x : u32x16 = u32x16.load(a, 0);
    let y : u32x16 = u32x16.load(b, 0);
    ((x & u32x16.splat(65535 as u32)) & (y ^ u32x16.splat(1 as u32))).store(out, 0);
}

fn main() : i32 {
    let a : u32[] = new u32[32];
    let b : u32[] = new u32[32];
    var out : u32[] = new u32[32];
    faces(a, b, mut out);
    return out[0] as i32;
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::No);
    assert!(function(&program, &copy_name("faces")).is_none());
    assert!(function(&program, &v4_copy_name("faces")).is_none());
    assert!(program.x86_v3_copies.is_empty());
    assert!(program.x86_v4_copies.is_empty());
}

/// A loop-free `u32x16` function whose body counts exactly `statements`
/// statements: the declaration and the store are two, each added step one.
fn straight_line_wide_source(statements: usize) -> String {
    let steps: String = (0..statements - 2)
        .map(|i| format!("    a = a + u32x16.splat({i} as u32);\n"))
        .collect();
    format!(
        "
fn rounds(src : u32[], mut dst : u32[]) : void {{
    var a : u32x16 = u32x16.load(src, 0);
{steps}    a.store(dst, 0);
}}

fn main() : i32 {{
    let src : u32[] = new u32[32];
    var dst : u32[] = new u32[32];
    rounds(src, mut dst);
    return dst[0] as i32;
}}
"
    )
}

/// The floor is a count of statements, so a long straight-line wide body (a
/// transform unrolled by hand, a hash round) spreads the call over enough work
/// and takes its copy: the rule refuses the thin body, not the loop-free one.
/// A body of exactly the floor is copied.
#[test]
fn test_simd_multiversion_loop_free_wide_body_at_the_floor_is_copied() {
    let src = straight_line_wide_source(limits::SIMD_MULTIVERSION_MIN_LOOP_FREE_STMTS);
    let mut program = analysed(&src);
    let rounds = function(&program, "rounds").expect("the fixture defines it");
    assert_eq!(
        rounds.body.stmt_count(),
        limits::SIMD_MULTIVERSION_MIN_LOOP_FREE_STMTS,
        "the fixture sits on the floor"
    );
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    assert!(function(&program, &copy_name("rounds")).is_some());
    assert!(function(&program, &v4_copy_name("rounds")).is_some());
}

/// One statement under the floor the same body is left whole: the boundary is
/// where the rule says it is, not somewhere between a thin body and a long one.
#[test]
fn test_simd_multiversion_loop_free_wide_body_one_under_the_floor_is_not_copied() {
    let src = straight_line_wide_source(limits::SIMD_MULTIVERSION_MIN_LOOP_FREE_STMTS - 1);
    let mut program = analysed(&src);
    let rounds = function(&program, "rounds").expect("the fixture defines it");
    assert_eq!(
        rounds.body.stmt_count(),
        limits::SIMD_MULTIVERSION_MIN_LOOP_FREE_STMTS - 1,
        "the fixture sits one under the floor"
    );
    assert_eq!(run(&mut program, portable_x86()), Changed::No);
    assert!(function(&program, &copy_name("rounds")).is_none());
}

/// Exact `fma` is exempt from the floor: at the build's level it is a call
/// into a CPU-selected kernel, so even a one-line body gains a copy that
/// executes it as an instruction.
#[test]
fn test_simd_multiversion_loop_free_fma_body_is_copied_whatever_its_size() {
    let src = "
fn madd(a : f32x4, b : f32x4, c : f32x4) : f32x4 {
    return a.fma(b, c);
}

fn main() : i32 {
    let one : f32x4 = f32x4.splat(1.0);
    if (madd(one, one, one).sum() == 8.0) { return 0; }
    return 1;
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    assert!(function(&program, &copy_name("madd")).is_some());
}

/// Whether `f`'s body names `self`.
fn reads_self(f: &HirFunction) -> bool {
    struct Receiver {
        found: bool,
    }
    impl HirVisit for Receiver {
        fn visit_expr(&mut self, expr: &HirExpr) {
            self.found |= matches!(expr.kind, HirExprKind::SelfExpr);
            walk_hir_expr(self, expr);
        }
    }
    let mut receiver = Receiver { found: false };
    receiver.visit_block(&f.body);
    receiver.found
}

/// Runs the pass on `src` under a recorder and returns the program with every
/// line the pass filed.
pub(super) fn journalled(src: &str) -> (HirProgram, Vec<Decision>) {
    let mut program = analysed(src);
    let recording = recorder().expect("a fresh thread is not recording");
    let _ = run(&mut program, portable_x86());
    (program, recording.take())
}

/// The outcome filed for the v3 copy of `name`, which must be the only line.
fn verdict_of(program: &HirProgram, log: &[Decision], name: &str) -> Outcome {
    let id = function(program, name)
        .unwrap_or_else(|| panic!("`{name}` is in the fixture"))
        .id;
    let lines: Vec<&Decision> = log
        .iter()
        .filter(|d| d.function == Some(id) && d.subject == Subject::CpuLevelCopy)
        .filter(|d| d.detail.starts_with("x86-64-v3 copy:"))
        .collect();
    assert_eq!(lines.len(), 1, "one v3 verdict for `{name}`: {lines:?}");
    lines[0].outcome
}

#[test]
fn test_simd_multiversion_journal_copied_function_files_the_rule_it_earned() {
    let (program, log) = journalled(WIDE);
    assert_eq!(
        verdict_of(&program, &log, "scale"),
        Outcome::Applied(Reason::CopyRepaysItsCall)
    );
}

#[test]
fn test_simd_multiversion_journal_loop_free_wide_body_files_the_call_cost() {
    let src = "
fn faces(a : u32[], b : u32[], mut out : u32[]) : void {
    let x : u32x16 = u32x16.load(a, 0);
    let y : u32x16 = u32x16.load(b, 0);
    ((x & u32x16.splat(65535 as u32)) & (y ^ u32x16.splat(1 as u32))).store(out, 0);
}

fn main() : i32 {
    let a : u32[] = new u32[32];
    let b : u32[] = new u32[32];
    var out : u32[] = new u32[32];
    faces(a, b, mut out);
    return out[0] as i32;
}
";
    let (program, log) = journalled(src);
    assert_eq!(
        verdict_of(&program, &log, "faces"),
        Outcome::Declined(Blocker::WideWorkBelowTheCallCost)
    );
}

#[test]
fn test_simd_multiversion_journal_throwing_body_files_its_clause() {
    let src = "
exception Bad {
    constructor(message : string) {
        super(message);
    }
}

fn risky(src : f32[], k : i32) : f32 ! Bad {
    if (k < 0) { throw Bad(\"negative\"); }
    let v : f32x8 = f32x8.load(src, 0);
    return (v * v).sum();
}

fn main() : i32 {
    let src : f32[] = new f32[8];
    var result : i32 = 1;
    try {
        if (risky(src, 1) == 0.0) { result = 0; }
    } catch e : Bad {
        result = 2;
    }
    return result;
}
";
    let (program, log) = journalled(src);
    assert_eq!(
        verdict_of(&program, &log, "risky"),
        Outcome::Declined(Blocker::BodyCannotBeCopied)
    );
    let risky = function(&program, "risky")
        .expect("the fixture defines it")
        .id;
    let line = log
        .iter()
        .find(|d| d.function == Some(risky))
        .expect("the verdict was filed");
    assert!(line.detail.contains("may throw"), "{}", line.detail);
}

/// `drive` breaks no clause of its own: it is refused because the body it
/// hands a wide vector to has no copy, which the line must say apart from a
/// clause of `drive` itself.
#[test]
fn test_simd_multiversion_journal_wide_call_into_an_uncopyable_body_files_the_callee() {
    let src = "
exception Bad {
    constructor(message : string) {
        super(message);
    }
}

fn reduce(a : f32x8, k : i32) : f32 ! Bad {
    if (k < 0) { throw Bad(\"negative\"); }
    let squared : f32x8 = a * a;
    return squared.sum();
}

fn drive(src : f32[]) : f32 {
    var answer : f32 = 0.0;
    for (i of 0..2) {
        let v : f32x8 = f32x8.load(src, i * 8);
        try {
            answer = reduce(v + v, 1);
        } catch e : Bad {
            answer = 1.0;
        }
    }
    return answer;
}

fn main() : i32 {
    let src : f32[] = new f32[16];
    if (drive(src) == 0.0) { return 0; }
    return 1;
}
";
    let (program, log) = journalled(src);
    assert_eq!(
        verdict_of(&program, &log, "drive"),
        Outcome::Declined(Blocker::WideCalleeCannotBeCopied)
    );
}

/// A program with no wide work has no candidate, so the pass files nothing:
/// a scalar program's journal does not fill with refusals nobody asked for.
#[test]
fn test_simd_multiversion_journal_scalar_program_files_nothing() {
    let (_, log) = journalled("fn main() : i32 { return 0; }");
    assert!(log.is_empty(), "{log:?}");
}

/// The first clause a function breaks, asked of the candidate itself.
fn refusal_of(program: &HirProgram, f: &HirFunction) -> Option<Uncopyable> {
    Candidate { program, f }.refusal()
}

#[test]
fn test_candidate_refusal_a_plain_wide_function_has_none() {
    let program = analysed(WIDE);
    let scale = function(&program, "scale").expect("the fixture defines it");
    assert_eq!(refusal_of(&program, scale), None);
}

#[test]
fn test_candidate_refusal_a_throwing_body_names_may_throw() {
    let src = "
exception Bad {
    constructor(message : string) {
        super(message);
    }
}

fn risky(src : f32[], k : i32) : f32 ! Bad {
    if (k < 0) { throw Bad(\"negative\"); }
    let v : f32x8 = f32x8.load(src, 0);
    return (v * v).sum();
}

fn main() : i32 {
    let src : f32[] = new f32[8];
    var result : i32 = 1;
    try {
        if (risky(src, 1) == 0.0) { result = 0; }
    } catch e : Bad {
        result = 2;
    }
    return result;
}
";
    let program = analysed(src);
    let risky = function(&program, "risky").expect("the fixture defines it");
    assert_eq!(refusal_of(&program, risky), Some(Uncopyable::MayThrow));
}

#[test]
fn test_candidate_refusal_a_constructor_names_its_lifecycle() {
    let src = "
class Table {
    values : f32[];

    constructor(n : i32) {
        self.values = new f32[n];
    }
}

fn main() : i32 {
    let t : Table = new Table(16);
    return 0;
}
";
    let program = analysed(src);
    let constructor = program
        .functions
        .iter()
        .find(|f| matches!(f.kind, HirFunctionKind::Constructor { .. }) && f.name.contains("Table"))
        .expect("the fixture declares a constructor");
    assert_eq!(
        refusal_of(&program, constructor),
        Some(Uncopyable::Lifecycle)
    );
}

#[test]
fn test_candidate_refusal_an_owned_parameter_is_named() {
    let src = "
fn consume(own x : i32[3]) : i32 { return x[0]; }

fn main() : i32 {
    let a : i32[3] = [1, 2, 3];
    return consume(a) - 1;
}
";
    let program = analysed(src);
    let consume = function(&program, "consume").expect("the fixture defines it");
    assert_eq!(
        refusal_of(&program, consume),
        Some(Uncopyable::OwnedParameter)
    );
}

/// A scalar function of exactly `statements` statements: the declaration and
/// the return are two, each step one.
fn scalar_source(statements: usize) -> String {
    let steps: String = (0..statements - 2)
        .map(|i| format!("    t = t + {i}.0;\n"))
        .collect();
    format!(
        "
fn big(k : f32) : f32 {{
    var t : f32 = k;
{steps}    return t;
}}

fn main() : i32 {{
    if (big(1.0) == 0.0) {{ return 1; }}
    return 0;
}}
"
    )
}

/// The size cap is inclusive: a body of exactly the cap can be copied, and one
/// statement more cannot. The clause is asked last, so a body that breaks no
/// other clause is refused by it alone.
#[test]
fn test_candidate_refusal_size_cap_is_inclusive() {
    let cap = limits::SIMD_MULTIVERSION_MAX_STMTS;

    let at_cap = analysed(&scalar_source(cap));
    let big = function(&at_cap, "big").expect("the fixture defines it");
    assert_eq!(big.body.stmt_count(), cap, "the fixture sits on the cap");
    assert_eq!(refusal_of(&at_cap, big), None);

    let over = analysed(&scalar_source(cap + 1));
    let big = function(&over, "big").expect("the fixture defines it");
    assert_eq!(big.body.stmt_count(), cap + 1, "one past the cap");
    assert_eq!(refusal_of(&over, big), Some(Uncopyable::TooLarge));
}

/// Every refusal has a sentence the journal can print, and no two clauses share
/// one: the line names the premise to change, so two clauses reading alike
/// would send the reader to the wrong one.
#[test]
fn test_uncopyable_describe_is_distinct_per_clause() {
    let clauses = [
        Uncopyable::Lifecycle,
        Uncopyable::ReceiverNotFirst,
        Uncopyable::Native,
        Uncopyable::CExport,
        Uncopyable::Async,
        Uncopyable::Closure,
        Uncopyable::TemplateBody,
        Uncopyable::CarriedBody,
        Uncopyable::ArenaFrame,
        Uncopyable::MayThrow,
        Uncopyable::OwnedParameter,
        Uncopyable::AddressedParameter,
        Uncopyable::ResultNeedsRelease,
        Uncopyable::TooLarge,
    ];
    let mut seen = std::collections::HashSet::new();
    for clause in clauses {
        let text = clause.describe();
        assert!(!text.is_empty(), "{clause:?}");
        assert!(seen.insert(text), "{clause:?} repeats a sentence: {text}");
    }
}

/// The functions `f` calls, a method call resolved to the body it names.
fn resolved_callees(program: &HirProgram, f: &HirFunction) -> Vec<FunctionId> {
    struct Calls<'p> {
        program: &'p HirProgram,
        found: Vec<FunctionId>,
    }
    impl HirVisit for Calls<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Call(call) = &expr.kind {
                self.found
                    .extend(self.program.resolve_call_fid(&call.target));
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut calls = Calls {
        program,
        found: Vec::new(),
    };
    calls.visit_block(&f.body);
    calls.found
}

/// A loop that adds the lanes of a 256-bit `fma`: the callee a caller's loop
/// enters once per iteration.
const ROW_BODY: &str = "
    var s : f32 = 0.0;
    var i : i32 = 0;
    while (i + 8 <= 16) {
        s = s + f32x8.load(src, at + i).fma(f32x8.splat(1.0), f32x8.splat(1.0)).sum();
        i = i + 8;
    }
    return s;
";

/// A function whose loop calls an entry once per iteration would pay the
/// switch and the call into the copy on every pass: it is entered once instead,
/// and its copy calls the callee's copy, which LLVM inlines at the copy's level.
#[test]
fn test_simd_multiversion_loop_calling_an_entry_is_entered_once() {
    let src = format!(
        "
fn row(src : f32[], at : i32) : f32 {{{ROW_BODY}}}

fn sweep(src : f32[], mut dst : f32[]) : void {{
    for (r of 0..4) {{
        dst[r] = row(src, r);
    }}
}}

fn main() : i32 {{
    let src : f32[] = new f32[32];
    var dst : f32[] = new f32[4];
    sweep(src, mut dst);
    if (dst[0] == 0.0) {{ return 0; }}
    return 1;
}}
"
    );
    let mut program = analysed(&src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);

    let sweep = function(&program, "sweep").expect("sweep stays");
    assert_eq!(
        leading_switches(sweep).len(),
        1,
        "the loop's function opens on the switch"
    );
    let sweep_copy = function(&program, &copy_name("sweep")).expect("the caller is copied");
    let row = function(&program, "row").expect("row stays").id;
    let row_copy = function(&program, &copy_name("row"))
        .expect("row is copied")
        .id;
    let called = resolved_callees(&program, sweep_copy);
    assert!(called.contains(&row_copy), "{called:?}");
    assert!(!called.contains(&row), "{called:?}");
}

/// The callee of that loop is a method: its call is pointed at the method's
/// free copy, the receiver passed first as the switch passes it.
#[test]
fn test_simd_multiversion_copy_calls_the_copy_of_a_method() {
    let src = format!(
        "
class Rows {{
    k : f32;
    constructor(k : f32) {{ self.k = k; }}

    pub fn row(self, src : f32[], at : i32) : f32 {{{ROW_BODY}}}
}}

fn sweep(r : Rows, src : f32[], mut dst : f32[]) : void {{
    for (i of 0..4) {{
        dst[i] = r.row(src, i);
    }}
}}

fn main() : i32 {{
    let src : f32[] = new f32[32];
    var dst : f32[] = new f32[4];
    sweep(new Rows(1.0), src, mut dst);
    return 0;
}}
"
    );
    let mut program = analysed(&src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);

    let method = program
        .functions
        .iter()
        .find(|f| f.kind.self_param().is_some() && f.name.ends_with("row"))
        .expect("the method is lowered");
    let method_copy = function(&program, &copy_name(&method.name))
        .expect("the method is copied")
        .id;
    let sweep_copy = function(&program, &copy_name("sweep")).expect("the caller is copied");
    let called = resolved_callees(&program, sweep_copy);
    assert!(called.contains(&method_copy), "{called:?}");
    assert!(!called.contains(&method.id), "{called:?}");
}

/// A large function moves the loop that enters a copy out, as it moves a loop
/// holding wide work: `main` is not doubled for one loop.
#[test]
fn test_simd_multiversion_loop_calling_an_entry_in_a_large_function_moves_out() {
    let src = format!(
        "
fn row(src : f32[], at : i32) : f32 {{{ROW_BODY}}}

fn main() : i32 {{
    let src : f32[] = new f32[32];
    var dst : f32[] = new f32[4];
    var counts : i32[] = new i32[8];
    for (i of 0..8) {{
        counts[i] = i % 3;
    }}
    var total : i32 = 0;
    for (i of 0..8) {{
        total = total + counts[i];
    }}
    for (r of 0..4) {{
        dst[r] = row(src, r);
    }}
    if (dst[0] == 0.0) {{ return total; }}
    if (total < 0) {{ return 2; }}
    return 1;
}}
"
    );
    let mut program = analyze_code_without_transforms(&src, &[Transform::AutoVectorize])
        .expect("the fixture compiles");
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    assert!(
        function(&program, &copy_name("main")).is_none(),
        "main is not copied whole"
    );
    let moved: Vec<&HirFunction> = program
        .functions
        .iter()
        .filter(|f| f.name.starts_with("main$loop") && !f.name.ends_with(COPY_SUFFIX))
        .collect();
    let entering: Vec<&&HirFunction> = moved
        .iter()
        .filter(|f| {
            resolved_callees(&program, f)
                .iter()
                .any(|id| function(&program, "row").is_some_and(|row| row.id == *id))
        })
        .collect();
    assert_eq!(entering.len(), 1, "only the loop calling `row` moves");
    assert!(
        function(&program, &copy_name(&entering[0].name)).is_some(),
        "the moved loop takes the copy"
    );
}

/// A loop calling a function nobody copies is no reason to copy its function.
#[test]
fn test_simd_multiversion_loop_calling_an_uncopied_function_is_not_entered() {
    let src = "
fn plain(at : i32) : i32 {
    return at * 3;
}

fn sweep(mut dst : i32[]) : void {
    for (r of 0..4) {
        dst[r] = plain(r);
    }
}

fn main() : i32 {
    var dst : i32[] = new i32[4];
    sweep(mut dst);
    return dst[1];
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::No);
    assert!(function(&program, &copy_name("sweep")).is_none());
}

/// The journal names the rule: the function is entered once for its loop.
#[test]
fn test_simd_multiversion_journal_loop_calling_an_entry_files_its_rule() {
    let src = format!(
        "
fn row(src : f32[], at : i32) : f32 {{{ROW_BODY}}}

fn sweep(src : f32[], mut dst : f32[]) : void {{
    for (r of 0..4) {{
        dst[r] = row(src, r);
    }}
}}

fn main() : i32 {{
    let src : f32[] = new f32[32];
    var dst : f32[] = new f32[4];
    sweep(src, mut dst);
    return 0;
}}
"
    );
    let (program, log) = journalled(&src);
    assert_eq!(
        verdict_of(&program, &log, "sweep"),
        Outcome::Applied(Reason::CopyCallsACopyInALoop)
    );
}

/// A loop of a copy that calls another copy on every iteration folds it: the
/// cost model prices a body with several uses as if each fold paid for all of
/// it, so only the demand keeps the call out of the loop.
#[test]
fn test_simd_multiversion_copy_called_from_a_copys_loop_is_demanded_inline() {
    let src = format!(
        "
fn row(src : f32[], at : i32) : f32 {{{ROW_BODY}}}

fn sweep(src : f32[], mut dst : f32[]) : void {{
    for (r of 0..4) {{
        dst[r] = row(src, r);
    }}
}}

fn main() : i32 {{
    let src : f32[] = new f32[32];
    var dst : f32[] = new f32[4];
    sweep(src, mut dst);
    return 0;
}}
"
    );
    let mut program = analysed(&src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    let row_copy = function(&program, &copy_name("row")).expect("row is copied");
    assert_eq!(row_copy.inline_request, InlineRequest::Always);
    assert_eq!(row_copy.inline_hint, InlineHint::Always);
    let row = function(&program, "row").expect("row stays");
    assert_ne!(
        row.inline_request,
        InlineRequest::Always,
        "the original at the build's level is not demanded"
    );
}

/// A copy on a call cycle is never demanded: `alwaysinline` there is an LLVM
/// error.
#[test]
fn test_simd_multiversion_recursive_copy_is_not_demanded_inline() {
    let src = "
fn row(src : f32[], at : i32, depth : i32) : f32 {
    var s : f32 = 0.0;
    var i : i32 = 0;
    while (i + 8 <= 16) {
        s = s + f32x8.load(src, at + i).fma(f32x8.splat(1.0), f32x8.splat(1.0)).sum();
        i = i + 8;
    }
    if (depth > 0) {
        s = s + row(src, at, depth - 1);
    }
    return s;
}

fn sweep(src : f32[], mut dst : f32[]) : void {
    for (r of 0..4) {
        dst[r] = row(src, r, 2);
    }
}

fn main() : i32 {
    let src : f32[] = new f32[32];
    var dst : f32[] = new f32[4];
    sweep(src, mut dst);
    return 0;
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    let row_copy = function(&program, &copy_name("row")).expect("row is copied");
    assert_ne!(row_copy.inline_request, InlineRequest::Always);
}
