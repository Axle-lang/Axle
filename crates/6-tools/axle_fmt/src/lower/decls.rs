//! Declaration lowering — the top-level dispatcher plus the
//! function / variable / type-alias / use forms.
//!
//! Aggregate types (class, struct, trait, enum) and their members
//! live in [`crate::lower::decls::aggregates`]; this module routes to them and
//! owns everything else, including the leading annotations and the `pub`
//! visibility marker shared by every declaration kind.

mod aggregates;
mod annotations;
pub(super) mod extern_block;
mod head;
mod member_span;
mod members;
pub mod types;
pub(super) mod uses;

use axle_ast::declaration::{UseDecl, UseItem, UseTree};
use axle_ast::{
    AxleType, Declaration, DeclarationKind, DestructureDecl, ExternLink, FunctionDecl, Mutability,
    OwnershipKind, Parameter, TypeAliasDecl, VariableDecl, DERIVE, SELF_RECEIVER_NAME,
};

use crate::doc::Doc;
use crate::lower::exprs::lower_expr;
use crate::lower::layout::{braces, verbatim};
use crate::lower::{lower_block, LowerCtx};
use annotations::annotation_lines;
use types::{extern_marker, generic_params, type_str, TypeList};

/// Whether a declaration still writes its own `extern "<abi>"` marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MarkerPolicy {
    /// The declaration spells its marker, as a free `extern "C" fn` does.
    Written,
    /// The enclosing `extern … from` block spelled it for every member.
    Omitted,
}

/// What the construct around a declaration has already written on its behalf.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Enclosure {
    /// How many of the declaration's leading annotations the enclosing construct
    /// printed — an `extern … from` block's members carry the block's
    /// annotations, and repeating them on each member would move them.
    pub annotations_printed: usize,
    /// Whether the declaration still writes its `extern "<abi>"` marker.
    pub marker: MarkerPolicy,
}

impl Enclosure {
    /// A declaration nothing encloses: it writes everything itself.
    pub(crate) const NONE: Enclosure = Enclosure {
        annotations_printed: 0,
        marker: MarkerPolicy::Written,
    };
}

/// Lower one declaration: its annotations, then its `pub` marker, then
/// the kind-specific body.
pub fn lower_decl(cx: &mut LowerCtx, decl: &Declaration) -> Doc {
    lower_decl_in(cx, decl, Enclosure::NONE)
}

/// [`lower_decl`] for a declaration an enclosing construct has already written
/// part of.
pub(crate) fn lower_decl_in(cx: &mut LowerCtx, decl: &Declaration, enclosure: Enclosure) -> Doc {
    // The verbatim slice already carries the annotations and `pub`.
    if is_verbatim_decl(decl) {
        return verbatim_decl(cx, decl.extent);
    }
    let skipped = decl.annotations.iter().skip(enclosure.annotations_printed);
    let mut parts = annotation_lines(cx, skipped);
    if let Some(marker) = decl.visibility.marker() {
        parts.push(Doc::text(format!("{marker} ")));
    }
    parts.push(lower_decl_kind(
        cx,
        &decl.kind,
        decl.extent,
        enclosure.marker,
    ));
    Doc::concat(parts)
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
fn lower_decl_kind(
    cx: &mut LowerCtx,
    kind: &DeclarationKind,
    extent: axle_ast::Span,
    marker: MarkerPolicy,
) -> Doc {
    let body_end = extent.end();
    match kind {
        DeclarationKind::Function(f) => function_decl_doc_with(cx, f, marker),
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
        Doc::text(format!(" : {}", type_str(&f.return_type)))
    } else {
        Doc::Nil
    }
}

/// A `[modifiers] fn name<gens>(params) : Ret [! throws]` signature
/// followed by its body (or a `;` for a body-less `extern "C"` import).
pub fn function_decl_doc(cx: &mut LowerCtx, f: &FunctionDecl) -> Doc {
    function_decl_doc_with(cx, f, MarkerPolicy::Written)
}

/// [`function_decl_doc`], with the `extern "<abi>"` marker left to the
/// enclosing block when `marker` says so.
fn function_decl_doc_with(cx: &mut LowerCtx, f: &FunctionDecl, marker: MarkerPolicy) -> Doc {
    let head = Doc::concat(vec![
        Doc::text(fn_modifiers(f, marker)),
        Doc::text(format!("fn {}", f.name)),
        Doc::text(generic_params(&f.generic_params)),
        params_doc(&f.params),
        return_clause(f),
        throws_doc(&f.throws),
    ]);
    // Only an import has no body to render — an export has one, and it is
    // an ordinary function body.
    if matches!(f.extern_link, Some(ExternLink::Import(_))) {
        return Doc::concat(vec![head, Doc::text(";")]);
    }
    let body = lower_block(cx, &f.body);
    braces::attach(cx, head, body)
}

/// The space-terminated modifier prefix of a function, in the order the
/// parser accepts: `static`, then `async`, then the `extern "<abi>"` marker.
fn fn_modifiers(f: &FunctionDecl, marker: MarkerPolicy) -> String {
    let mut out = String::new();
    if f.is_static {
        out.push_str("static ");
    }
    if f.is_async {
        out.push_str("async ");
    }
    if let (Some(link), MarkerPolicy::Written) = (f.extern_link, marker) {
        out.push_str(&extern_marker(link.abi()));
    }
    out
}

/// A breakable parameter list `(a : T, mut b : U)`.
pub fn params_doc(params: &[Parameter]) -> Doc {
    let docs: Vec<Doc> = params.iter().map(param_doc).collect();
    Doc::punctuated(docs, "(", ")")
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
        return Doc::text(format!("{}{}{}", noalias, own, p.name));
    }
    Doc::text(format!(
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
    Doc::text(format!(" ! {}", throws.comma_separated()))
}

/// A binding — `let name [: T] [= v];`, or `var` when it is reassigned.
/// [`DeclEnd::Open`] in a `for`-header, where the loop's own clause separators
/// terminate it.
pub fn var_decl_doc(cx: &mut LowerCtx, v: &VariableDecl, end: DeclEnd) -> Doc {
    var_decl_with(cx, v, v.mutability.binding_keyword(), end)
}

/// A file-scope declaration — `const NAME [: T] [= v];`, or `var NAME …` when
/// the author wrote `var`.
///
/// Its own entry point rather than a keyword chosen from the declaration: a
/// `const` and an immutable `let` binding carry the same mutability, so the
/// node alone cannot say which site it was written at, and printing the wrong
/// one would rewrite a file-scope constant into a binding on every `axle fmt`.
/// A mutable one keeps `var`: sema refuses a file-scope `var` by name, and
/// printing it as `const` would turn that refused program into an accepted one.
pub fn const_decl_doc(cx: &mut LowerCtx, v: &VariableDecl) -> Doc {
    let keyword = match v.mutability {
        Mutability::Mutable => "var",
        Mutability::Immutable => "const",
    };
    var_decl_with(cx, v, keyword, DeclEnd::Semicolon)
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
    let mut parts = vec![Doc::text(head)];
    if let Some(init) = &v.initializer {
        parts.push(Doc::text(" = "));
        parts.push(lower_expr(cx, init));
    }
    if end == DeclEnd::Semicolon {
        parts.push(Doc::text(";"));
    }
    Doc::concat(parts)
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
        Doc::text(format!("{} ({}) = ", keyword, names.join(", "))),
        lower_expr(cx, &d.initializer),
    ];
    if end == DeclEnd::Semicolon {
        parts.push(Doc::text(";"));
    }
    Doc::concat(parts)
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
    Doc::text(format!("type {} = {};", t.name, type_str(&t.target)))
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
        vec![Doc::text(format!("{}::", prefix.join("::")))]
    };
    Doc::concat(vec![
        Doc::text("use "),
        Doc::concat(head),
        use_tree_doc(&u.tree),
        Doc::text(";"),
    ])
}

/// Render the tail of a `use` path: a single leaf (with optional alias)
/// or a braced group, broken one entry per line when it does not fit.
fn use_tree_doc(tree: &UseTree) -> Doc {
    match tree {
        UseTree::Leaf { name, alias, .. } => Doc::text(leaf(name, alias)),
        UseTree::Group(items) => {
            let docs: Vec<Doc> = items.iter().map(use_item_doc).collect();
            Doc::concat(vec![
                Doc::text("{"),
                Doc::concat(vec![Doc::SoftLine, Doc::filled(docs, ",")]).indent(),
                Doc::SoftLine,
                Doc::text("}"),
            ])
            .group()
        }
    }
}

/// Render one entry inside a `use` group.
fn use_item_doc(item: &UseItem) -> Doc {
    match item {
        UseItem::Leaf { name, alias, .. } => Doc::text(leaf(name, alias)),
        UseItem::Nested { segment, tree } => Doc::concat(vec![
            Doc::text(format!("{}::", segment.name)),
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
