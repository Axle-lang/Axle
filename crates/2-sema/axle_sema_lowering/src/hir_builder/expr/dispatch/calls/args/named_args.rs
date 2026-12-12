//! Argument names — `Texture::checker(size: 128, cells: 8)`.
//!
//! # Pipeline role
//!
//! The parser wraps a written label in [`ExpressionKind::NamedArg`]; this
//! module is where it is checked and dropped, because here is the first point
//! at which the callee's declared parameters are known.
//!
//! Nothing downstream sees a label: the HIR argument list is positional,
//! exactly as it is for a call written without them.
//!
//! # A name labels its position; it does not move the value
//!
//! `f(b: 1, a: 2)` is **rejected**, not reordered. The two gains the label is
//! worth — the call site says what each value is, and a swapped pair becomes a
//! compile error instead of a runtime bug — are both had without reordering.
//!
//! Reordering adds convenience and one semantic question: arguments evaluate
//! left to right as written, so permuting the lowered list changes that order,
//! observably as soon as an argument calls something.
//!
//! Answering it properly means binding each argument to a temporary in source
//! order and calling with the temporaries. That is a different change; refusing
//! here keeps this one honest, and
//! `compile_fail/functions/named_argument_out_of_order` is the sample that will
//! have to change the day reordering lands.
//!
//! # Two shapes, because callees resolve at two different moments
//!
//! A free function is resolved from its name before its arguments are lowered,
//! so [`strip`] can check and remove the labels in one pass.
//!
//! A method is resolved by *overload*, which needs the argument types — so its
//! labels are taken off first ([`split`]) and checked once the callee is known
//! ([`check`]). Both end at the same place.
//!
//! # Entry / exit invariants
//!
//! Entry: the AST argument list, and the callee's parameter names in
//! declaration order. Exit: an unlabelled argument list, with a diagnostic for
//! every label that did not match the parameter it was written in front of.
//!
//! A call path that does **not** come through here leaves the wrapper in place,
//! and the general expression lowering refuses it (E0745) — a label is never
//! silently ignored.

use axle_diagnostics::Span;

use axle_ast::expression::{Expression as AstExpression, ExpressionKind};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// One argument's label, or `None` where it was written positionally.
pub(crate) type Label = Option<(String, Span)>;

/// `true` when any argument carries a label, so a caller can skip the whole
/// check for the overwhelmingly common positional call.
pub(crate) fn any_named(args: &[AstExpression]) -> bool {
    args.iter()
        .any(|a| matches!(a.kind, ExpressionKind::NamedArg { .. }))
}

/// Take the labels off, keeping them by position. `None` when there were none,
/// so a positional call pays nothing.
///
/// The values are cloned rather than borrowed so every consumer keeps taking
/// `&[AstExpression]`; the clone is one expression per argument and happens
/// only on a call that used labels.
pub(crate) fn split(args: &[AstExpression]) -> Option<(Vec<AstExpression>, Vec<Label>)> {
    if !any_named(args) {
        return None;
    }
    Some(
        args.iter()
            .map(|arg| match &arg.kind {
                ExpressionKind::NamedArg {
                    name,
                    name_span,
                    value,
                } => ((**value).clone(), Some((name.clone(), *name_span))),
                _ => (arg.clone(), None),
            })
            .unzip(),
    )
}

/// Check each label against the parameter at its own position.
///
/// `callee` names the function in the "no parameter called that" diagnostic.
/// `params` is the callee's parameter list in declaration order, including an
/// implicit receiver when it has one; `skip` is how many of its leading entries
/// the written arguments do not correspond to (1 for a method's `self`, 0 for a
/// free function).
///
/// A call with more arguments than parameters is left to the arity check: a
/// label past the end reports as unknown, which is the more useful of the two
/// things wrong with it.
pub(crate) fn check(
    ctx: &mut LowerCtx,
    callee: &str,
    params: &[String],
    skip: usize,
    labels: &[Label],
) {
    let declared = params.get(skip..).unwrap_or_default();
    for (i, label) in labels.iter().enumerate() {
        let Some((name, name_span)) = label else {
            continue;
        };
        match declared.get(i) {
            Some(expected) if expected == name => {}
            Some(expected) if declared.iter().any(|p| p == name) => {
                // The name is a real parameter, just not this one. Naming both
                // ends is what makes the message actionable: the reader learns
                // which slot they are in AND which one they meant, so the fix
                // is a reorder rather than a hunt through the declaration.
                ctx.err(SemanticError::argument_name_mismatch(
                    i + 1,
                    name,
                    expected,
                    *name_span,
                ));
            }
            Some(_) | None => {
                ctx.err(SemanticError::argument_name_unknown(
                    name, callee, *name_span,
                ));
            }
        }
    }
}

/// [`split`] then [`check`], for a callee already resolved when its arguments
/// are still AST — the free-function and constructor shape.
pub(crate) fn strip(
    ctx: &mut LowerCtx,
    callee: &str,
    params: &[String],
    args: &[AstExpression],
) -> Option<Vec<AstExpression>> {
    let (values, labels) = split(args)?;
    check(ctx, callee, params, 0, &labels);
    Some(values)
}

/// The declared parameter names of a resolved function, in order. Includes the
/// implicit receiver for a method, which is why [`check`] takes a `skip`.
pub(crate) fn param_names_of(ctx: &LowerCtx, fid: axle_hir_core::ids::FunctionId) -> Vec<String> {
    ctx.program
        .functions
        .get(fid.0 as usize)
        .map(|f| f.params.iter().map(|p| p.name.clone()).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use crate::error::{ErrorCode, SemanticError};
    use crate::tests::analyze_code_recovering;

    fn errors_of(source: &str) -> Vec<SemanticError> {
        analyze_code_recovering(source).1
    }

    fn e0745(errors: &[SemanticError]) -> Vec<&SemanticError> {
        errors
            .iter()
            .filter(|e| e.code == ErrorCode::E0745)
            .collect()
    }

    const COLOUR: &str = r#"class Colour {
        pub(file) r : i32;
        pub(file) g : i32;
        pub(file) b : i32;
        constructor(red : i32, green : i32, blue : i32) {
            self.r = red;
            self.g = green;
            self.b = blue;
        }
        pub fn blend(self, weight : i32, bias : i32) : i32 {
            return self.r * weight + bias;
        }
    }"#;

    #[test]
    fn test_named_argument_swapped_on_a_static_method_is_e0745() {
        let errors = errors_of(
            r#"class Span { pub static fn minus(a : i32, b : i32) : i32 { return a - b; } }
               fn main() : i32 { return Span::minus(b: 4, a: 9); }"#,
        );
        let refused = e0745(&errors);
        assert_eq!(
            refused.len(),
            2,
            "each swapped position is refused: {errors:?}"
        );
        assert!(
            refused[0].message.contains("argument 1 is named `b`"),
            "{}",
            refused[0].message
        );
    }

    #[test]
    fn test_named_argument_unknown_label_on_a_free_function_is_e0745() {
        let errors = errors_of(
            r#"fn checker(size : i32, cells : i32) : i32 { return size + cells; }
               fn main() : i32 { return checker(size: 1, celles: 2); }"#,
        );
        let refused = e0745(&errors);
        assert_eq!(refused.len(), 1, "{errors:?}");
        assert_eq!(
            refused[0].message,
            "`checker` has no parameter named `celles`"
        );
    }

    #[test]
    fn test_named_argument_unknown_label_on_an_instance_method_is_e0745() {
        let source = format!(
            "{COLOUR} fn main() : i32 {{ let c = new Colour(red: 10, green: 20, blue: 30); \
             return c.blend(weight: 2, factor: 5); }}"
        );
        let errors = errors_of(&source);
        let refused = e0745(&errors);
        assert_eq!(refused.len(), 1, "{errors:?}");
        assert!(
            refused[0].message.contains("`factor`"),
            "{}",
            refused[0].message
        );
    }

    // The receiver is not a written argument, so the method's labels line up
    // one position later than the declaration. Read from position 0, `bias`
    // and `weight` are both out of place.
    #[test]
    fn test_named_arguments_out_of_order_on_an_instance_method_are_each_e0745() {
        let source = format!(
            "{COLOUR} fn main() : i32 {{ let c = new Colour(red: 10, green: 20, blue: 30); \
             return c.blend(bias: 5, weight: 2); }}"
        );
        let errors = errors_of(&source);
        assert!(e0745(&errors).len() >= 2, "{errors:?}");
    }

    #[test]
    fn test_named_arguments_in_declared_order_on_four_call_shapes_are_silent() {
        let errors = errors_of(
            r#"class Colour {
                   pub(file) r : i32;
                   pub(file) g : i32;
                   pub(file) b : i32;
                   constructor(red : i32, green : i32, blue : i32) {
                       self.r = red; self.g = green; self.b = blue;
                   }
                   pub fn blend(self, weight : i32, bias : i32) : i32 {
                       return self.r * weight + bias;
                   }
                   pub static fn grey(level : i32, alpha : i32) : i32 {
                       return level * 100 + alpha;
                   }
               }
               fn encode(a : i32, b : i32, c : i32, d : i32) : i32 {
                   return a + b * 10 + c * 100 + d * 1000;
               }
               fn main() : i32 {
                   let labelled = encode(a: 1, b: 2, c: 3, d: 4);
                   let mixed = encode(a: 1, 2, c: 3, 4);
                   let c = new Colour(red: 10, green: 20, blue: 30);
                   let blended = c.blend(weight: 2, bias: 5);
                   let grey = Colour::grey(level: 5, alpha: 6);
                   return labelled + mixed + blended + grey;
               }"#,
        );
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn test_named_argument_past_the_last_parameter_is_e0745() {
        let errors = errors_of(
            r#"fn checker(size : i32, cells : i32) : i32 { return size + cells; }
               fn main() : i32 { return checker(size: 1, cells: 2, extra: 3); }"#,
        );
        assert!(
            e0745(&errors)
                .iter()
                .any(|e| e.message == "`checker` has no parameter named `extra`"),
            "{errors:?}"
        );
    }

    // Each wrong label is its own mistake, so each gets its own diagnostic.
    #[test]
    fn test_two_unknown_labels_on_one_call_are_two_e0745() {
        let errors = errors_of(
            r#"fn checker(size : i32, cells : i32) : i32 { return size + cells; }
               fn main() : i32 { return checker(a: 1, b: 2); }"#,
        );
        assert_eq!(e0745(&errors).len(), 2, "{errors:?}");
    }

    #[test]
    fn test_positional_call_carries_no_argument_name_diagnostic() {
        let errors = errors_of(
            r#"fn checker(size : i32, cells : i32) : i32 { return size + cells; }
               fn main() : i32 { return checker(1, 2); }"#,
        );
        assert!(errors.is_empty(), "{errors:?}");
    }
}
