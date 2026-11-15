//! Capture collection, Stage-1 rejection, and body rewriting for a
//! capturing lambda — the algorithmic core [`super::lambda::check`] drives.
//!
//! - [`scan_captures`] walks a lambda body and records the ordered,
//!   de-duplicated set of enclosing bindings it reads (first-seen order =
//!   environment field order), whether it reads `self`, and whether it
//!   writes a captured binding.
//! - [`reject_capture`] enforces the Stage-1 subset (by-value scalars, no
//!   `self`, no nested capture, no writes) and emits the pointed
//!   diagnostic.
//! - [`rewrite_body_captures`] maps every captured read in the hoisted body
//!   to an [`HirExprKind::EnvCapture`] leaf.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_expr, walk_hir_expr_mut, walk_hir_lvalue, HirVisit, HirVisitMut};
use axle_hir::{
    CaptureSource, HirBlock, HirExpr, HirExprKind, HirLValue, HirType, LocalId, ParamId,
};

use crate::error::SemanticError;
use crate::hir_builder::ctx::function_ctx::FunctionCtx;
use crate::hir_builder::ctx::LowerCtx;

/// Whether a lambda is written inside another lambda's body.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LambdaNesting {
    Outermost,
    /// A capturing closure nested in another is refused (E0700).
    Nested,
}

/// Where a lambda's own parameter and local ids begin.
///
/// Every id the lambda mints is at or above these marks, so a referenced
/// `Param` / `Local` below one belongs to an enclosing scope: a capture.
#[derive(Clone, Copy)]
pub(super) struct OuterBindings {
    first_param: ParamId,
    first_local: LocalId,
}

impl OuterBindings {
    /// The marks as they stand before the lambda mints anything.
    pub(super) fn before_lambda(fn_ctx: &FunctionCtx) -> Self {
        Self {
            first_param: ParamId::from(fn_ctx.next_param_id.high_water()),
            first_local: LocalId::from(fn_ctx.next_local_id.high_water()),
        }
    }

    /// `true` when `id` was minted by the lambda, not by an enclosing scope.
    pub(super) fn owns_local(self, id: LocalId) -> bool {
        id >= self.first_local
    }

    fn encloses_param(self, id: ParamId) -> bool {
        id < self.first_param
    }

    fn encloses_local(self, id: LocalId) -> bool {
        id < self.first_local
    }
}

/// One captured enclosing binding: its source and the type of the value
/// read (which becomes the environment field type).
pub(super) struct CaptureInfo {
    pub(super) source: CaptureSource,
    pub(super) ty: HirType,
}

/// The result of scanning a lambda body for the enclosing bindings it
/// touches: the ordered unique captures, whether it reads `self`, and
/// whether it writes any captured binding.
pub(super) struct CaptureScanResult {
    pub(super) captures: Vec<CaptureInfo>,
    pub(super) captures_self: bool,
    pub(super) writes_capture: bool,
}

/// Scan a lambda body for the enclosing bindings it touches. A `Local` /
/// `Param` whose id is below the pre-lambda high-water mark belongs to an
/// enclosing scope. A nested lambda is a leaf (`FnValue` / `Closure` /
/// `Lambda`), so this scan never descends into another lambda's body.
pub(super) fn scan_captures(body: &HirBlock, outer: OuterBindings) -> CaptureScanResult {
    let mut scan = CaptureScan {
        outer,
        captures: Vec::new(),
        seen: HashSet::new(),
        captures_self: false,
        writes_capture: false,
    };
    scan.visit_block(body);
    CaptureScanResult {
        captures: scan.captures,
        captures_self: scan.captures_self,
        writes_capture: scan.writes_capture,
    }
}

/// Reject a capturing lambda that steps outside the supported subset,
/// returning `Some(error_node)` when it does. Checks, in order: capturing
/// `self` or a nested capturing closure (E0700), writing to a captured
/// binding (E0733), and capturing an owning / non-scalar value (E0731).
///
/// A `Shared<T>` capture is co-owned into the environment and is allowed
/// (its refcount is balanced by escape / drop-insertion), so it is exempt
/// from the by-value-scalar restriction.
pub(super) fn reject_capture(
    ctx: &mut LowerCtx,
    scan: &CaptureScanResult,
    nesting: LambdaNesting,
    span: Span,
) -> Option<HirExpr> {
    if scan.captures_self || nesting == LambdaNesting::Nested {
        ctx.err(SemanticError::lambda_not_implemented(span));
        return Some(ctx.make_error(span, HirType::Unit));
    }
    if scan.writes_capture {
        ctx.err(SemanticError::closure_capture_written(span));
        return Some(ctx.make_error(span, HirType::Unit));
    }
    for c in &scan.captures {
        // A `Shared<T>` is a refcounted handle: capturing it co-owns the
        // referent (an escaping environment bumps the strong count, a
        // non-escaping one borrows). Balanced downstream, so allowed.
        if matches!(c.ty, HirType::HeapShared(_)) {
            continue;
        }
        if !c.ty.is_by_value_scalar() {
            ctx.err(SemanticError::closure_capture_owning_value(span));
            return Some(ctx.make_error(span, HirType::Unit));
        }
    }
    None
}

/// Rewrite every captured read in a hoisted closure body into an
/// `EnvCapture(i)` leaf. `index_of` maps each captured source to its
/// environment field index; the read's type is preserved (it equals the
/// captured field type).
///
/// The lambda's own params / locals (id ≥ the marks) are untouched — they
/// resolve against the hoisted frame directly.
pub(super) fn rewrite_body_captures(
    body: &mut HirBlock,
    index_of: &HashMap<CaptureSource, u32>,
    outer: OuterBindings,
) {
    let mut rw = CaptureRewrite { index_of, outer };
    rw.visit_block(body);
}

struct CaptureScan {
    outer: OuterBindings,
    captures: Vec<CaptureInfo>,
    seen: HashSet<CaptureSource>,
    captures_self: bool,
    writes_capture: bool,
}

impl CaptureScan {
    /// Record a first-seen capture of `source` carrying value type `ty`.
    fn record(&mut self, source: CaptureSource, ty: HirType) {
        if self.seen.insert(source) {
            self.captures.push(CaptureInfo { source, ty });
        }
    }
}

impl HirVisit for CaptureScan {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            // A read of an enclosing binding is a capture; the read node's
            // type is the captured value's type (the env field type).
            HirExprKind::Param(id) if self.outer.encloses_param(*id) => {
                self.record(CaptureSource::Param(*id), expr.ty.clone());
            }
            HirExprKind::Local(id) if self.outer.encloses_local(*id) => {
                self.record(CaptureSource::Local(*id), expr.ty.clone());
            }
            HirExprKind::SelfExpr => self.captures_self = true,
            _ => {}
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        // A write whose lvalue is an enclosing binding assigns to a capture —
        // impossible under by-value capture (E0733), so flag it.
        match lvalue {
            HirLValue::Param(id) if self.outer.encloses_param(*id) => self.writes_capture = true,
            HirLValue::Local(id) if self.outer.encloses_local(*id) => self.writes_capture = true,
            _ => {}
        }
        walk_hir_lvalue(self, lvalue);
    }
}

struct CaptureRewrite<'a> {
    index_of: &'a HashMap<CaptureSource, u32>,
    outer: OuterBindings,
}

impl HirVisitMut for CaptureRewrite<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        let replacement = match &expr.kind {
            HirExprKind::Param(id) if self.outer.encloses_param(*id) => {
                self.index_of.get(&CaptureSource::Param(*id)).copied()
            }
            HirExprKind::Local(id) if self.outer.encloses_local(*id) => {
                self.index_of.get(&CaptureSource::Local(*id)).copied()
            }
            _ => None,
        };
        if let Some(i) = replacement {
            // A captured read becomes an env load — a leaf, so no descent.
            expr.kind = HirExprKind::EnvCapture(i);
            return;
        }
        walk_hir_expr_mut(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
    use axle_hir::{
        CaptureSource, FunctionId, HirExpr, HirExprKind, HirFunction, HirProgram, HirType,
    };

    use crate::tests::{analyze_code, analyze_code_uninlined};

    /// Every stable diagnostic code the fixture raises; empty when it lowers clean.
    fn codes(source: &str) -> Vec<&'static str> {
        match analyze_code(source) {
            Ok(_) => Vec::new(),
            Err(errors) => errors.iter().map(|e| e.code.stable_id()).collect(),
        }
    }

    struct Count {
        matching: fn(&HirExpr) -> bool,
        hits: usize,
    }

    impl HirVisit for Count {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if (self.matching)(expr) {
                self.hits += 1;
            }
            walk_hir_expr(self, expr);
        }
    }

    /// Records the hoisted function of the first closure a body creates.
    #[derive(Default)]
    struct FirstClosure {
        fid: Option<FunctionId>,
    }

    impl HirVisit for FirstClosure {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Closure(closure) = &expr.kind {
                if self.fid.is_none() {
                    self.fid = Some(closure.fid);
                }
            }
            walk_hir_expr(self, expr);
        }
    }

    fn user_function<'a>(program: &'a HirProgram, name: &str) -> &'a HirFunction {
        program
            .iter_user_functions()
            .find(|f| f.name == name)
            .expect("the fixture declares the function under test")
    }

    fn count_in(program: &HirProgram, name: &str, matching: fn(&HirExpr) -> bool) -> usize {
        let mut count = Count { matching, hits: 0 };
        walk_hir_block(&mut count, &user_function(program, name).body);
        count.hits
    }

    /// Reads from the environment inside the body the first closure of `name`
    /// hoists to. A capture read left as its enclosing binding would not count.
    fn env_reads_in_hoisted_body(program: &HirProgram, name: &str) -> usize {
        let mut first = FirstClosure::default();
        walk_hir_block(&mut first, &user_function(program, name).body);
        let fid = first.fid.expect("the function creates a closure");
        let hoisted = &program.functions[fid.0 as usize];
        let mut count = Count {
            matching: is_env_capture,
            hits: 0,
        };
        walk_hir_block(&mut count, &hoisted.body);
        count.hits
    }

    fn is_closure(expr: &HirExpr) -> bool {
        matches!(expr.kind, HirExprKind::Closure(_))
    }

    fn is_env_capture(expr: &HirExpr) -> bool {
        matches!(expr.kind, HirExprKind::EnvCapture(_))
    }

    fn is_one_local_capture(expr: &HirExpr) -> bool {
        match &expr.kind {
            HirExprKind::Closure(c) => {
                c.captures.len() == 1 && matches!(c.captures[0].source, CaptureSource::Local(_))
            }
            _ => false,
        }
    }

    fn is_one_param_capture(expr: &HirExpr) -> bool {
        match &expr.kind {
            HirExprKind::Closure(c) => {
                c.captures.len() == 1 && matches!(c.captures[0].source, CaptureSource::Param(_))
            }
            _ => false,
        }
    }

    fn is_one_bool_capture(expr: &HirExpr) -> bool {
        match &expr.kind {
            HirExprKind::Closure(c) => c.captures.len() == 1 && c.captures[0].ty == HirType::Bool,
            _ => false,
        }
    }

    #[test]
    fn test_lambda_capturing_self_refused_e0700() {
        // `self` is not in the by-value capture subset.
        let source = "class C { \
                          v : i32; \
                          constructor(v : i32) { self.v = v; } \
                          fn adder(self) : (i32) => i32 { return (x : i32) => x + self.v; } \
                      } \
                      fn main() : i32 { return 0; }";
        let found = codes(source);
        assert!(
            found.contains(&"E0700"),
            "a lambda reading `self` must be refused with E0700, got {found:?}"
        );
    }

    #[test]
    fn test_nested_capturing_lambda_refused_e0700() {
        // The inner lambda reads `x`, a parameter of the lambda around it: a
        // capturing closure inside a closure is outside the subset.
        let source = "fn main() : i32 { \
                          let f : (i32) => i32 = (x : i32) => { \
                              let g : (i32) => i32 = (y : i32) => y + x; \
                              return g(x); \
                          }; \
                          return f(1); \
                      }";
        let found = codes(source);
        assert!(
            found.contains(&"E0700"),
            "a capturing lambda nested in a lambda must be refused with E0700, got {found:?}"
        );
    }

    #[test]
    fn test_lambda_writing_a_capture_refused_e0733() {
        // Captures are by value, so a write through the lambda would not reach the
        // enclosing binding.
        let source = "fn main() : i32 { \
                          let mut n : i32 = 0; \
                          let f : (i32) => i32 = (x : i32) => { n = x; return n; }; \
                          return 0; \
                      }";
        let found = codes(source);
        assert!(
            found.contains(&"E0733"),
            "a write to a captured binding must be refused with E0733, got {found:?}"
        );
    }

    #[test]
    fn test_lambda_capturing_a_string_refused_e0731() {
        // Only by-value scalars (and shared handles) are captured; a `string` is an
        // owning value.
        let source = "fn main() : i32 { \
                          let s : string = \"hi\"; \
                          let f : () => string = () => s; \
                          return 0; \
                      }";
        let found = codes(source);
        assert!(
            found.contains(&"E0731"),
            "capturing a `string` must be refused with E0731, got {found:?}"
        );
    }

    #[test]
    fn test_lambda_reading_a_later_declared_local_refused_e0002() {
        // The lambda is lowered before `later` is declared, so the name resolves to
        // nothing rather than to the binding that follows.
        let source = "fn main() : i32 { \
                          let f : (i32) => i32 = (x : i32) => x + later; \
                          let later : i32 = 1; \
                          return f(1); \
                      }";
        let found = codes(source);
        assert!(
            found.contains(&"E0002"),
            "a lambda naming a later binding must be refused with E0002, got {found:?}"
        );
    }

    #[test]
    fn test_lambda_naming_itself_refused_e0002() {
        // The `let` declares `f` after its initialiser is lowered, so the lambda
        // cannot call itself by name.
        let source = "fn main() : i32 { \
                          let f : (i32) => i32 = (x : i32) => f(x); \
                          return 0; \
                      }";
        let found = codes(source);
        assert!(
            found.contains(&"E0002"),
            "a lambda naming its own binding must be refused with E0002, got {found:?}"
        );
    }

    #[test]
    fn test_lambda_reading_an_enclosing_local_is_one_field_closure() {
        // One enclosing scalar read yields one capture, and the hoisted body reads
        // it through the environment.
        let source = "fn main() : i32 { \
                          let k : i32 = 3; \
                          let f : (i32) => i32 = (x : i32) => x + k; \
                          return f(1); \
                      }";
        let program = analyze_code_uninlined(source);
        assert_eq!(count_in(&program, "main", is_one_local_capture), 1);
        assert_eq!(env_reads_in_hoisted_body(&program, "main"), 1);
    }

    #[test]
    fn test_lambda_reading_a_capture_twice_keeps_one_field() {
        // `k` is read twice but captured once: the environment has one field and
        // both reads are rewritten to it.
        let source = "fn main() : i32 { \
                          let k : i32 = 3; \
                          let f : (i32) => i32 = (x : i32) => x + k + k; \
                          return f(1); \
                      }";
        let program = analyze_code_uninlined(source);
        assert_eq!(count_in(&program, "main", is_one_local_capture), 1);
        assert_eq!(env_reads_in_hoisted_body(&program, "main"), 2);
    }

    #[test]
    fn test_lambda_reading_an_enclosing_parameter_captures_the_parameter() {
        // A parameter of the enclosing function is an enclosing binding too, and
        // is captured as a parameter, not as a local.
        let source = "fn scaled(p : i32) : i32 { \
                          let f : () => i32 = () => p; \
                          return f(); \
                      } \
                      fn main() : i32 { return scaled(4); }";
        let program = analyze_code_uninlined(source);
        assert_eq!(count_in(&program, "scaled", is_one_param_capture), 1);
    }

    #[test]
    fn test_lambda_capturing_a_bool_local_is_accepted_as_a_scalar() {
        // `bool` is a by-value scalar, so it is captured rather than refused.
        let source = "fn main() : i32 { \
                          let flag : bool = true; \
                          let f : () => bool = () => flag; \
                          return 0; \
                      }";
        let program = analyze_code_uninlined(source);
        assert_eq!(count_in(&program, "main", is_one_bool_capture), 1);
    }

    #[test]
    fn test_nested_non_capturing_lambda_accepted() {
        // The inner lambda reads nothing outside itself, so it is hoisted like any
        // other non-capturing lambda and the nesting is not an error.
        let source = "fn main() : i32 { \
                          let f : (i32) => i32 = (x : i32) => { \
                              let g : (i32) => i32 = (y : i32) => y + 1; \
                              return g(x); \
                          }; \
                          return f(1); \
                      }";
        let found = codes(source);
        assert!(
            found.is_empty(),
            "a non-capturing lambda nested in a lambda must lower clean, got {found:?}"
        );
    }

    #[test]
    fn test_lambda_parameter_shadowing_an_outer_name_is_not_a_capture() {
        // `x` inside the lambda is the lambda's own parameter, so the outer `string`
        // `x` is not read and the lambda creates no closure.
        let source = "fn main() : i32 { \
                          let x : string = \"s\"; \
                          let f : (i32) => i32 = (x : i32) => x + 1; \
                          return f(2); \
                      }";
        let found = codes(source);
        assert!(
            found.is_empty(),
            "a parameter shadowing an outer name must lower clean, got {found:?}"
        );
        let program = analyze_code_uninlined(source);
        assert_eq!(count_in(&program, "main", is_closure), 0);
    }
}
