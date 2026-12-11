//! Pure counters over the text of one emitted LLVM module.
//!
//! Entry: the module text `emit_ir` returns. Exit: the number of bounds-trap
//! call sites and of instructions in function bodies. Nothing here compiles or
//! reads a file, so the counting rules are testable without a pipeline.
//!
//! Why `unproven_reads` counts `ifx.then` blocks and `get` calls rather than
//! compares: a raw `icmp` also comes from unrelated code (a loop test, a null
//! check on an allocation) and from the kept `ArrayList` bodies, so a pair can tie
//! or invert. After `accessor_coalesce` an undischarged `get(i) ?? d` is a ternary,
//! and `lower_diamond` is the only emitter of an `ifx.then` block.

use axle_common::abi::symbol;

use axle_codegen_lowering::labels;

use super::support::call_needle;

/// What the IR floor compares for one module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct IrCounts {
    /// `call` / `invoke` sites of the bounds-trap symbol, outside `declare` lines.
    pub traps: usize,
    /// Instructions inside `define` bodies.
    pub instructions: usize,
}

impl IrCounts {
    /// Counts both figures of `ir` in one place so they share a definition of
    /// "a line of this module".
    pub(crate) fn of(ir: &str) -> Self {
        Self {
            traps: bounds_traps(ir),
            instructions: instructions(ir),
        }
    }
}

fn bounds_traps(ir: &str) -> usize {
    let needle = call_needle(symbol::PANIC_OOB);
    ir.lines()
        .filter(|line| !line.starts_with("declare"))
        .filter(|line| line.contains("call ") || line.contains("invoke "))
        .filter(|line| line.contains(&needle))
        .count()
}

fn instructions(ir: &str) -> usize {
    body_lines(ir).filter(|line| opcode(line).is_some()).count()
}

/// The lines between a `define` and its closing brace, across every function.
fn body_lines(ir: &str) -> impl Iterator<Item = &str> {
    let mut inside_function = false;
    ir.lines().filter(move |line| {
        if line.starts_with("define ") {
            inside_function = true;
            false
        } else if *line == "}" {
            inside_function = false;
            false
        } else {
            inside_function
        }
    })
}

/// First tokens that open an indented line without being an opcode: the
/// continuation lines of a `switch` or `indirectbr` and the clauses of a
/// `landingpad`.
const CONTINUATION_LEADERS: &[&str] = &["cleanup", "catch", "filter", "label"];

/// The opcode an instruction line opens with, once a `%name = ` result binding is
/// skipped; `None` for a label, a comment or a continuation line.
fn opcode(line: &str) -> Option<&str> {
    let body = line.trim_start();
    if body.len() == line.len() {
        return None;
    }
    let body = if body.starts_with('%') {
        body.split_once(" = ").map_or(body, |(_, rest)| rest)
    } else {
        body
    };
    let token = body.split_whitespace().next()?;
    let is_opcode = token.starts_with(|c: char| c.is_ascii_lowercase())
        && !CONTINUATION_LEADERS.contains(&token)
        && !is_integer_type(token);
    is_opcode.then_some(token)
}

/// Whether `line` opens a basic block of the `then` arm of a ternary.
///
/// The label may carry a numeric suffix and a trailing `; preds = …` comment.
fn opens_ternary_then_block(line: &str) -> bool {
    let head = line.split(';').next().unwrap_or(line).trim_end();
    head.strip_suffix(':')
        .and_then(|label| label.strip_prefix(labels::LL_IFX_THEN))
        .is_some_and(|suffix| {
            suffix
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
        })
}

/// Calls or invokes of an `ArrayList` accessor whose flattened name ends in
/// `accessor` (`"get"`, `"set"`).
///
/// The callee is recognised by its flattened name rather than its mangling, so
/// the count survives a change of how a monomorphised method is spelt; a control
/// that keeps its call with a non-zero count is what proves the recognition still
/// matches.
pub(crate) fn accessor_calls(ir: &str, accessor: &str) -> usize {
    ir.lines()
        .filter(|line| !line.starts_with("declare"))
        .filter(|line| line.contains("call ") || line.contains("invoke "))
        .filter_map(flat_callee)
        .filter(|flat| flat.contains("arraylist") && flat.ends_with(accessor))
        .count()
}

/// The callee of a call line, lowercased with every non-alphanumeric dropped.
fn flat_callee(line: &str) -> Option<String> {
    let callee = line.split('@').nth(1)?.split('(').next()?;
    Some(
        callee
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase(),
    )
}

/// Bounded reads in `ir` that no proof discharged: the `then` blocks of the
/// ternaries an undischarged `get(i) ?? d` is opened into, plus the calls to a
/// `get` kept because an operand could not be evaluated twice.
///
/// A discharged read is a bare load, neither a block nor a call. Pass one
/// function's body ([`super::support::function_body`]) whenever the rest of the module can
/// hold a ternary of its own; the linked stdlib does.
pub(crate) fn unproven_reads(ir: &str) -> usize {
    let then_blocks = body_lines(ir)
        .filter(|line| opens_ternary_then_block(line))
        .count();
    then_blocks + accessor_calls(ir, "get")
}

/// Signed compares of a value against the constant zero in one function body —
/// the `index < 0` half of an accessor's guard. A loop bound or an upper-range
/// compare names a register on its right, so it is not counted.
pub(crate) fn compares_below_zero(body: &str) -> usize {
    body.lines()
        .filter(|line| opcode(line) == Some("icmp"))
        .filter(|line| line.contains(" slt ") && line.trim_end().ends_with(", 0"))
        .count()
}

/// Tagged scalar aggregates (`{ i1, iN }`) the text mentions — the nullable box a
/// `T | null` read builds. Scope it to one function by passing that function's
/// body.
pub(crate) fn nullable_boxes(body: &str) -> usize {
    body.matches("{ i1, i64 }").count() + body.matches("{ i1, i32 }").count()
}

/// `i32`, `i64`, …: how a `switch` case line begins.
fn is_integer_type(token: &str) -> bool {
    token
        .strip_prefix('i')
        .is_some_and(|width| !width.is_empty() && width.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use crate::support::function_body;

    use super::*;

    const MODULE: &str = "\
declare void @axle_panic_oob(i64, i64)

define void @f(i32 %n) {
entry:
  %a = add i32 %n, 2
  call void @axle_panic_oob(i64 1, i64 2)
  switch i32 %a, label %done [
    i32 1, label %one
    i32 2, label %done
  ]
one:
  %r = invoke i32 @g() to label %done unwind label %lp
lp:
  %l = landingpad { ptr, i32 }
          cleanup
          catch ptr @t
  ; a comment
  invoke void @axle_panic_oob(i64 3, i64 4) to label %done unwind label %lp
done:
  tail call void @h()
  ret void
}

!0 = !{i32 1, !\"x\"}
";

    #[test]
    fn test_counts_traps_skip_declares_and_include_invokes() {
        assert_eq!(IrCounts::of(MODULE).traps, 2);
    }

    #[test]
    fn test_counts_instructions_skip_switch_cases_clauses_labels_and_comments() {
        // add, call, switch, invoke, landingpad, invoke, tail call, ret.
        assert_eq!(IrCounts::of(MODULE).instructions, 8);
    }

    #[test]
    fn test_counts_ignore_text_outside_function_bodies() {
        let ir = "declare i32 @x()\n!0 = !{}\n  add i32 1, 2\n";
        assert_eq!(IrCounts::of(ir).instructions, 0);
    }

    const READER: &str = "\
declare i64 @ArrayList_i64_get(ptr, i32)

define i64 @read(ptr %h, i32 %i) {
entry:
  %len = load i64, ptr %h
  %wide = sext i32 %i to i64
  %low = icmp slt i32 %i, 0
  %high = icmp sge i64 %wide, %len
  %out = or i1 %low, %high
  %kept = invoke i64 @ArrayList_i64_get(ptr %h, i32 %i) to label %done unwind label %lp
  %again = call i64 @ArrayList_i64_get(ptr %h, i32 %i)
  %box = alloca { i1, i64 }
  ret i64 %kept
}
";

    #[test]
    fn test_accessor_calls_include_invokes_and_skip_declares() {
        assert_eq!(accessor_calls(READER, "get"), 2);
        assert_eq!(accessor_calls(READER, "set"), 0);
    }

    const TERNARY_READER: &str = "\
declare i64 @ArrayList_i64_get(ptr, i32)

define i64 @opened(ptr %h, i1 %c) {
entry:
  %low = icmp slt i32 0, 1
  br i1 %c, label %ifx.then, label %ifx.else
ifx.then:                                         ; preds = %entry
  br label %ifx.merge
ifx.then12:
  br label %ifx.merge
ifx.else:
  br label %ifx.merge
ifx.merge:
  ret i64 0
}

define i64 @other(i1 %c) {
entry:
  br i1 %c, label %ifx.then, label %ifx.else
ifx.then:
  ret i64 1
ifx.else:
  ret i64 2
}
";

    #[test]
    fn test_unproven_reads_count_then_blocks_and_kept_get_calls() {
        // Two `then` blocks per function; the `icmp` and the `ifx.else` do not count.
        assert_eq!(unproven_reads(TERNARY_READER), 3);
        // The invoke and the call to `get`; the `declare` line is not a site.
        assert_eq!(unproven_reads(READER), 2);
    }

    #[test]
    fn test_unproven_reads_of_a_discharged_read_is_zero() {
        let discharged = "define i64 @read(ptr %p) {\n  %v = load i64, ptr %p\n  ret i64 %v\n}\n";
        assert_eq!(unproven_reads(discharged), 0);
        let compare_only = "define i1 @f(i32 %n) {\n  %x = icmp slt i32 %n, 0\n  ret i1 %x\n}\n";
        assert_eq!(unproven_reads(compare_only), 0);
    }

    #[test]
    fn test_unproven_reads_scoped_to_one_function_ignores_the_others() {
        let opened = function_body(TERNARY_READER, "opened");
        assert_eq!(unproven_reads(opened), 2);
        let other = function_body(TERNARY_READER, "other");
        assert_eq!(unproven_reads(other), 1);
    }

    #[test]
    fn test_compares_below_zero_count_only_a_zero_right_operand() {
        assert_eq!(compares_below_zero(READER), 1);
        let loop_bound = "  %c = icmp slt i32 %i, %n\n  %d = icmp sge i64 %w, 0\n";
        assert_eq!(compares_below_zero(loop_bound), 0);
    }

    #[test]
    fn test_nullable_boxes_count_both_widths() {
        assert_eq!(nullable_boxes(READER), 1);
        assert_eq!(nullable_boxes("{ i1, i32 } { i1, i64 } { i1, i8 }"), 2);
    }

    #[test]
    fn test_counts_symbol_prefix_is_not_a_trap() {
        let ir = "define void @f() {\n  call void @axle_panic_oob_other()\n}\n";
        assert_eq!(IrCounts::of(ir).traps, 0);
    }
}
