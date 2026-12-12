//! A class method's return summary, end to end: the producer publishes it, a
//! `Method` call reads it, and the index it feeds loses its guard — or keeps it.
//!
//! Every refusal here is paired with an acceptance over a near-identical
//! program, so a guard removed turns the refusal red and a refusal that refuses
//! everything turns the acceptance red.

use axle_hir_core::verdict::BoundsCheckPolicy;
use axle_interval::Interval;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirProgram, HirReturnBound};
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};

use super::{analyze_code, user_fn};

/// Every index guard of the named function, in source order.
pub(super) fn index_guards(program: &HirProgram, function: &str) -> Vec<BoundsCheckPolicy> {
    #[derive(Default)]
    struct Guards(Vec<BoundsCheckPolicy>);
    impl HirVisit for Guards {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Index(i) = &expr.kind {
                self.0.push(i.check.value);
            }
            walk_hir_expr(self, expr);
        }

        fn visit_lvalue(&mut self, lvalue: &HirLValue) {
            if let HirLValue::Index { check, .. } = lvalue {
                self.0.push(check.value);
            }
            walk_hir_lvalue(self, lvalue);
        }
    }
    let mut guards = Guards::default();
    guards.visit_block(&user_fn(program, function).body);
    guards.0
}

/// The summary published for the named function, if any.
fn summary(program: &HirProgram, function: &str) -> Option<HirReturnBound> {
    let id = user_fn(program, function).id;
    program.fn_return_bounds.get(&id).copied()
}

/// A wrap into `[0, 16]` that reads nothing but its argument.
const FOLDED_WRAP: &str = r#"
class RingView {
    pub(file) span : i32;

    constructor(span : i32) {
        self.span = span;
    }

    pub fn wrap(self, v : i32) : i32 {
        var m : i32 = v - (v / 17) * 17;
        if (m < 0) {
            m += 17;
        }
        return m;
    }
}

fn probe() : i32 {
    let seed : i32 = "@".byteAt(0);
    let view : RingView = new RingView(17);
    var ring : i32[289] = i32[289];
    let slot : i32 = view.wrap(seed - 100) * 17 + view.wrap(seed);
    ring[slot] = 1;
    return 0;
}

fn main() : i32 {
    return probe();
}
"#;

#[test]
fn test_method_with_a_folded_result_publishes_an_unconditional_summary() {
    let program = analyze_code(FOLDED_WRAP).expect("the fixture compiles");
    let bound = summary(&program, "RingView.wrap")
        .expect("a method whose result depends on its argument alone must be summarised");
    assert_eq!(
        bound.premise,
        Interval::top(),
        "the fold holds for any argument, so the caller owes nothing"
    );
    assert!(
        !bound.result.is_empty() && bound.result.le(Interval::range(0, 16)),
        "the folded remainder is in [0, 16], got {:?}",
        bound.result
    );
}

#[test]
fn test_method_result_reaches_the_caller_and_drops_the_ring_guard() {
    let program = analyze_code(FOLDED_WRAP).expect("the fixture compiles");
    assert_eq!(
        index_guards(&program, "probe"),
        vec![BoundsCheckPolicy::Elided],
        "wrap(a) * 17 + wrap(b) is in [0, 288], which fits the 289-cell table"
    );
}

/// The same fold, corrected with a field of the receiver.
const FIELD_CORRECTED_WRAP: &str = r#"
class RingView {
    pub(file) span : i32;

    constructor(span : i32) {
        self.span = span;
    }

    pub fn wrap(self, v : i32) : i32 {
        var m : i32 = v - (v / 17) * 17;
        if (m < 0) {
            m += self.span;
        }
        return m;
    }
}

fn probe() : i32 {
    let seed : i32 = "@".byteAt(0);
    let view : RingView = new RingView(17);
    var ring : i32[289] = i32[289];
    let slot : i32 = view.wrap(seed - 100) * 17 + view.wrap(seed);
    ring[slot] = 1;
    return 0;
}

fn main() : i32 {
    return probe();
}
"#;

/// Whether the named function's summary holds for any argument.
fn is_unconditional(program: &HirProgram, function: &str) -> bool {
    summary(program, function).is_some_and(|bound| bound.premise == Interval::top())
}

#[test]
fn test_method_whose_result_reads_a_receiver_field_is_not_summarised_unconditionally() {
    let program = analyze_code(FIELD_CORRECTED_WRAP).expect("the fixture compiles");
    assert!(
        !is_unconditional(&program, "RingView.wrap"),
        "a field reads ⊤, so a result that adds one holds only under a premise on the argument"
    );
}

#[test]
fn test_method_whose_result_reads_a_receiver_field_keeps_the_ring_guard() {
    let program = analyze_code(FIELD_CORRECTED_WRAP).expect("the fixture compiles");
    assert_eq!(
        index_guards(&program, "probe"),
        vec![BoundsCheckPolicy::Checked]
    );
}

/// Two classes whose method of one name is the folded wrap in one and the
/// field-corrected one in the other.
const SAME_NAME_TWO_CLASSES: &str = r#"
class Folded {
    pub(file) span : i32;

    constructor(span : i32) {
        self.span = span;
    }

    pub fn wrap(self, v : i32) : i32 {
        var m : i32 = v - (v / 17) * 17;
        if (m < 0) {
            m += 17;
        }
        return m;
    }
}

class Loose {
    pub(file) span : i32;

    constructor(span : i32) {
        self.span = span;
    }

    pub fn wrap(self, v : i32) : i32 {
        var m : i32 = v - (v / 17) * 17;
        if (m < 0) {
            m += self.span;
        }
        return m;
    }
}

fn probe() : i32 {
    let seed : i32 = "@".byteAt(0);
    let folded : Folded = new Folded(17);
    let loose : Loose = new Loose(17);
    var first : i32[17] = i32[17];
    var second : i32[17] = i32[17];
    first[folded.wrap(seed - 100)] = 1;
    second[loose.wrap(seed - 100)] = 1;
    return 0;
}

fn main() : i32 {
    return probe();
}
"#;

#[test]
fn test_same_named_methods_of_two_classes_are_summarised_apart() {
    let program = analyze_code(SAME_NAME_TWO_CLASSES).expect("the fixture compiles");
    assert!(is_unconditional(&program, "Folded.wrap"));
    assert!(!is_unconditional(&program, "Loose.wrap"));
}

#[test]
fn test_same_named_methods_of_two_classes_guard_only_the_unbounded_one() {
    let program = analyze_code(SAME_NAME_TWO_CLASSES).expect("the fixture compiles");
    assert_eq!(
        index_guards(&program, "probe"),
        vec![BoundsCheckPolicy::Elided, BoundsCheckPolicy::Checked]
    );
}

/// Methods that call themselves, directly and through each other.
const RECURSIVE_METHODS: &str = r#"
class Walker {
    pub(file) step : i32;

    constructor(step : i32) {
        self.step = step;
    }

    pub fn depth(self, n : i32) : i32 {
        if (n <= 0) {
            return 0;
        }
        return self.depth(n - 1) + 1;
    }

    pub fn ping(self, n : i32) : i32 {
        if (n <= 0) {
            return 0;
        }
        return self.pong(n - 1) + 1;
    }

    pub fn pong(self, n : i32) : i32 {
        if (n <= 0) {
            return 0;
        }
        return self.ping(n - 1) + 1;
    }
}

fn main() : i32 {
    let walker : Walker = new Walker(1);
    return walker.depth(3) + walker.ping(3);
}
"#;

#[test]
fn test_recursive_methods_are_never_summarised_from_their_own_summary() {
    let program = analyze_code(RECURSIVE_METHODS).expect("the fixture compiles");
    for name in ["Walker.depth", "Walker.ping", "Walker.pong"] {
        assert!(
            summary(&program, name).is_none(),
            "{name} returns its own result plus one, which no bound assumed of itself may cap"
        );
    }
}

/// A mixer whose result is only bounded for a non-negative seed.
const CONDITIONAL_MIXER: &str = r#"
class Mixer {
    pub(file) salt : i64;

    constructor(salt : i64) {
        self.salt = salt;
    }

    pub fn mix(self, s : i64) : i64 {
        let scaled : i64 = s * 48271;
        return scaled % 65521;
    }
}

fn main() : i32 {
    let mixer : Mixer = new Mixer(1);
    let s : i64 = mixer.mix("@".byteAt(0) as i64);
    if (s < 0) { return 1; }
    return 0;
}
"#;

#[test]
fn test_method_bounded_only_for_a_nonneg_argument_keeps_its_premise() {
    let program = analyze_code(CONDITIONAL_MIXER).expect("the fixture compiles");
    let bound = summary(&program, "Mixer.mix").expect("the mixer must be summarised");
    assert_eq!(
        bound.premise,
        Interval::range(0, 65520),
        "for any seed the remainder is [-65520, 65520], which would lose the sign"
    );
    assert_eq!(bound.result, Interval::range(0, 65520));
}

/// A parameter overwritten before it is read. The entry interval a caller proves
/// for `v` says nothing about the value the body returns.
const REWRITTEN_PARAMETER: &str = r#"
class Shifter {
    pub(file) k : i32;

    constructor(k : i32) {
        self.k = k;
    }

    pub fn shifted(self, v : i32) : i32 {
        var curV = v;
        curV = curV - 4;
        return curV % 8;
    }
}

fn shifted(v : i32) : i32 {
    var curV = v;
    curV = curV - 4;
    return curV % 8;
}

fn plain(v : i32) : i32 {
    let w : i32 = v;
    return w % 8;
}

fn probe() : i32 {
    let seed : i32 = "@".byteAt(0);
    let k : i32 = (seed & 3) + 4;
    let sh : Shifter = new Shifter(0);
    var ring : i32[8] = i32[8];
    ring[shifted(k)] = 1;
    ring[sh.shifted(k)] = 2;
    ring[plain(k)] = 3;
    return 0;
}

fn main() : i32 {
    return probe();
}
"#;

#[test]
fn test_rewritten_parameter_is_not_read_at_its_entry_interval() {
    let program = analyze_code(REWRITTEN_PARAMETER).expect("the fixture compiles");
    for name in ["shifted", "Shifter.shifted"] {
        if let Some(bound) = summary(&program, name) {
            assert!(
                !bound.result.le(Interval::range(0, 7)),
                "{name}: `v - 4` is negative for v < 4, so [0, 7] is not a bound; got {:?}",
                bound.result
            );
        }
    }
}

#[test]
fn test_rewritten_parameter_keeps_the_guard_its_untouched_twin_loses() {
    let program = analyze_code(REWRITTEN_PARAMETER).expect("the fixture compiles");
    assert_eq!(
        index_guards(&program, "probe"),
        vec![
            BoundsCheckPolicy::Checked,
            BoundsCheckPolicy::Checked,
            BoundsCheckPolicy::Elided
        ],
        "the two functions that rewrite `v` keep their guard; `plain`, which only reads it, loses its"
    );
}
