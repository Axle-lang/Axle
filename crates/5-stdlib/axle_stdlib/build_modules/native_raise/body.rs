//! One function body's facts, read from its syntax: the classes it arms
//! directly, the calls the fixpoint may follow, and whether any raise named a
//! class the scan could not read.

use std::collections::{BTreeSet, HashSet};

use syn::visit::Visit;
use syn::{Expr, Lit};

use super::classes::{short, ClassValue, CLASS_CONSTANTS, CONSTRUCTOR_CLASSES, RUNTIME_DOORS};

/// One function of the native crate, as the fixpoint reads it.
pub(super) struct FunctionFacts {
    /// Path components of the file under the native crate, so a qualified call
    /// (`refusal::raise`) can be resolved to its module.
    pub(super) module: Vec<String>,
    /// The `impl` type a method belongs to, matched by a `Type::method` call.
    pub(super) owner: Option<String>,
    pub(super) name: String,
    /// Directly named classes plus forwarded parameter positions.
    pub(super) direct: BTreeSet<ClassValue>,
    pub(super) calls: Vec<CallEdge>,
    pub(super) unknown: bool,
}

/// A call the fixpoint may follow to a local definition.
pub(super) struct CallEdge {
    pub(super) name: String,
    /// The segment before the function in `path::to::name` — a module or an
    /// `impl` type, never a third-party crate this scan can see.
    pub(super) qualifier: Option<String>,
    /// `true` for `receiver.method(…)`, whose receiver is implicit and whose
    /// arguments line up with the method's non-`self` parameters.
    pub(super) method: bool,
    /// The class each argument names, when it is a constant.
    pub(super) arg_classes: Vec<Option<String>>,
}

/// Walk one item list into [`FunctionFacts`]. A `#[cfg(test)]` module is
/// skipped: its fixtures raise on purpose and are not part of the shipped
/// crate the guard reasons over.
pub(super) fn collect_items(module: &[String], items: &[syn::Item], out: &mut Vec<FunctionFacts>) {
    for item in items {
        match item {
            syn::Item::Fn(func) if !is_test(&func.attrs) => {
                out.push(function_facts(module, None, &func.sig, &func.block));
            }
            syn::Item::Impl(item) => {
                let owner = impl_type_name(&item.self_ty);
                for member in &item.items {
                    if let syn::ImplItem::Fn(func) = member {
                        if is_test(&func.attrs) {
                            continue;
                        }
                        out.push(function_facts(
                            module,
                            owner.as_deref(),
                            &func.sig,
                            &func.block,
                        ));
                    }
                }
            }
            // An inline module other than a test one still belongs to the
            // crate (a platform split inside one file); descend into it.
            syn::Item::Mod(module_item) if !is_test(&module_item.attrs) => {
                if let Some((_, items)) = &module_item.content {
                    let mut nested = module.to_vec();
                    nested.push(module_item.ident.to_string());
                    collect_items(&nested, items, out);
                }
            }
            _ => {}
        }
    }
}

fn is_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path()
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "cfg")
            && matches!(
                &attr.meta,
                syn::Meta::List(list) if list.tokens.to_string().contains("test")
            )
    })
}

fn impl_type_name(ty: &syn::Type) -> Option<String> {
    match ty {
        syn::Type::Path(path) => path.path.segments.last().map(|s| s.ident.to_string()),
        _ => None,
    }
}

fn function_facts(
    module: &[String],
    owner: Option<&str>,
    sig: &syn::Signature,
    block: &syn::Block,
) -> FunctionFacts {
    let mut params = Vec::new();
    let mut axle_strings = HashSet::new();
    for arg in &sig.inputs {
        let syn::FnArg::Typed(typed) = arg else {
            continue;
        };
        let Some(name) = pattern_name(&typed.pat) else {
            continue;
        };
        if is_axle_string(&typed.ty) {
            axle_strings.insert(name.clone());
        }
        params.push(name);
    }
    let mut visitor = BodyFacts {
        params: &params,
        axle_strings: &axle_strings,
        direct: BTreeSet::new(),
        calls: Vec::new(),
        unknown: false,
    };
    visitor.visit_block(block);
    FunctionFacts {
        module: module.to_vec(),
        owner: owner.map(str::to_string),
        name: sig.ident.to_string(),
        direct: visitor.direct,
        calls: visitor.calls,
        unknown: visitor.unknown,
    }
}

fn pattern_name(pat: &syn::Pat) -> Option<String> {
    match pat {
        syn::Pat::Ident(ident) => Some(ident.ident.to_string()),
        _ => None,
    }
}

fn is_axle_string(ty: &syn::Type) -> bool {
    let syn::Type::Path(path) = ty else {
        return false;
    };
    path.path
        .segments
        .last()
        .is_some_and(|segment| segment.ident == "AxleString")
}

/// One function body's raise facts, as its syntax states them.
struct BodyFacts<'a> {
    params: &'a [String],
    axle_strings: &'a HashSet<String>,
    direct: BTreeSet<ClassValue>,
    calls: Vec<CallEdge>,
    unknown: bool,
}

impl BodyFacts<'_> {
    fn note_class(&mut self, value: Option<ClassValue>) {
        match value {
            Some(value) => {
                self.direct.insert(value);
            }
            None => self.unknown = true,
        }
    }

    /// The class an expression names: a string literal, an `exception_name`
    /// constant, or a parameter the caller supplies one through.
    fn class_value(&self, expr: &Expr) -> Option<ClassValue> {
        match strip(expr) {
            Expr::Lit(lit) => match &lit.lit {
                Lit::Str(text) => Some(ClassValue::Named(short(&text.value()))),
                _ => None,
            },
            Expr::Path(path) => {
                let ident = path.path.segments.last()?.ident.to_string();
                if let Some((_, class)) = CLASS_CONSTANTS
                    .iter()
                    .find(|(name, _)| *name == ident.as_str())
                {
                    return Some(ClassValue::Named((*class).to_string()));
                }
                self.params
                    .iter()
                    .position(|param| *param == ident)
                    .map(ClassValue::Forwarded)
            }
            _ => None,
        }
    }

    fn named_class(&self, expr: &Expr) -> Option<String> {
        match self.class_value(expr) {
            Some(ClassValue::Named(class)) => Some(class),
            _ => None,
        }
    }

    fn record_call(
        &mut self,
        name: String,
        qualifier: Option<String>,
        method: bool,
        args: &[&Expr],
    ) {
        let arg_classes = args.iter().map(|arg| self.named_class(arg)).collect();
        self.calls.push(CallEdge {
            name,
            qualifier,
            method,
            arg_classes,
        });
    }

    /// Whether `expr` can carry an interior NUL. An `AxleString` cannot, and
    /// neither can a slice derived from one — trimming, case folding and
    /// taking `.as_bytes()` all preserve the payload. This is the one value
    /// fact the scan reads, and it keeps the trusted string builders
    /// (`trim`, `toLowerCase`) out of a contract they cannot meet, while a
    /// raw read buffer stays charged.
    fn is_nul_free(&self, expr: &Expr) -> bool {
        match strip(expr) {
            Expr::Path(path) => path
                .path
                .get_ident()
                .is_some_and(|ident| self.axle_strings.contains(&ident.to_string())),
            Expr::MethodCall(method) => self.is_nul_free(&method.receiver),
            _ => false,
        }
    }
}

impl<'ast> Visit<'ast> for BodyFacts<'_> {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        let syn::Expr::Path(func) = &*call.func else {
            syn::visit::visit_expr_call(self, call);
            return;
        };
        let Some(name) = func.path.segments.last().map(|s| s.ident.to_string()) else {
            syn::visit::visit_expr_call(self, call);
            return;
        };
        let qualifier = func
            .path
            .segments
            .iter()
            .rev()
            .nth(1)
            .map(|s| s.ident.to_string());
        let args: Vec<&Expr> = call.args.iter().collect();
        let first = args.first().copied();
        if let Some((_, class)) = CONSTRUCTOR_CLASSES
            .iter()
            .find(|(door, _)| *door == name.as_str())
        {
            self.direct.insert(ClassValue::Named((*class).to_string()));
        } else if let Some((_, class)) = RUNTIME_DOORS
            .iter()
            .find(|(door, _)| *door == name.as_str())
        {
            let witnessed = name == "from_bytes" && first.is_some_and(|arg| self.is_nul_free(arg));
            if !witnessed {
                self.direct.insert(ClassValue::Named((*class).to_string()));
            }
        } else if name == "with_or_raise" {
            let value = args
                .get(1)
                .copied()
                .and_then(handle_raise_class)
                .map(|class| ClassValue::Named(class.to_string()));
            self.note_class(value);
        } else if name == "err" && qualifier.as_deref() == Some("OffloadOutcome") {
            let value = first.and_then(|arg| self.class_value(arg));
            self.note_class(value);
        } else if name == "raise"
            && matches!(qualifier.as_deref(), Some("AxleException" | "marshal"))
        {
            let value = first.and_then(|arg| self.class_value(arg));
            self.note_class(value);
        } else {
            // A local helper, or the runtime's free `raise`: resolution decides
            // which, and a `raise` that resolves nowhere keeps its argument
            // class.
            self.record_call(name, qualifier, false, &args);
        }
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        // A method can be a same-file helper that raises (`self.refusal(…)`);
        // the call name is resolved inside the file because the receiver's type
        // is not spelled here.
        let args: Vec<&Expr> = call.args.iter().collect();
        self.record_call(call.method.to_string(), None, true, &args);
        syn::visit::visit_expr_method_call(self, call);
    }
}

/// `HandleRaise::io(...)` / `HandleRaise::illegal_state(...)` — the class a
/// `with_or_raise` call arms, carried in its specification argument.
fn handle_raise_class(expr: &Expr) -> Option<&'static str> {
    let Expr::Call(call) = strip(expr) else {
        return None;
    };
    let Expr::Path(func) = &*call.func else {
        return None;
    };
    match func.path.segments.last()?.ident.to_string().as_str() {
        "io" => Some("IOException"),
        "illegal_state" => Some("IllegalStateException"),
        _ => None,
    }
}

fn strip(expr: &Expr) -> &Expr {
    match expr {
        Expr::Reference(reference) => strip(&reference.expr),
        Expr::Paren(paren) => strip(&paren.expr),
        Expr::Group(group) => strip(&group.expr),
        other => other,
    }
}
