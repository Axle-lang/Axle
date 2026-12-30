//! A base constructor that throws, run by `super(…)`: the derived constructor stops there,
//! and what it owned is released once.
//!
//! Each program builds the object twice. The first base raises, so `log.ran` must stay at
//! zero; the second does not, so every release of the normal path is counted too.

use axle_codegen::OptLevel;

use super::alloc_stats::tally_at;

/// The classes every case is written with. `Base` keeps what it builds after the raise, so
/// a derived constructor that goes on reads a field nobody assigned.
const CLASSES: &str = r#"
class Log { pub ran : i32; pub left : i32; Log() { self.ran = 0; self.left = 0; } }
class Part { pub v : i32; Part(v : i32) { self.v = v; } }
class Loud { pub v : i32; Loud(v : i32) { self.v = v; } drop() { self.v = 0; } }
@inline(never) fn checked(k : i32) : i32 ! Exception {
    if (k < 0) { throw Exception("negative"); }
    return k;
}
class Base { pub part : Part; Base(k : i32) ! Exception { let v = checked(k); self.part = new Part(v); } }
class Keeper {
    pub kept : Part;
    pub part : Part;
    Keeper(own kept : Part, k : i32) ! Exception {
        self.kept = kept;
        let v = checked(k);
        self.part = new Part(v);
    }
}
class Holder {
    pub held : Shared<Part>;
    pub part : Part;
    Holder(own held : Shared<Part>, k : i32) ! Exception {
        self.held = held;
        let v = checked(k);
        self.part = new Part(v);
    }
}
"#;

/// One derived class, and what is built around it.
struct Case {
    name: &'static str,
    /// `Derived`, with a constructor `(k : i32, mut log : Log)`.
    derived: &'static str,
}

impl Case {
    /// The program, whose `build` runs `body` and answers 9 when the exception is caught.
    fn program(&self, body: &str) -> String {
        format!(
            r#"{CLASSES}
{derived}
@inline(never) fn build(k : i32, mut log : Log) : i32 {{
    try {{ {body} }}
    catch e : Exception {{ return 9; }}
}}
fn main() : i32 {{
    var log = new Log();
    if (build(-1, mut log) != 9) {{ return 1; }}
    if (log.ran != 0) {{ return 2; }}
    if (build(4, mut log) != 4) {{ return 3; }}
    if (log.ran != 1) {{ return 4; }}
    return 0;
}}
"#,
            derived = self.derived
        )
    }

    /// Runs the program at both levels and requires every allocation released once.
    fn is_balanced(&self, around: &str, body: &str) {
        let source = self.program(body);
        for (level, level_name) in [(OptLevel::O0, "o0"), (OptLevel::O2, "o2")] {
            let tag = format!("super_{}_{around}_{level_name}", self.name);
            let (allocs, frees) = tally_at(&source, &tag, level);
            assert_eq!(allocs, frees, "{tag}: allocations against releases");
        }
    }
}

const CASES: [Case; 12] = [
    Case {
        name: "reads_the_base_field",
        derived: "class Derived extends Base { pub twice : i32;
            Derived(k : i32, mut log : Log) ! Exception { super(k); log.ran += 1; self.twice = self.part.v * 2; } }",
    },
    Case {
        name: "owns_locals",
        derived: "class Derived extends Base { pub sum : i32;
            Derived(k : i32, mut log : Log) ! Exception {
                let a = new Part(1); let b = new Loud(2); let c = share new Part(3);
                super(k);
                log.ran += 1; self.sum = a.v + b.v + c.v; } }",
    },
    Case {
        name: "owns_an_array",
        derived: "class Derived extends Base { pub sum : i32;
            Derived(k : i32, mut log : Log) ! Exception {
                let parts = [new Part(1), new Part(2)];
                super(k);
                log.ran += 1; self.sum = parts[0].v + parts[1].v; } }",
    },
    Case {
        name: "gives_a_local",
        derived: "class Derived extends Keeper {
            Derived(k : i32, mut log : Log) ! Exception {
                let given = new Part(1); let stays = new Part(2);
                super(own given, k);
                log.ran += stays.v - 1; } }",
    },
    Case {
        name: "gives_a_fresh_object",
        derived: "class Derived extends Keeper {
            Derived(k : i32, mut log : Log) ! Exception { super(new Part(1), k); log.ran += 1; } }",
    },
    // The tally leaves shared blocks out: this one says where the constructor stops.
    Case {
        name: "gives_a_count",
        derived: "class Derived extends Holder {
            Derived(k : i32, mut log : Log) ! Exception {
                let shared = share new Part(1);
                super(shared, k);
                log.ran += shared.v; } }",
    },
    Case {
        name: "raises_in_an_argument",
        derived: "class Derived extends Keeper {
            Derived(k : i32, mut log : Log) ! Exception {
                let given = new Part(1);
                super(own given, checked(k));
                log.ran += 1; } }",
    },
    Case {
        name: "three_levels",
        derived: "class Middle extends Base { pub mid : Part;
            Middle(k : i32, mut log : Log) ! Exception {
                let own_local = new Part(5); super(k); log.left += 1; self.mid = new Part(own_local.v); } }
        class Derived extends Middle { pub last : Part;
            Derived(k : i32, mut log : Log) ! Exception {
                let own_local = new Part(6); super(k, mut log); log.ran += 1; self.last = new Part(own_local.v); } }",
    },
    Case {
        name: "writes_a_field_first",
        derived: "class Derived extends Base { pub mine : Part;
            Derived(k : i32, mut log : Log) ! Exception { self.mine = new Part(7); super(k); log.ran += 1; } }",
    },
    Case {
        name: "defers",
        derived: "class Derived extends Base {
            Derived(k : i32, mut log : Log) ! Exception {
                let a = new Part(1);
                defer log.left += a.v;
                super(k);
                log.ran += 1; } }",
    },
    Case {
        name: "the_middle_class_only_forwards",
        derived: "class Middle extends Base { Middle(k : i32) ! Exception { super(k); } }
        class Derived extends Middle {
            Derived(k : i32, mut log : Log) ! Exception { super(k); log.ran += self.part.v - 3; } }",
    },
    Case {
        name: "raises_after_super_too",
        derived: "class Derived extends Base { pub mine : Part;
            Derived(k : i32, mut log : Log) ! Exception {
                let a = new Part(1); super(k); log.ran += 1; self.mine = new Part(checked(k) + a.v); } }",
    },
];

#[test]
fn test_super_raise_stops_the_derived_constructor() {
    for case in &CASES {
        let body = "let d = new Derived(k, mut log); return d.part.v;";
        case.is_balanced("owned", body);
    }
}

#[test]
fn test_super_raise_under_a_shared_object_releases_the_block() {
    for case in &CASES {
        let body = "let d = share new Derived(k, mut log); return d.part.v;";
        case.is_balanced("shared", body);
    }
}

/// The caller owns an object its `finally` reads.
#[test]
fn test_super_raise_crosses_a_finally_of_the_caller() {
    let body = "let around = new Part(1);
        try { let d = new Derived(k, mut log); return d.part.v; }
        finally { log.left += around.v; }";
    for case in &CASES {
        case.is_balanced("finally", body);
    }
}
