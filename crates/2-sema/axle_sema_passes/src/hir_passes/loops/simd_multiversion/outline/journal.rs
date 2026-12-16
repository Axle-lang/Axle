//! The decision journal's record of each hot loop: moved into a function of its
//! own, or kept where it is and for which premise.
//!
//! Entry: the verdict of one admission, with the function and the reason the
//! loop is hot. Exit: one line under `Subject::HotLoopMove`, filed against the
//! loop's anchor node, so `axle_why` on a function answers "why does this loop
//! pay a switch every pass" in the body's own names. A loop that rides its
//! function's whole copy files nothing: nothing was decided about it.

use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::stamp::Reason;

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use super::select::HotBecause;
use super::stays::LoopStays;
use crate::hir_passes::loops::simd_multiversion::copyable::Candidate;
use crate::hir_passes::loops::simd_multiversion::PASS_LABEL;

impl HotBecause {
    /// Why the loop is hot, in the program's names.
    fn describe(self, program: &HirProgram) -> String {
        match self {
            HotBecause::FloatLanes => {
                "the vectoriser rewrites it on float lanes at the copy's level".to_string()
            }
            HotBecause::WideWork => {
                "it holds a vector of 256 bits or more, or an exact `fma`".to_string()
            }
            HotBecause::CallsAnEntry(callee) => {
                let name = program
                    .functions
                    .get(callee.index())
                    .map_or("<unnamed>", |f| f.name.as_str());
                format!("it calls `{name}`, which a switch enters, on every iteration")
            }
        }
    }
}

/// The outcome of applying the move of the loop at `anchor` of the function at
/// `index`: the new function when it was cut out, the failure to take it
/// otherwise.
pub(super) fn file_applied(
    program: &HirProgram,
    index: usize,
    anchor: HirNodeId,
    because: HotBecause,
    moved_into: Option<FunctionId>,
) {
    let Some(f) = program.functions.get(index) else {
        return;
    };
    match moved_into {
        Some(callee) => file_moved(
            program,
            f.id,
            anchor,
            because,
            &program.function(callee).name,
        ),
        None => file_stays(program, f, anchor, because, &LoopStays::CannotBeTaken),
    }
}

/// The loop at `anchor` of `f` moved into `moved_into`.
fn file_moved(
    program: &HirProgram,
    f: FunctionId,
    anchor: HirNodeId,
    because: HotBecause,
    moved_into: &str,
) {
    record(|| {
        Decision {
        pass: PASS_LABEL,
        function: Some(f),
        node: Some(anchor),
        subject: Subject::HotLoopMove,
        outcome: Outcome::Applied(Reason::HotLoopLeftForACopy),
        detail: format!(
            "the loop is hot because {}; it moved into `{moved_into}`, which alone is entered by a switch",
            because.describe(program)
        ),
    }
    });
}

/// The loop at `anchor` of `f` stays, for the premise `stays` names.
pub(super) fn file_stays(
    program: &HirProgram,
    f: &HirFunction,
    anchor: HirNodeId,
    because: HotBecause,
    stays: &LoopStays,
) {
    record(|| Decision {
        pass: PASS_LABEL,
        function: Some(f.id),
        node: Some(anchor),
        subject: Subject::HotLoopMove,
        outcome: Outcome::Declined(Blocker::HotLoopCannotLeave),
        detail: format!(
            "the loop is hot because {}, and stays in `{}`: {}; {}",
            because.describe(program),
            f.name,
            stays.describe(f),
            whole_function(program, f),
        ),
    });
}

/// What the whole function can do instead of the loop leaving it.
fn whole_function(program: &HirProgram, f: &HirFunction) -> String {
    match (Candidate { program, f }).refusal() {
        Some(clause) => format!(
            "the function cannot be copied whole either: {}",
            clause.describe()
        ),
        None => "the function could be copied whole, but holds more than this loop".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use axle_sema_decisions::{Decision, Outcome};

    use super::*;
    use crate::hir_passes::loops::simd_multiversion::tests::{journalled, OUTER_VECTOR_TEMPLATE};

    fn loop_lines(log: &[Decision]) -> Vec<&Decision> {
        log.iter()
            .filter(|d| d.subject == Subject::HotLoopMove)
            .collect()
    }

    /// A loop that leaves says so, and names the function it entered.
    #[test]
    fn test_file_moved_loop_names_the_function_it_moved_into() {
        let src = OUTER_VECTOR_TEMPLATE.replace(
            "SETUP",
            "let half : f32 = k * (0.5 as f32);\n    let kk : f32x8 = f32x8.splat(half);",
        );
        let (_, log) = journalled(&src);
        let lines = loop_lines(&log);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(
            lines[0].outcome,
            Outcome::Applied(Reason::HotLoopLeftForACopy)
        );
        assert!(
            lines[0].node.is_some(),
            "the line is filed against the loop"
        );
        assert!(
            lines[0].detail.contains("`post$loop0`"),
            "{}",
            lines[0].detail
        );
    }

    /// A loop that stays names the vector that keeps it and the clause that
    /// keeps its function from being copied whole.
    #[test]
    fn test_file_stays_loop_reading_a_loaded_vector_names_it_and_the_function_clause() {
        let src = OUTER_VECTOR_TEMPLATE.replace("SETUP", "let kk : f32x8 = f32x8.load(src, 0);");
        let (_, log) = journalled(&src);
        let lines = loop_lines(&log);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(
            lines[0].outcome,
            Outcome::Declined(Blocker::HotLoopCannotLeave)
        );
        assert!(lines[0].detail.contains("`kk`"), "{}", lines[0].detail);
        assert!(
            lines[0].detail.contains("wider than 128 bits"),
            "{}",
            lines[0].detail
        );
        assert!(lines[0].detail.contains("may throw"), "{}", lines[0].detail);
    }

    /// Several outer scalars assigned whole cannot come back through one
    /// return: the line counts and names them.
    #[test]
    fn test_file_stays_loop_assigning_several_outer_scalars_names_each() {
        let src = "
exception Bad {
    constructor(message : string) {
        super(message);
    }
}

fn post(src : f32[], n : i32, k : f32) : f32 ! Bad {
    if (n < 0) { throw Bad(\"negative\"); }
    let kk : f32x8 = f32x8.splat(k);
    var left : f32 = 0.0;
    var right : f32 = 0.0;
    var i : i32 = 0;
    while (i + 8 <= n) {
        let v : f32x8 = f32x8.load(src, i).fma(kk, kk);
        left += v[0];
        right += v[1];
        i = i + 8;
    }
    return left + right;
}

fn main() : i32 {
    let src : f32[] = new f32[16];
    var result : i32 = 0;
    try {
        post(src, 16, 2.0);
    } catch e : Bad {
        result = 1;
    }
    return result;
}
";
        let (_, log) = journalled(src);
        let lines = loop_lines(&log);
        assert_eq!(lines.len(), 1, "{lines:?}");
        let detail = &lines[0].detail;
        assert!(detail.contains("outer locals whole"), "{detail}");
        for name in ["`left`", "`right`", "`i`"] {
            assert!(detail.contains(name), "{name} in {detail}");
        }
    }
}
