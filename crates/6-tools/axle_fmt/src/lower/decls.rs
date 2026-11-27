//! Declaration lowering — the top-level dispatcher plus the
//! function / variable / type-alias / use forms.
//!
//! Aggregate types (class, struct, trait, enum) and their members
//! live in [`crate::lower::decls::aggregates`]; this module routes to them and
//! owns everything else, including the leading annotations and the `pub`
//! visibility marker shared by every declaration kind.

mod aggregates;
pub(super) mod extern_block;
mod member_span;
mod members;

use axle_ast::declaration::{UseDecl, UseItem, UseTree};
use axle_ast::{
    Annotation, AnnotationArg, AxleType, Declaration, DeclarationKind, DestructureDecl, ExternLink,
    FunctionDecl, OwnershipKind, Parameter, TypeAliasDecl, VariableDecl, DERIVE,
    SELF_RECEIVER_NAME,
};

use super::verbatim;
use crate::doc::{concat, group, indent, text, Doc};
use crate::lower::braces;
use crate::lower::exprs::lower_expr;
use crate::lower::types::{generic_params, type_str};
use crate::lower::{filled, lower_block, punctuated, LowerCtx};

/// Lower one declaration: its annotations, then its `pub` marker, then
/// the kind-specific body.
pub fn lower_decl(cx: &mut LowerCtx, decl: &Declaration) -> Doc {
    lower_decl_skipping_annotations(cx, decl, 0)
}

/// [`lower_decl`] without the first `skipped` annotations, which an enclosing
/// construct prints itself — an `extern … from` block's members carry the
/// block's annotations, and repeating them on each member would move them.
pub(crate) fn lower_decl_skipping_annotations(
    cx: &mut LowerCtx,
    decl: &Declaration,
    skipped: usize,
) -> Doc {
    // The verbatim slice already carries the annotations and `pub`.
    if is_verbatim_decl(decl) {
        return verbatim_decl(cx, decl.extent);
    }
    let mut parts: Vec<Doc> = Vec::new();
    for ann in decl.annotations.iter().skip(skipped) {
        parts.push(annotation_doc(cx, ann));
        parts.push(Doc::HardLine);
    }
    if let Some(marker) = decl.visibility.marker() {
        parts.push(text(format!("{marker} ")));
    }
    parts.push(lower_decl_kind(cx, &decl.kind, decl.extent));
    concat(parts)
}

/// Whether a declaration must be re-emitted verbatim from source rather
/// than reconstructed: a `trait` or an `impl` block (their method bodies are
/// not rebuilt), or a
/// class, struct or enum carrying `@derive` (whose methods the parser already
/// synthesised in place, so reconstructing them would duplicate them on
/// recompile).
fn is_verbatim_decl(decl: &Declaration) -> bool {
    let derives = decl.annotations.iter().any(|a| a.name == DERIVE);
    match decl.kind {
        DeclarationKind::Trait(_) | DeclarationKind::Impl(_) => true,
        DeclarationKind::Class(_) | DeclarationKind::Struct(_) | DeclarationKind::Enum(_) => {
            derives
        }
        DeclarationKind::Function(_)
        | DeclarationKind::Variable(_)
        | DeclarationKind::Exception(_)
        | DeclarationKind::TypeAlias(_)
        | DeclarationKind::Use(_) => false,
    }
}

/// Re-emit a declaration's exact source text over its extent. Drains the
/// interior comments from the cursor (the slice already contains them) so they
/// are not re-emitted before the following declaration — which would break
/// idempotency.
fn verbatim_decl(cx: &mut LowerCtx, extent: axle_ast::Span) -> Doc {
    let doc = verbatim::verbatim_lines(cx, extent.start(), extent.end());
    let _ = cx.trivia.take_before(extent.end());
    doc
}

/// Route a declaration kind to its lowerer. `extent` is the declaration's
/// source extent; aggregate bodies use its end to drain the comments before
/// their `}`, and a `trait` is re-emitted verbatim over it.
fn lower_decl_kind(cx: &mut LowerCtx, kind: &DeclarationKind, extent: axle_ast::Span) -> Doc {
    let body_end = extent.end();
    match kind {
        DeclarationKind::Function(f) => function_decl_doc(cx, f),
        DeclarationKind::Variable(v) => const_decl_doc(cx, v),
        DeclarationKind::Struct(s) => aggregates::struct_doc(cx, s, body_end),
        DeclarationKind::Class(c) => aggregates::class_doc(cx, c, body_end),
        DeclarationKind::Exception(e) => aggregates::exception_doc(cx, e, body_end),
        // A `trait` or an `impl` block reaches here only through a direct
        // call; `lower_decl` routes it (and `@derive` classes) to the verbatim
        // path first.
        DeclarationKind::Trait(_) | DeclarationKind::Impl(_) => verbatim_decl(cx, extent),
        DeclarationKind::Enum(e) => aggregates::enum_doc(cx, e, body_end),
        DeclarationKind::TypeAlias(t) => type_alias_doc(t),
        DeclarationKind::Use(u) => use_doc(u),
    }
}

/// The ` : Ret` clause, or nothing when the source left it out — `Void` is
/// the return type either way, so only the parser's flag tells them apart.
fn return_clause(f: &FunctionDecl) -> Doc {
    if f.return_clause_written {
        text(format!(" : {}", type_str(&f.return_type)))
    } else {
        Doc::Nil
    }
}

/// A `[modifiers] fn name<gens>(params) : Ret [! throws]` signature
/// followed by its body (or a `;` for a no-body `extern "C"` / `abstract`
/// form).
pub fn function_decl_doc(cx: &mut LowerCtx, f: &FunctionDecl) -> Doc {
    let head = concat(vec![
        text(fn_modifiers(f)),
        text(format!("fn {}", f.name)),
        text(generic_params(&f.generic_params)),
        params_doc(&f.params),
        return_clause(f),
        throws_doc(&f.throws),
    ]);
    // Only an import has no body to render — an export has one, and it is
    // an ordinary function body.
    if matches!(f.extern_link, Some(ExternLink::Import(_))) {
        return concat(vec![head, text(";")]);
    }
    let body = lower_block(cx, &f.body);
    braces::attach(cx, head, body)
}

/// The space-terminated modifier prefix of a function, in the order the
/// parser accepts (`static`/`abstract` then `async` then `inline` then
/// the `extern "<abi>"` marker).
fn fn_modifiers(f: &FunctionDecl) -> String {
    let mut out = String::new();
    if f.is_static {
        out.push_str("static ");
    }
    if f.is_async {
        out.push_str("async ");
    }
    if let Some(link) = f.extern_link {
        out.push_str(&format!("extern \"{}\" ", link.abi().spelling()));
    }
    out
}

/// A breakable parameter list `(a : T, mut b : U)`.
pub fn params_doc(params: &[Parameter]) -> Doc {
    let docs: Vec<Doc> = params.iter().map(param_doc).collect();
    punctuated(docs, "(", ")")
}

/// One parameter: optional `@noalias`, ownership prefix, `name : type`.
///
/// The method receiver — the `self` keyword the parser encodes as a
/// `self`-named parameter with the `Inferred` sentinel type — renders as a
/// bare `self` (with its ownership prefix), carrying no `: type` annotation.
fn param_doc(p: &Parameter) -> Doc {
    let noalias = if p.noalias { "@noalias " } else { "" };
    let own = ownership_prefix(&p.ownership);
    if p.name == SELF_RECEIVER_NAME && matches!(p.param_type, AxleType::Inferred) {
        return text(format!("{}{}{}", noalias, own, p.name));
    }
    text(format!(
        "{}{}{} : {}",
        noalias,
        own,
        p.name,
        type_str(&p.param_type)
    ))
}

/// The `mut ` / `own ` prefix that precedes a by-value or mutable-borrow
/// parameter name; the empty string for a plain borrow.
fn ownership_prefix(o: &OwnershipKind) -> &'static str {
    match o {
        OwnershipKind::Borrowed => "",
        OwnershipKind::Mutable => "mut ",
        OwnershipKind::Owned => "own ",
    }
}

/// The trailing ` ! E1, E2` error set, or nothing.
pub fn throws_doc(throws: &[axle_ast::AxleType]) -> Doc {
    if throws.is_empty() {
        return Doc::Nil;
    }
    let list: Vec<String> = throws.iter().map(type_str).collect();
    text(format!(" ! {}", list.join(", ")))
}

/// A binding — `let name [: T] [= v];`, or `var` when it is reassigned.
/// [`DeclEnd::Open`] in a `for`-header, where the loop's own clause separators
/// terminate it.
pub fn var_decl_doc(cx: &mut LowerCtx, v: &VariableDecl, end: DeclEnd) -> Doc {
    var_decl_with(cx, v, v.mutability.binding_keyword(), end)
}

/// A file-scope constant — `const NAME [: T] [= v];`.
///
/// Its own entry point rather than a keyword chosen from the declaration: a
/// `const` and an immutable `let` binding carry the same mutability, so the
/// node alone cannot say which site it was written at, and printing the wrong
/// one would rewrite a file-scope constant into a binding on every `axle fmt`.
pub fn const_decl_doc(cx: &mut LowerCtx, v: &VariableDecl) -> Doc {
    var_decl_with(cx, v, "const", DeclEnd::Semicolon)
}

fn var_decl_with(cx: &mut LowerCtx, v: &VariableDecl, keyword: &str, end: DeclEnd) -> Doc {
    let mut head = String::from(keyword);
    head.push(' ');
    head.push_str(&v.name);
    if let Some(ty) = &v.var_type {
        let s = type_str(ty);
        if !s.is_empty() {
            head.push_str(&format!(" : {}", s));
        }
    }
    let mut parts = vec![text(head)];
    if let Some(init) = &v.initializer {
        parts.push(text(" = "));
        parts.push(lower_expr(cx, init));
    }
    if end == DeclEnd::Semicolon {
        parts.push(text(";"));
    }
    concat(parts)
}

/// A destructuring binding — `let (a, b) = init;`, or `var` when any name
/// is reassigned. [`DeclEnd::Open`] in a `for`-header, like [`var_decl_doc`].
///
/// The name list is never broken across lines: it is a fixed, short list of
/// bare identifiers, and a wrap would put the `=` on a line whose left side
/// reads as a call.
pub fn destructure_doc(cx: &mut LowerCtx, d: &DestructureDecl, end: DeclEnd) -> Doc {
    let keyword = d.mutability.binding_keyword();
    let names: Vec<&str> = d.bindings.iter().map(|b| b.name.as_str()).collect();
    let mut parts = vec![
        text(format!("{} ({}) = ", keyword, names.join(", "))),
        lower_expr(cx, &d.initializer),
    ];
    if end == DeclEnd::Semicolon {
        parts.push(text(";"));
    }
    concat(parts)
}

/// How a declaration ends: a statement takes its `;`, while the same declaration
/// as the head of a `for` is closed by the loop's own clause separators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclEnd {
    /// The declaration is a statement of its own.
    Semicolon,
    /// The construct around it ends it.
    Open,
}

/// A `type Alias = Target;` declaration.
fn type_alias_doc(t: &TypeAliasDecl) -> Doc {
    text(format!("type {} = {};", t.name, type_str(&t.target)))
}

/// One annotation: `@Name` or `@Name(arg, …)`.
pub(crate) fn annotation_doc(cx: &mut LowerCtx, ann: &Annotation) -> Doc {
    if ann.args.is_empty() {
        return text(format!("@{}", ann.name));
    }
    let docs: Vec<Doc> = ann
        .args
        .iter()
        .map(|a| match a {
            AnnotationArg::Named { name, value } => {
                let v = lower_expr(cx, value);
                concat(vec![text(format!("{}=", name)), v])
            }
            AnnotationArg::Positional(value) => lower_expr(cx, value),
        })
        .collect();
    concat(vec![
        text(format!("@{}", ann.name)),
        punctuated(docs, "(", ")"),
    ])
}

/// A `use a::b::{c, d as e};` declaration, reconstructed from its path
/// prefix and tree.
///
/// The group is a breakable `Doc`, not a string: a list of imports is the one
/// list a file routinely outgrows the page with, and the author's own wrap
/// must not be joined back into a line nothing could split.
fn use_doc(u: &UseDecl) -> Doc {
    let prefix: Vec<String> = u.path.iter().map(|s| s.name.clone()).collect();
    let head = if prefix.is_empty() {
        Vec::new()
    } else {
        vec![text(format!("{}::", prefix.join("::")))]
    };
    concat(vec![
        text("use "),
        concat(head),
        use_tree_doc(&u.tree),
        text(";"),
    ])
}

/// Render the tail of a `use` path: a single leaf (with optional alias)
/// or a braced group, broken one entry per line when it does not fit.
fn use_tree_doc(tree: &UseTree) -> Doc {
    match tree {
        UseTree::Leaf { name, alias, .. } => text(leaf(name, alias)),
        UseTree::Group(items) => {
            let docs: Vec<Doc> = items.iter().map(use_item_doc).collect();
            group(concat(vec![
                text("{"),
                indent(concat(vec![Doc::SoftLine, filled(docs, ",")])),
                Doc::SoftLine,
                text("}"),
            ]))
        }
    }
}

/// Render one entry inside a `use` group.
fn use_item_doc(item: &UseItem) -> Doc {
    match item {
        UseItem::Leaf { name, alias, .. } => text(leaf(name, alias)),
        UseItem::Nested { segment, tree } => concat(vec![
            text(format!("{}::", segment.name)),
            use_tree_doc(tree),
        ]),
    }
}

/// `name` or `name as alias`.
fn leaf(name: &str, alias: &Option<String>) -> String {
    match alias {
        Some(a) => format!("{} as {}", name, a),
        None => name.to_string(),
    }
}
