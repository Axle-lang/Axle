//! The interprocedural proof on real front-end programs, and against the
//! round-by-round proof it replaces a nest of fixpoints with.

use axle_hir_core::verdict::PointerNullability;

use axle_hir::program::HirProgram;

use axle_sema_kernel::dataflow::refine_greatest_fixpoint_batch;

use super::super::body_reading::BodyReading;
use super::super::param_slots::AskedSlots;
use super::ProvenParams;
use crate::tests::{analyze_code, analyze_code_recovering};

fn param_of(program: &HirProgram, function: &str) -> PointerNullability {
    program
        .functions
        .iter()
        .find(|f| f.name == function)
        .unwrap_or_else(|| panic!("no function named {function}"))
        .params[0]
        .nullability
}

const CELL: &str = "class Cell {\n\
    pub(file) n : i32;\n\
    constructor(v : i32) { self.n = v; }\n\
}\n";

/// Every call passes a fresh allocation: the parameter is proven.
#[test]
fn test_param_nullability_fresh_argument_at_every_site_is_non_null() {
    let src = format!(
        "{CELL}fn read(c : Shared<Cell>) : i32 {{ return c.n; }}\n\
         fn main() : i32 {{\n\
             var a : Shared<Cell> = share new Cell(3);\n\
             return read(a) + read(share new Cell(4));\n\
         }}\n"
    );
    let program = analyze_code(&src).expect("the fixture compiles");
    assert_eq!(param_of(&program, "read"), PointerNullability::NonNull);
}

/// One call passes an element read out of an array: the slot may be one
/// nothing wrote, so the parameter stays `MaybeNull`.
#[test]
fn test_param_nullability_element_argument_at_one_site_is_maybe_null() {
    let src = format!(
        "{CELL}fn read(c : Shared<Cell>) : i32 {{ return c.n; }}\n\
         fn main() : i32 {{\n\
             let cells : Shared<Cell>[] = [share new Cell(1)];\n\
             var a : Shared<Cell> = share new Cell(3);\n\
             return read(a) + read(cells[0]);\n\
         }}\n"
    );
    let program = analyze_code(&src).expect("the fixture compiles");
    assert_eq!(param_of(&program, "read"), PointerNullability::MaybeNull);
}

/// `walk` passes its own parameter to its recursive call, and only `main`
/// enters it, with a fresh allocation. The self-call backs the parameter as
/// far as the outer call does, so the greatest fixed point keeps it non-null.
/// The call is not in tail position, so the loop rewrite does not remove it.
#[test]
fn test_param_nullability_recursive_call_backs_the_parameter_it_passes_on() {
    let src = format!(
        "{CELL}fn walk(c : Shared<Cell>, n : i32) : i32 {{\n\
             if (n == 0) {{ return c.n; }}\n\
             return walk(c, n - 1) + 1;\n\
         }}\n\
         fn main() : i32 {{ return walk(share new Cell(3), 4); }}\n"
    );
    let program = analyze_code(&src).expect("the fixture compiles");
    assert_eq!(param_of(&program, "walk"), PointerNullability::NonNull);
}

/// `relay` forwards its parameter to `read`, and `main` enters `relay` with
/// an element read out of an array. What `relay` passes on is therefore
/// MaybeNull, and `read` must stay MaybeNull though its only caller is
/// `relay`.
#[test]
fn test_param_nullability_forwarded_maybe_null_argument_keeps_callee_maybe_null() {
    let src = format!(
        "{CELL}fn read(c : Shared<Cell>) : i32 {{ return c.n; }}\n\
         fn relay(c : Shared<Cell>) : i32 {{ return read(c); }}\n\
         fn main() : i32 {{\n\
             let cells : Shared<Cell>[] = [share new Cell(1)];\n\
             return relay(cells[0]);\n\
         }}\n"
    );
    let program = analyze_code(&src).expect("the fixture compiles");
    assert_eq!(param_of(&program, "read"), PointerNullability::MaybeNull);
}

/// The twin: the same relay entered with a fresh allocation proves `read`
/// non-null through the forwarded parameter.
#[test]
fn test_param_nullability_forwarded_fresh_argument_makes_callee_non_null() {
    let src = format!(
        "{CELL}fn read(c : Shared<Cell>) : i32 {{ return c.n; }}\n\
         fn relay(c : Shared<Cell>) : i32 {{ return read(c); }}\n\
         fn main() : i32 {{ return relay(share new Cell(2)); }}\n"
    );
    let program = analyze_code(&src).expect("the fixture compiles");
    assert_eq!(param_of(&program, "read"), PointerNullability::NonNull);
}

fn readings(program: &HirProgram) -> Vec<BodyReading> {
    program
        .functions
        .iter()
        .map(|f| BodyReading::of(&f.body))
        .collect()
}

/// A parameter slot: the function's position and the parameter's.
#[derive(Clone, Copy)]
struct Slot {
    function: usize,
    param: usize,
}

fn asked_slots(asked: &AskedSlots) -> Vec<Slot> {
    let mut slots = Vec::new();
    for (function, flags) in asked.rows().iter().enumerate() {
        for (param, is_asked) in flags.iter().enumerate() {
            if *is_asked {
                slots.push(Slot { function, param });
            }
        }
    }
    slots
}

fn proof_of(program: &HirProgram, slots: &[Slot], kept: &[bool]) -> ProvenParams {
    let mut rows: Vec<Vec<bool>> = program
        .functions
        .iter()
        .map(|f| vec![false; f.params.len()])
        .collect();
    for (slot, is_kept) in slots.iter().zip(kept) {
        if *is_kept {
            rows[slot.function][slot.param] = true;
        }
    }
    ProvenParams { rows }
}

/// Whether every call site of `program` backs each of `slots`, each frame
/// re-proven under `assumed`. A slot no site votes on is not backed.
fn backed_under(
    program: &HirProgram,
    bodies: &[BodyReading],
    slots: &[Slot],
    assumed: &ProvenParams,
) -> Vec<bool> {
    let mut votes: Vec<Option<bool>> = vec![None; slots.len()];
    for (position, (f, body)) in program.functions.iter().zip(bodies).enumerate() {
        let params = assumed.of_function(position, f);
        let locals = body.non_null_locals(&params);
        for call in &body.calls {
            for (vote, slot) in votes.iter_mut().zip(slots) {
                if program.functions[slot.function].id != call.callee {
                    continue;
                }
                let passed = call.args.get(slot.param);
                let backed = passed.is_some_and(|needs| needs.met_by(&locals, &params));
                *vote.get_or_insert(true) &= backed;
            }
        }
    }
    votes
        .into_iter()
        .map(|vote| vote.unwrap_or(false))
        .collect()
}

/// The same proof by rounds: every asked slot assumed, a slot dropped when a
/// site fails it, until a round drops nothing. Slower, and independent of the
/// one-system solve.
fn proven_by_rounds(program: &HirProgram) -> ProvenParams {
    let bodies = readings(program);
    let slots = asked_slots(&AskedSlots::of(program, &bodies));
    let kept = refine_greatest_fixpoint_batch(slots.len(), |active| {
        backed_under(program, &bodies, &slots, &proof_of(program, &slots, active))
    });
    proof_of(program, &slots, &kept)
}

/// Call shapes that make the two solves work for their answer: a relay
/// through a local, one maybe-null site poisoning a chain, recursion,
/// mutual recursion, and two slots of one callee with different fates.
const ORACLE_PROGRAMS: [&str; 5] = [
    "fn read(c : Shared<Cell>) : i32 { return c.n; }\n\
     fn relay(c : Shared<Cell>) : i32 { let k = c; return read(k); }\n\
     fn main() : i32 { return relay(share new Cell(2)); }\n",
    "fn read(c : Shared<Cell>) : i32 { return c.n; }\n\
     fn relay(c : Shared<Cell>) : i32 { return read(c); }\n\
     fn main() : i32 {\n\
         let cells : Shared<Cell>[] = [share new Cell(1)];\n\
         return relay(cells[0]) + relay(share new Cell(2));\n\
     }\n",
    "fn walk(c : Shared<Cell>, n : i32) : i32 {\n\
         if (n == 0) { return c.n; }\n\
         return walk(c, n - 1) + 1;\n\
     }\n\
     fn main() : i32 { return walk(share new Cell(3), 4); }\n",
    "fn ping(c : Shared<Cell>, n : i32) : i32 {\n\
         if (n == 0) { return c.n; }\n\
         return pong(c, n - 1) + 1;\n\
     }\n\
     fn pong(c : Shared<Cell>, n : i32) : i32 {\n\
         if (n == 0) { return c.n; }\n\
         return ping(c, n - 1) + 1;\n\
     }\n\
     fn main() : i32 { return ping(share new Cell(3), 4); }\n",
    "fn read(c : Shared<Cell>) : i32 { return c.n; }\n\
     fn first(a : Shared<Cell>, b : Shared<Cell>) : i32 { return read(a) + b.n; }\n\
     fn main() : i32 {\n\
         let cells : Shared<Cell>[] = [share new Cell(1)];\n\
         return first(share new Cell(5), cells[0]);\n\
     }\n",
];

fn count(rows: &[Vec<bool>]) -> usize {
    rows.iter().flatten().filter(|flag| **flag).count()
}

#[test]
fn test_proven_params_one_system_agrees_with_the_round_by_round_proof() {
    let mut proven_somewhere = false;
    let mut refused_somewhere = false;
    for source in ORACLE_PROGRAMS {
        let program = analyze_code(&format!("{CELL}{source}")).expect("the fixture compiles");
        let bodies = readings(&program);
        let asked = count(AskedSlots::of(&program, &bodies).rows());
        let solved = ProvenParams::of(&program, &bodies);
        assert_eq!(solved, proven_by_rounds(&program), "{source}");
        proven_somewhere |= count(&solved.rows) > 0;
        refused_somewhere |= count(&solved.rows) < asked;
    }
    assert!(proven_somewhere, "no program proved a slot");
    assert!(refused_somewhere, "no program refused an asked slot");
}

/// A library build sees none of its callers: no slot is asked, whatever the
/// call sites it happens to hold prove.
#[test]
fn test_asked_slots_without_an_entry_point_ask_nothing() {
    let src = format!(
        "{CELL}fn read(c : Shared<Cell>) : i32 {{ return c.n; }}\n\
         fn user() : i32 {{ return read(share new Cell(4)); }}\n"
    );
    let (program, _missing_entry) = analyze_code_recovering(&src);
    let bodies = readings(&program);
    assert_eq!(count(AskedSlots::of(&program, &bodies).rows()), 0);
    assert_eq!(count(&ProvenParams::of(&program, &bodies).rows), 0);
}
