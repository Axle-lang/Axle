//! Symbol redirection — point every call to one function at another.
//!
//! A back-end that wants to observe or wrap a callee it does not own has two
//! options: walk every basic block rewriting call instructions, or rename the
//! callee's declaration. This module does the second, because the first can
//! miss a call site and the second cannot: a `call` references the callee
//! *value*, not its name, so renaming the declaration redirects every existing
//! reference — direct calls, invokes, and a function pointer taken into a
//! global alike — in one operation that has no per-site failure mode.
//!
//! # Only a declaration is redirectable
//!
//! Renaming a *definition* moves its body to the new name and leaves every
//! caller pointing at a symbol this module no longer defines: a link error at
//! best, and at worst a silent bind to a same-named symbol from another object.
//! [`redirect_symbol`] refuses that case rather than performing it.
//!
//! # What the redirect preserves
//!
//! The declaration object is unchanged apart from its name, so its parameter
//! attributes and its function attributes travel with it — including the
//! `allockind` / `alloc-family` / `allocsize` set by which LLVM recognises an
//! allocator. Attribute-driven reasoning therefore still fires on the
//! redirected symbol.
//!
//! Reasoning keyed on the literal name `malloc` does not, so a module
//! whose allocations are redirected can retain an allocation a name-matching
//! peephole would have removed. That is a bounded, one-directional bias: the
//! redirected build never allocates *less* than the plain one.
//!
//! Pure inkwell mechanism — it names no symbol of its own. *Which* pairs to
//! apply, and whether to apply any, is the back end's, and the table lives
//! with the flag that installs it.

use inkwell::module::Module as LlvmModule;

use crate::builder::{IrError, IrResult};
use crate::ir_module::Module;

/// The refusal when a redirect is asked for with an empty symbol name. An empty
/// name matches nothing and would read as [`RedirectOutcome::Absent`] — a
/// well-formed "nothing to do" answer to a malformed question.
pub(crate) const ERR_EMPTY_SYMBOL: &str = "a redirect needs two non-empty symbol names";

/// The refusal when a symbol is redirected onto itself. Harmless to perform and
/// impossible to mean, so it is a mistake at the call site rather than a state
/// of the module.
pub(crate) const ERR_REDIRECT_TO_SELF: &str = "a symbol cannot be redirected onto itself";

/// The refusal when a table entry could not be applied for a reason that is
/// *about the module*: the source carries a body here, or the target name is
/// already taken. Either means the module is not the one the caller believed it
/// was redirecting, and continuing produces a half-instrumented artefact that
/// looks exactly like a whole one.
pub(crate) const ERR_REDIRECT_REFUSED: &str = "a redirect could not be applied to this module";

/// Why a redirect did not happen.
///
/// A missing source symbol is [`RedirectOutcome::Absent`] rather than an error:
/// asking a module that never allocates to redirect `malloc` is a well-formed
/// request with nothing to do, and a caller redirecting a set of symbols should
/// not have to know in advance which ones this module happens to reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RedirectOutcome {
    /// The declaration was renamed; every reference now resolves to `to`.
    Redirected,
    /// No function named `from` exists in this module.
    Absent,
    /// `from` carries a body here. Renaming it would move the definition and
    /// orphan its callers, so nothing was changed.
    IsDefinition,
    /// A function named `to` already exists. Redirecting onto it would need the
    /// two signatures to agree, which this module does not verify, so nothing
    /// was changed.
    TargetExists,
}

/// Apply a table of redirects, returning how many were performed.
///
/// A pair the module never references is skipped and the others still run —
/// the table describes a family of symbols and any given module references an
/// arbitrary subset of it.
///
/// Every *other* non-application is an error, because it says the module
/// differs from what the caller was redirecting: a symbol it expected to be an
/// external declaration is defined here, or the name it was redirecting onto is
/// occupied. Both leave a partially redirected module, which is
/// indistinguishable from a fully redirected one by inspection and wrong in a
/// direction — fewer observations than were made — that reads as a result.
///
/// # Errors
///
/// [`IrError::IllegalArgument`] for a malformed pair (see `redirect_symbol`),
/// [`IrError::Shape`] for a pair refused by the state of the module.
pub fn redirect_symbols(module: &Module<'_>, pairs: &[(&str, &str)]) -> IrResult<usize> {
    let module = module.llvm();
    // Decide the whole table before touching the module: a refused pair found
    // after earlier pairs were applied would leave exactly the half-redirected
    // module this door exists to refuse.
    let mut planned: Vec<(&str, &str)> = Vec::new();
    for (from, to) in pairs {
        let outcome = match decide_redirect(module, from, to)? {
            RedirectOutcome::Redirected if planned.contains(&(*from, *to)) => {
                RedirectOutcome::Absent
            }
            RedirectOutcome::Redirected if planned.iter().any(|(_, taken)| taken == to) => {
                RedirectOutcome::TargetExists
            }
            decided => decided,
        };
        match outcome {
            RedirectOutcome::Redirected => planned.push((from, to)),
            RedirectOutcome::Absent => {}
            refused => {
                return Err(IrError::Shape {
                    invariant: ERR_REDIRECT_REFUSED,
                    detail: Some(format!("`{from}` -> `{to}`: {refused:?}")),
                })
            }
        }
    }
    for (from, to) in &planned {
        match redirect_symbol(module, from, to)? {
            // A source already renamed by an earlier pair of the table is gone.
            RedirectOutcome::Redirected | RedirectOutcome::Absent => {}
            refused => {
                return Err(IrError::Shape {
                    invariant: ERR_REDIRECT_REFUSED,
                    detail: Some(format!("`{from}` -> `{to}`: {refused:?}")),
                })
            }
        }
    }
    Ok(planned.len())
}

/// Point every reference to `from` at the name `to`.
///
/// Returns what happened; see [`RedirectOutcome`]. The operation is idempotent
/// in the useful sense: a second call with the same pair finds `from` absent.
///
/// # Errors
///
/// [`IrError::IllegalArgument`] when the pair itself is malformed — an empty
/// name, or a symbol redirected onto itself. Neither describes a state of the
/// module, so neither is a [`RedirectOutcome`]: they are mistakes one line up,
/// and returning `Absent` for them would answer a question nobody asked.
pub(crate) fn redirect_symbol(
    module: &LlvmModule<'_>,
    from: &str,
    to: &str,
) -> IrResult<RedirectOutcome> {
    let outcome = decide_redirect(module, from, to)?;
    if outcome == RedirectOutcome::Redirected {
        if let Some(decl) = module.get_function(from) {
            decl.as_global_value().set_name(to);
        }
    }
    Ok(outcome)
}

/// What redirecting `from` onto `to` would do, without doing it. The name `to`
/// is occupied when a function **or a global** holds it: LLVM renames the
/// newcomer to `to.1` on a collision with either, and the redirect would report
/// done under a name nobody asked for.
fn decide_redirect(module: &LlvmModule<'_>, from: &str, to: &str) -> IrResult<RedirectOutcome> {
    if from.is_empty() || to.is_empty() {
        return Err(IrError::IllegalArgument {
            what: ERR_EMPTY_SYMBOL,
            got: format!("`{from}` -> `{to}`"),
        });
    }
    if from == to {
        return Err(IrError::IllegalArgument {
            what: ERR_REDIRECT_TO_SELF,
            got: from.to_string(),
        });
    }
    let Some(decl) = module.get_function(from) else {
        return Ok(RedirectOutcome::Absent);
    };
    if decl.count_basic_blocks() > 0 {
        return Ok(RedirectOutcome::IsDefinition);
    }
    if module.get_function(to).is_some() || module.get_global(to).is_some() {
        return Ok(RedirectOutcome::TargetExists);
    }
    Ok(RedirectOutcome::Redirected)
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;

    use super::*;
    use crate::calls::{CallArgs, FnParams};
    use crate::ir::Context;
    use crate::widths::SignFill;

    /// A module declaring `alloc` and calling it once from `caller`.
    fn module_calling_a_declaration<'ctx>(ctx: &'ctx Context) -> Module<'ctx> {
        let module = ctx.open_module("redirect");
        let i64t = ctx.types().int(IntBits::B64);
        let ptr = ctx.types().pointer();
        let decl = module.declare_function("alloc", FnParams::new().and(i64t).fn_type(ptr), None);
        let caller =
            module.declare_function("caller", FnParams::new().fn_type_void(ctx.types()), None);
        let builder = ctx.open_builder();
        let ir = builder.ir();
        ir.position(ir.append_in(caller, "entry"));
        ir.call(
            decl,
            &CallArgs::new().and(i64t.const_bits(8, SignFill::Zeroed)),
            "p",
        )
        .expect("call builds");
        ir.ret(None).expect("ret builds");
        module
    }

    /// The point of the whole module: the call site follows the rename without
    /// being visited. Needing a per-instruction walk to hold this would mean
    /// the mechanism is a weaker one.
    #[test]
    fn test_redirect_symbol_moves_the_existing_call_site() {
        let ctx = Context::new();
        let module = module_calling_a_declaration(&ctx);
        assert_eq!(
            redirect_symbol(module.llvm(), "alloc", "counted_alloc").expect("a well-formed pair"),
            RedirectOutcome::Redirected
        );
        let ir = module.ir_text();
        assert!(ir.contains("call ptr @counted_alloc("), "{ir}");
        assert!(!ir.contains("@alloc("), "the old name must be gone: {ir}");
        assert!(module.verify().is_ok(), "{ir}");
    }

    /// A symbol this module never references is nothing to do, not a failure —
    /// a caller redirects a set and cannot know which members are present.
    #[test]
    fn test_redirect_symbol_absent_source_is_not_an_error() {
        let ctx = Context::new();
        let module = ctx.open_module("empty");
        assert_eq!(
            redirect_symbol(module.llvm(), "alloc", "counted_alloc").expect("a well-formed pair"),
            RedirectOutcome::Absent
        );
    }

    /// The guard that matters: renaming a definition would move the body and
    /// leave every caller bound to a symbol this module no longer defines.
    #[test]
    fn test_redirect_symbol_refuses_a_definition() {
        let ctx = Context::new();
        let module = ctx.open_module("defined");
        let f = module.declare_function("alloc", FnParams::new().fn_type_void(ctx.types()), None);
        let builder = ctx.open_builder();
        let ir = builder.ir();
        ir.position(ir.append_in(f, "entry"));
        ir.ret(None).expect("ret builds");
        assert_eq!(
            redirect_symbol(module.llvm(), "alloc", "counted_alloc").expect("a well-formed pair"),
            RedirectOutcome::IsDefinition
        );
        assert!(module.function("alloc").is_some(), "left in place");
    }

    /// A malformed pair is a mistake one line up, not a state of the module, so
    /// it is an error rather than an `Absent` that reads as "nothing to do".
    #[test]
    fn test_redirect_symbol_refuses_a_malformed_pair() {
        let ctx = Context::new();
        let module = module_calling_a_declaration(&ctx);
        assert!(matches!(
            redirect_symbol(module.llvm(), "", "counted_alloc"),
            Err(IrError::IllegalArgument {
                what: ERR_EMPTY_SYMBOL,
                ..
            })
        ));
        assert!(matches!(
            redirect_symbol(module.llvm(), "alloc", "alloc"),
            Err(IrError::IllegalArgument {
                what: ERR_REDIRECT_TO_SELF,
                ..
            })
        ));
    }

    /// A table entry refused by the module stops the batch. The alternative is a
    /// partially redirected module, which looks exactly like a whole one and
    /// under-reports — a wrong answer shaped like a right one.
    #[test]
    fn test_redirect_symbols_refuses_to_half_apply_a_table() {
        let ctx = Context::new();
        let module = ctx.open_module("defined");
        let f = module.declare_function("alloc", FnParams::new().fn_type_void(ctx.types()), None);
        let builder = ctx.open_builder();
        let ir = builder.ir();
        ir.position(ir.append_in(f, "entry"));
        ir.ret(None).expect("ret builds");
        assert!(matches!(
            redirect_symbols(&module, &[("alloc", "counted_alloc")]),
            Err(IrError::Shape {
                invariant: ERR_REDIRECT_REFUSED,
                ..
            })
        ));
    }

    /// Redirecting onto a name that already exists would need the two
    /// signatures to agree; unverified here, so it is refused.
    #[test]
    fn test_redirect_symbol_refuses_an_occupied_target() {
        let ctx = Context::new();
        let module = module_calling_a_declaration(&ctx);
        module.declare_function(
            "counted_alloc",
            FnParams::new().fn_type_void(ctx.types()),
            None,
        );
        assert_eq!(
            redirect_symbol(module.llvm(), "alloc", "counted_alloc").expect("a well-formed pair"),
            RedirectOutcome::TargetExists
        );
    }
}
