//! Layer: L4 — Handlers.
//!
//! Filtered LLVM IR. Codegen produces the `.ll` in memory, then this
//! module answers a query instead of returning the whole module:
//! `summary` (per-function instruction/block counts), `fn:<name>` (one
//! `define` block), `grep:<pattern>` (matching lines with line numbers —
//! the "occurrences" view), or `full` (bounded). The token-economy core.
//!
//! Entry: `render(unit, mode, opt, budget)`.

use serde_json::{json, Value};

use axle_codegen::OptLevel;

use crate::compile::{codegen_fail, Unit};
use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;
use crate::introspect::{clamp, Budget};

/// Emit the IR, then route to the requested view. Codegen failure yields
/// a `DOMAIN` verdict with the codegen diagnostics.
pub fn render(unit: &Unit, mode: &str, opt: OptLevel, budget: &Budget) -> Envelope {
    let ir = match unit.compiler("mcp", opt).compile_hir_to_ir_str(&unit.hir) {
        Ok(ir) => ir,
        Err(errors) => return codegen_fail(&errors, &unit.source),
    };

    if mode.is_empty() || mode == "summary" {
        return summary(&ir);
    }
    if let Some(name) = mode.strip_prefix("fn:") {
        return one_function(&ir, name);
    }
    if let Some(pattern) = mode.strip_prefix("grep:") {
        return grep(&ir, pattern, budget.grep_max);
    }
    if mode == "full" {
        return full(&ir, budget);
    }
    Envelope::new(
        Verdict::Fail,
        format!(
            "unknown llvm mode `{mode}` (expected: summary | fn:<name> | grep:<pattern> | full)"
        ),
    )
    .with_error(ErrorInfo::tool(
        "E_BAD_MODE",
        format!("unknown llvm mode `{mode}`"),
    ))
}

/// A single function's approximate shape from the textual IR.
struct FnIr {
    name: String,
    instructions: usize,
    blocks: usize,
}

/// The `@symbol` a `define` line declares (handles quoted symbols).
fn extract_symbol(line: &str) -> Option<String> {
    let at = line.find('@')?;
    let rest = &line[at + 1..];
    if let Some(stripped) = rest.strip_prefix('"') {
        let end = stripped.find('"')?;
        return Some(stripped[..end].to_string());
    }
    let end = rest
        .find(|c: char| c == '(' || c.is_whitespace())
        .unwrap_or(rest.len());
    Some(rest[..end].to_string())
}

/// A basic-block label sits at column 0 inside a `define` body;
/// instructions are indented.
fn is_label_line(line: &str) -> bool {
    !line.is_empty() && !line.starts_with(' ') && !line.starts_with('\t')
}

/// A `;` line is a comment the IR printer interleaves (value names, block
/// predecessors); it is neither an instruction nor a block.
fn is_comment_line(line: &str) -> bool {
    line.trim_start().starts_with(';')
}

/// A module-level global definition (`@name = …`).
fn is_global_line(line: &str) -> bool {
    line.starts_with('@') && line.contains(" = ")
}

fn scan_functions(ir: &str) -> Vec<FnIr> {
    let mut out = Vec::new();
    let mut current: Option<FnIr> = None;
    for line in ir.lines() {
        if line.starts_with("define") {
            if let Some(f) = current.take() {
                out.push(f);
            }
            current = Some(FnIr {
                name: extract_symbol(line).unwrap_or_default(),
                instructions: 0,
                blocks: 1,
            });
            continue;
        }
        if line == "}" {
            if let Some(f) = current.take() {
                out.push(f);
            }
            continue;
        }
        if let Some(f) = current.as_mut() {
            if line.trim().is_empty() || is_comment_line(line) {
                continue;
            }
            if is_label_line(line) {
                f.blocks += 1;
            } else {
                f.instructions += 1;
            }
        }
    }
    if let Some(f) = current.take() {
        out.push(f);
    }
    out
}

fn summary(ir: &str) -> Envelope {
    let functions = scan_functions(ir);
    let total_lines = ir.lines().count();
    let globals = ir.lines().filter(|l| is_global_line(l)).count();
    let fjson: Vec<Value> = functions
        .iter()
        .map(|f| {
            json!({
                "name": f.name,
                "instructions": f.instructions,
                "blocks": f.blocks,
            })
        })
        .collect();
    Envelope::pass(format!(
        "{} define(s), {total_lines} IR line(s)",
        functions.len()
    ))
    .with_data(json!({
        "functions": fjson,
        "globals": globals,
        "total_lines": total_lines,
    }))
}

/// The `define` block of `name`: the exact symbol when one carries it, else the
/// one symbol that contains it. Several containing symbols are refused with their
/// list, because answering with whichever came first is a function the caller did
/// not name.
fn one_function(ir: &str, name: &str) -> Envelope {
    let lines: Vec<&str> = ir.lines().collect();
    let defines: Vec<(usize, String)> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.starts_with("define"))
        .filter_map(|(at, line)| extract_symbol(line).map(|symbol| (at, symbol)))
        .collect();
    let exact = defines.iter().find(|(_, symbol)| symbol == name);
    let candidates: Vec<&(usize, String)> = defines
        .iter()
        .filter(|(_, symbol)| symbol.contains(name))
        .collect();
    let chosen = match (exact, candidates.as_slice()) {
        (Some(found), _) => found,
        (None, [only]) => *only,
        (None, []) => {
            return Envelope::new(Verdict::Empty, format!("no IR function matches `{name}`"))
        }
        (None, several) => {
            let symbols: Vec<&str> = several.iter().map(|(_, s)| s.as_str()).collect();
            let message = format!(
                "`{name}` matches {} functions, name one exactly: {}",
                symbols.len(),
                symbols.join(", ")
            );
            return Envelope::new(Verdict::Fail, message.clone())
                .with_data(json!({ "candidates": symbols }))
                .with_error(ErrorInfo::tool("E_AMBIGUOUS_FUNCTION", message));
        }
    };
    let (start, symbol) = chosen;
    let end = lines[*start..]
        .iter()
        .position(|line| *line == "}")
        .map_or(lines.len(), |close| start + close + 1);
    let block = lines[*start..end].join("\n");
    Envelope::pass(format!("IR of `{symbol}`"))
        .with_data(json!({ "llvm": block, "symbol": symbol }))
}

fn grep(ir: &str, pattern: &str, grep_max: usize) -> Envelope {
    if pattern.is_empty() {
        return Envelope::new(Verdict::Fail, "empty grep pattern".to_string())
            .with_error(ErrorInfo::tool("E_BAD_MODE", "empty grep pattern"));
    }
    let mut hits: Vec<Value> = Vec::new();
    let mut total = 0usize;
    for (i, line) in ir.lines().enumerate() {
        if line.contains(pattern) {
            total += 1;
            if hits.len() < grep_max {
                hits.push(json!({ "line": i + 1, "text": line.trim_end() }));
            }
        }
    }
    let truncated = total > hits.len();
    let verdict = if total == 0 {
        Verdict::Empty
    } else {
        Verdict::Pass
    };
    let summary = if truncated {
        format!(
            "{total} occurrence(s) of `{pattern}`, {} returned",
            hits.len()
        )
    } else {
        format!("{total} occurrence(s) of `{pattern}`")
    };
    Envelope::new(verdict, summary)
        .with_data(json!({ "pattern": pattern, "matches": hits, "total": total }))
        .truncated(truncated)
}

fn full(ir: &str, budget: &Budget) -> Envelope {
    let (text, truncated) = clamp(ir, budget.full_bytes);
    Envelope::pass(format!("full IR — {} line(s)", ir.lines().count()))
        .with_data(json!({ "llvm": text }))
        .truncated(truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    const IR: &str =
        "define i32 @fib(i32 %n) {\nentry:\n  ; a comment\n  %a = add i32 %n, 1\n  ret i32 %a\n}\n\
define i32 @fib_helper(i32 %n) {\nentry:\n  ret i32 %n\n}\n\
define i32 @lone_one(i32 %n) {\nentry:\n  ret i32 %n\n}\n\
define i32 @lone_two(i32 %n) {\nentry:\n  ret i32 %n\n}\n";

    #[test]
    fn test_one_function_exact_symbol_wins_over_a_longer_containing_one() {
        let env = one_function(IR, "fib");
        assert!(env.verdict == Verdict::Pass);
        assert_eq!(env.summary, "IR of `fib`");
    }

    #[test]
    fn test_one_function_single_containing_symbol_is_accepted() {
        let env = one_function(IR, "helper");
        assert_eq!(env.summary, "IR of `fib_helper`");
    }

    #[test]
    fn test_one_function_several_containing_symbols_are_refused_with_the_list() {
        let env = one_function(IR, "lone");
        assert!(env.is_tool_error());
        assert!(
            env.summary.contains("lone_one") && env.summary.contains("lone_two"),
            "{}",
            env.summary
        );
    }

    #[test]
    fn test_one_function_unknown_name_is_empty() {
        assert!(one_function(IR, "absent").verdict == Verdict::Empty);
    }

    /// A `;` line is not an instruction, so the count is the real instructions.
    #[test]
    fn test_scan_functions_skips_comment_lines() {
        let fib = scan_functions(IR).into_iter().next().expect("one function");
        assert_eq!(fib.instructions, 2);
    }
}
