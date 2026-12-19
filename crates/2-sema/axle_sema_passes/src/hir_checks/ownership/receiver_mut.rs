//! **E0283** — a read-only parameter is written or mutated.
//!
//! A `self` receiver, and any parameter, declared without `mut` / `own` is a
//! read-only borrow: the body may read it but may not **write** a field or an
//! element through it, nor **call a `mut self` / `own self` method** on it
//! (which would mutate it transitively), nor **hand it to a `mut` parameter**
//! of a callee (which writes what it is handed), nor **store lanes or words
//! into it** (`v.store(p, i)`, `setU32BE(p, …)`, which write its buffer).
//!
//! The rule is the same whatever the type, so a signature answers "can this
//! call change my value?" without the reader opening the type's declaration.
//! What the write would have done differs: through a struct it lands in a
//! copy the caller never sees, through a class, an array or a `Shared<T>` it
//! reaches the caller's object unannounced. Both are refused.
//!
//! A local that names the parameter's storage is the parameter: `let d = c;
//! d.n = 0;`, `let inner = c.cell; inner.bump();` and a cursor walked along the
//! parameter's links are each a write through `c`. Which locals those are is
//! [`StorageNames`]'s answer, shared with every other rule that is about one
//! binding's storage. A call result is followed too: `let d = c.cell();` is `c`'s
//! object when `cell` hands back `self` or a field of it, as
//! [`ResultSources`] reads off the callee, and a callee nothing can be said of
//! is read as handing back any argument that can name storage.
//!
//! Reassigning an ordinary parameter as a whole (`n = n + 1`) is not a write
//! through it: the parameter is a local slot in its own body. The receiver has
//! no such form, `self = …` is refused.
//!
//! Constructors and destructors carry an implicitly mutable receiver and are
//! never checked here (their injected receiver is [`OwnershipKind::Mutable`]).
//!
//! The rule reads each parameter's declared [`OwnershipKind`], stamped by
//! `hir_builder::function::builder` from the `mut` / `own` spelling.

use axle_common::OwnershipKind;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{CalleeReceiver, HirFunction, HirParameter, HirProgram};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use axle_sema_facts::place::result_sources::ResultSources;
use axle_sema_facts::place::storage_names::{StorageName, StorageNames};

use crate::error::SemanticError;

/// Run the read-only check on one user function, once per borrowed parameter
/// (the receiver included).
pub(crate) fn check_function(
    program: &HirProgram,
    sources: &ResultSources,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    // A constructor / destructor carries an implicitly mutable receiver (it
    // initialises / finalises the object) and is never subject to the read-only
    // rule — including the synthesised default exception ctor.
    if matches!(
        f.kind,
        HirFunctionKind::Constructor { .. } | HirFunctionKind::Destructor { .. }
    ) {
        return;
    }

    let receiver = f.receiver_param();
    let names = StorageNames::of_function_following(program, f, sources);
    for param in &f.params {
        if param.ownership != OwnershipKind::Borrowed {
            continue;
        }

        let role = if Some(param.id) == receiver {
            ParamRole::Receiver
        } else {
            ParamRole::Ordinary
        };

        // A raw pointer is memory the program manages by hand: it carries no
        // contract a prefix could state, and `unsafe` is what announces it.
        if role == ParamRole::Ordinary && param.ty.is_raw_pointer() {
            continue;
        }

        let mut checker = ReadOnlyChecker {
            program,
            names: &names,
            param,
            role,
            in_function: &f.name,
            errors,
        };
        checker.visit_block(&f.body);
    }
}

/// How the read-only parameter is spelled, which picks the wording of the
/// diagnostic and whether rebinding it whole is a write.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ParamRole {
    /// The `self` receiver.
    Receiver,
    /// Any other parameter.
    Ordinary,
}

struct ReadOnlyChecker<'a> {
    program: &'a HirProgram,
    /// Which locals may be the storage of a parameter, for the whole body.
    names: &'a StorageNames<'a>,
    param: &'a HirParameter,
    role: ParamRole,
    in_function: &'a str,
    errors: &'a mut Vec<SemanticError>,
}

impl HirVisit for ReadOnlyChecker<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            // A write whose target roots at the parameter is a mutation of a
            // read-only borrow.
            HirExprKind::Assign(a) if self.writes_through_param(&a.target) => {
                self.report_write(expr);
            }
            HirExprKind::Compound(c) if self.writes_through_param(&c.target) => {
                self.report_write(expr);
            }
            HirExprKind::IncDec(i) if self.writes_through_param(&i.target) => {
                self.report_write(expr);
            }
            // Calling a `mut self` / `own self` method with the parameter as the
            // call's receiver mutates it transitively.
            HirExprKind::Call(call) => {
                let receiver_arg = call.args.first();

                if receiver_arg.is_some_and(|arg| self.expr_roots_at_param(arg)) {
                    let callee = self.program.callee_receiver(&call.target);
                    if let Some(callee) = callee.filter(CalleeReceiver::may_write) {
                        self.report_call(callee.method, expr);
                    }
                }

                if self.lends_param_to_a_mut_parameter(call) {
                    self.report_lend(expr);
                }

                // A vector or word store writes the buffer it is handed, as
                // `p[i] = x` would.
                if call
                    .written_argument()
                    .is_some_and(|buffer| self.expr_roots_at_param(buffer))
                {
                    self.report_write(expr);
                }
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

impl ReadOnlyChecker<'_> {
    fn report_write(&mut self, expr: &HirExpr) {
        let error = match self.role {
            ParamRole::Receiver => {
                SemanticError::receiver_readonly_write(self.in_function, expr.span)
            }
            ParamRole::Ordinary => {
                SemanticError::param_readonly_write(&self.param.name, self.in_function, expr.span)
            }
        };
        self.errors.push(error);
    }

    fn report_call(&mut self, method: &str, expr: &HirExpr) {
        let error = match self.role {
            ParamRole::Receiver => {
                SemanticError::receiver_readonly_call(self.in_function, method, expr.span)
            }
            ParamRole::Ordinary => SemanticError::param_readonly_call(
                &self.param.name,
                method,
                self.in_function,
                expr.span,
            ),
        };
        self.errors.push(error);
    }

    /// Whether `call` binds the parameter to a `mut` parameter of its callee,
    /// the receiver aside (a `mut self` call is reported on its own). The
    /// callee writes what it is handed, which this function promised only to
    /// read.
    fn lends_param_to_a_mut_parameter(&self, call: &HirCallExpr) -> bool {
        self.program
            .bound_value_arguments(call)
            .filter(|(callee_param, _)| callee_param.ownership == OwnershipKind::Mutable)
            .any(|(_, argument)| self.expr_roots_at_param(argument))
    }

    fn report_lend(&mut self, expr: &HirExpr) {
        self.errors.push(SemanticError::readonly_param_lent_to_mut(
            &self.param.name,
            self.in_function,
            expr.span,
        ));
    }

    /// Whether an lvalue write target ultimately writes through the parameter
    /// (`p.field = …`, `p.arr[i] = …`, and `self = …` for the receiver).
    fn writes_through_param(&self, lv: &HirLValue) -> bool {
        match lv {
            HirLValue::Param(id) => self.role == ParamRole::Receiver && id.0 == self.param.id.0,
            HirLValue::Field { receiver, .. } | HirLValue::Index { receiver, .. } => {
                self.expr_roots_at_param(receiver)
            }
            HirLValue::Deref(inner) => self.expr_roots_at_param(inner),
            // A local slot write is never a parameter write.
            HirLValue::Local(_) | HirLValue::Error => false,
        }
    }

    /// Whether an expression is the parameter, a projection of it, or a local
    /// that may name its storage. The explicit `self` keyword lowers to
    /// `SelfExpr`; the implicit bare-field form and every ordinary parameter
    /// root at `Param(id)`.
    fn expr_roots_at_param(&self, e: &HirExpr) -> bool {
        self.names.reaches(e, |root| self.is_the_parameter(root))
    }

    /// Whether `root` is the binding this check guards.
    fn is_the_parameter(&self, root: StorageName) -> bool {
        match root {
            StorageName::Param(id) => id.0 == self.param.id.0,
            StorageName::SelfValue => self.role == ParamRole::Receiver,
            StorageName::Local(_) => false,
        }
    }
}

/// Source-level tests: each program goes through the real front end. Every
/// refusal is paired with an acceptance over a near-identical program, so a
/// check that refuses every call result turns the acceptance red and one that
/// follows none turns the refusal red.
#[cfg(test)]
mod source_tests {
    use crate::error::ErrorCode;
    use crate::tests::{accepts, refusals};

    const CLASSES: &str = r#"
class Node {
    pub n : i32;
    constructor() { self.n = 1; }
    pub fn cell(self) : Node { return self; }
    pub fn fresh(self) : Node {
        var r = new Node();
        r.n = self.n;
        return r;
    }
    pub fn count(self) : i32 { return self.n; }
    pub fn bump(mut self) : void { self.n = self.n + 1; }
}
class Wrap {
    pub inner : Node;
    constructor(own inner : Node) { self.inner = inner; }
    pub fn get(self) : Node { return self.inner; }
    pub fn deeper(self) : Node { return self.get(); }
}
fn pick(o : Wrap) : Node { return o.inner; }
"#;

    fn assert_refused_as_e0283(functions: &str) {
        let source = format!("{CLASSES}\n{functions}\nfn main() : i32 {{ return 0; }}\n");
        let codes = refusals(&source);
        assert!(!codes.is_empty(), "the source must be refused");
        assert!(
            codes.iter().all(|code| *code == ErrorCode::E0283),
            "{codes:?}"
        );
    }

    fn assert_accepted(functions: &str) {
        let source = format!("{CLASSES}\n{functions}\nfn main() : i32 {{ return 0; }}\n");
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    #[test]
    fn test_write_through_a_getter_result_returning_self_is_e0283() {
        assert_refused_as_e0283("fn w(h : Node) : i32 { var d = h.cell(); d.n = 0; return h.n; }");
    }

    #[test]
    fn test_write_through_a_getter_result_returning_a_field_is_e0283() {
        assert_refused_as_e0283("fn w(o : Wrap) : i32 { var d = o.get(); d.n = 0; return 0; }");
    }

    #[test]
    fn test_write_through_a_chain_of_getters_is_e0283() {
        assert_refused_as_e0283("fn w(o : Wrap) : i32 { var d = o.deeper(); d.n = 0; return 0; }");
    }

    #[test]
    fn test_write_through_a_free_function_result_is_e0283() {
        assert_refused_as_e0283("fn w(o : Wrap) : i32 { var d = pick(o); d.n = 0; return 0; }");
    }

    #[test]
    fn test_write_through_a_getter_result_without_a_binding_is_e0283() {
        assert_refused_as_e0283("fn w(h : Node) : i32 { h.cell().n = 0; return 0; }");
    }

    #[test]
    fn test_mutating_call_on_a_getter_result_is_e0283() {
        assert_refused_as_e0283("fn w(h : Node) : i32 { var d = h.cell(); d.bump(); return 0; }");
    }

    #[test]
    fn test_getter_result_returning_a_fresh_object_is_writable() {
        assert_accepted("fn w(h : Node) : i32 { var d = h.fresh(); d.n = 0; return h.n; }");
    }

    #[test]
    fn test_getter_result_returning_a_scalar_is_readable() {
        assert_accepted("fn w(h : Node) : i32 { let n = h.count(); return n; }");
    }

    #[test]
    fn test_getter_result_of_a_mut_parameter_is_writable() {
        assert_accepted("fn w(mut h : Node) : i32 { var d = h.cell(); d.n = 0; return h.n; }");
    }

    #[test]
    fn test_vector_store_through_a_readonly_parameter_is_e0283() {
        assert_refused_as_e0283(
            "fn w(o : f32[]) : i32 { f32x8::splat(1.0 as f32).store(o, 0); return 0; }",
        );
    }

    #[test]
    fn test_vector_store_through_a_local_naming_the_parameter_is_e0283() {
        assert_refused_as_e0283(
            "fn w(o : i32[]) : i32 { let d = o; i32x4::splat(1).store(d, 0); return 0; }",
        );
    }

    #[test]
    fn test_word_store_through_a_readonly_parameter_is_e0283() {
        assert_refused_as_e0283("fn w(b : i8[]) : i32 { setU32BE(b, 0, 7 as u32); return 0; }");
    }

    #[test]
    fn test_vector_store_through_a_mut_parameter_is_accepted() {
        assert_accepted(
            "fn w(mut o : f32[]) : i32 { f32x8::splat(1.0 as f32).store(o, 0); return 0; }",
        );
    }

    #[test]
    fn test_vector_load_from_a_readonly_parameter_is_accepted() {
        assert_accepted(
            "fn w(o : f32[]) : f32 { let v : f32x8 = f32x8::load(o, 0); return v[0]; }",
        );
    }

    #[test]
    fn test_word_read_from_a_readonly_parameter_is_accepted() {
        assert_accepted("fn w(b : i8[]) : u32 { return getU32BE(b, 0); }");
    }

    #[test]
    fn test_getter_result_of_another_object_is_writable() {
        assert_accepted(
            "fn w(h : Node, mut other : Wrap) : i32 { var d = other.get(); d.n = h.n; return 0; }",
        );
    }
}
