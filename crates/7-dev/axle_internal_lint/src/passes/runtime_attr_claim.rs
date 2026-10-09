//! Two claims the runtime-attribute table makes about bodies in another crate,
//! asked of those bodies.
//!
//! `runtime_attrs::catalogue` names the gap it cannot close itself: every row
//! is an unchecked claim about a body in another crate. A row that lies is a
//! row LLVM trusts — a `memory(none)` claim lets it forward a load across a
//! call that wrote, a `willreturn` claim lets it assume a call comes back —
//! and no test in the suite goes red. This pass checks the two shapes a syntax
//! tree decides:
//!
//! - **`memory(none)`** on a row whose symbol's body — its own, and every
//!   function of the runtime it calls — names a `static` the runtime declares.
//!   A static *is* memory, so the claim is false however private the static is.
//! - **`willreturn`** on a row whose symbol's body reaches a call through a
//!   **value the runtime was handed**: a parameter of function-pointer type, or
//!   a name a `let` bound. That call runs whatever that address is — a
//!   registered destructor is the shape — so the call need not come back.
//!
//! [`super::runtime_attr_bodies`] is the other half — what a body says — and
//! names the readings it cannot make: a call through a `Drop` impl, a symbol no
//! function of the runtime defines. What holds those rows is the golden matrix
//! in `plan.rs`, which pins the columns every row carries.
//!
//! Entry: the corpus. Exit: one finding per row whose claim its body denies,
//! and one when the table itself is unreadable — a pass that decides by reading
//! the table must not answer clean when it read none of it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use syn::spanned::Spanned;
use syn::{Expr, Item, Member};

use super::runtime_attr_bodies::Index;
use super::{line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// The table whose rows carry the claims.
const TABLE: &str =
    "crates/3-codegen/axle_codegen/src/hir_codegen/optimization/attrs/runtime_attrs/catalogue.rs";

/// A catalogued row claiming a column its body denies.
pub struct RuntimeAttrClaim;

/// A catalogued row, reduced to the two columns a body can contradict.
struct Row {
    /// The LLVM symbol, resolved through `axle_common::abi`'s constants —
    /// `None` when the row's own expression does not resolve, which is itself
    /// reported rather than skipped.
    symbol: Option<String>,
    willreturn: bool,
    memory_none: bool,
    line: usize,
}

impl Pass for RuntimeAttrClaim {
    fn rule(&self) -> Rule {
        Rule::RuntimeAttrClaim
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        let rows = rows(corpus);
        if rows.is_empty() {
            // A tree with the table but no readable `CATALOG` — the const
            // renamed, a row's shape changed — reads exactly like a table whose
            // every claim holds. It is reported instead: a pass that decides by
            // reading the table must not answer clean when it read none of it.
            report.push(Finding {
                rule: Rule::RuntimeAttrClaim,
                file: PathBuf::from(TABLE),
                line: 0,
                found: TABLE.to_string(),
                remedy: "the table's `CATALOG` was not found or held no row this pass \
                         could read, so no claim was checked — restore the const, or \
                         teach this pass the shape it now has"
                    .to_string(),
            });
            return;
        }
        let index = Index::build(corpus);
        for row in rows {
            if let Some(finding) = check(&row, &index) {
                report.push(finding);
            }
        }
    }
}

/// The finding `row` earns, or `None` when its body supports it.
fn check(row: &Row, index: &Index) -> Option<Finding> {
    let origin = PathBuf::from(TABLE);
    let Some(symbol) = row.symbol.as_deref() else {
        return Some(Finding {
            rule: Rule::RuntimeAttrClaim,
            file: origin,
            line: row.line,
            found: "?".to_string(),
            remedy: "the row's symbol does not resolve through the table's own `use` \
                     aliases, so no reader can hold the claim to a body — name the \
                     constant through the module it is declared in"
                .to_string(),
        });
    };
    // No body to read is not a finding: a libc entry and a stdlib native are
    // declared here and defined elsewhere, and the row is honest about a callee
    // this crate cannot open.
    let reachable = index.reachable(symbol);
    if reachable.is_empty() {
        return None;
    }
    if row.memory_none {
        let touched = reachable
            .iter()
            .find_map(|body| body.mentions.iter().find(|name| index.is_static(name)));
        if let Some(static_name) = touched {
            return Some(Finding {
                rule: Rule::RuntimeAttrClaim,
                file: origin,
                line: row.line,
                found: symbol.to_string(),
                remedy: format!(
                    "drop `memory(none)` — the body reaches `{static_name}`, and a static is \
                     memory the call touches whatever its privacy; \
                     `memory(inaccessiblemem: rw)` keeps the load-hoisting the row was written \
                     for while saying so"
                ),
            });
        }
    }
    if row.willreturn {
        let called_through_a_value = reachable.iter().find_map(|body| {
            body.bare_calls
                .iter()
                .find(|name| body.values.contains(*name))
        });
        if let Some(callee) = called_through_a_value {
            return Some(Finding {
                rule: Rule::RuntimeAttrClaim,
                file: origin,
                line: row.line,
                found: symbol.to_string(),
                remedy: format!(
                    "drop `willreturn` — the body calls `{callee}`, a value it was handed, so it \
                     runs whatever that value is and need not come back; the rows that drive \
                     user code for the same reason (`AWAIT`, `CORO_AWAIT`, `JOIN_STEP`) withhold \
                     it too"
                ),
            });
        }
    }
    None
}

/// The rows of the table, with each symbol expression resolved to the symbol
/// string its `axle_common::abi` constant holds.
///
/// Empty when the table is not in the corpus or declares no readable `CATALOG`,
/// which the caller reports.
fn rows(corpus: &Corpus) -> Vec<Row> {
    let Some(table) = corpus
        .files
        .iter()
        .find(|f| f.path.to_string_lossy().replace('\\', "/") == TABLE)
    else {
        return Vec::new();
    };
    let consts = consts(corpus);
    let aliases = aliases(&table.ast);
    let mut out = Vec::new();
    for item in &table.ast.items {
        let Item::Const(c) = item else { continue };
        if c.ident != "CATALOG" {
            continue;
        }
        let Expr::Reference(r) = &*c.expr else {
            continue;
        };
        let Expr::Array(array) = &*r.expr else {
            continue;
        };
        for elem in &array.elems {
            let Expr::Tuple(t) = elem else { continue };
            let Some(first) = t.elems.first() else {
                continue;
            };
            let Some(Expr::Struct(set)) = t.elems.get(1) else {
                continue;
            };
            out.push(Row {
                symbol: named_const(first, &consts, &aliases),
                willreturn: field_is_true(set, "willreturn"),
                memory_none: field_is_none(set, "memory"),
                line: line_of(first.span()),
            });
        }
    }
    out
}

/// Every `const NAME: &str = "…"` of the corpus, keyed by the module its file
/// declares and the constant's name.
///
/// The module is half the key because one name carries two values here:
/// `fn_name::THROW` is `"throw"` and `symbol::THROW` is `"__axle_throw"`. A row
/// naming the second read as the first would resolve to a string no function of
/// the runtime carries, and the row would be skipped as though it had no body —
/// the one outcome a pass that decides by reading bodies must not produce.
type Consts = BTreeMap<(String, String), String>;

/// What each leading segment of a row's symbol expression stands for — the
/// table's own `use` aliases, `sym` → `symbol`.
type Aliases = BTreeMap<String, String>;

fn consts(corpus: &Corpus) -> Consts {
    let mut out = BTreeMap::new();
    for file in &corpus.files {
        let module = module_stem(&file.path);
        for item in &file.ast.items {
            let Item::Const(c) = item else { continue };
            let Expr::Lit(lit) = &*c.expr else { continue };
            let syn::Lit::Str(s) = &lit.lit else { continue };
            out.insert((module.clone(), c.ident.to_string()), s.value());
        }
    }
    out
}

/// The file's stem, which is the module it declares: `abi/symbol.rs` is
/// `symbol`. The ABI constants the table names all live in one such file per
/// module, so the stem is what a row's alias resolves to.
fn module_stem(path: &std::path::Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// The aliases the table's file imports, from every `use` of it.
fn aliases(table: &syn::File) -> Aliases {
    let mut out = BTreeMap::new();
    for item in &table.items {
        if let Item::Use(u) = item {
            collect_aliases(&u.tree, &mut out);
        }
    }
    out
}

/// One `use` tree's bindings: a renamed leaf binds its alias to the module it
/// names, a plain one to itself.
fn collect_aliases(tree: &syn::UseTree, out: &mut Aliases) {
    match tree {
        syn::UseTree::Path(p) => collect_aliases(&p.tree, out),
        syn::UseTree::Rename(r) => {
            out.insert(r.rename.to_string(), r.ident.to_string());
        }
        syn::UseTree::Name(n) => {
            let name = n.ident.to_string();
            out.insert(name.clone(), name);
        }
        syn::UseTree::Group(g) => {
            for item in &g.items {
                collect_aliases(item, out);
            }
        }
        syn::UseTree::Glob(_) => {}
    }
}

/// The symbol a row's first element names: `sym::MALLOC` → the module `sym`
/// aliases (`symbol`) → that module's `MALLOC` → the string it holds.
///
/// `None` when either half does not resolve, which the caller reports rather
/// than skipping: a row whose symbol cannot be read is a row whose claim no
/// reader can hold to a body, and saying so is the whole job.
fn named_const(expr: &Expr, consts: &Consts, aliases: &Aliases) -> Option<String> {
    let Expr::Path(p) = expr else { return None };
    let name = p.path.segments.last()?.ident.to_string();
    let qualifier = p.path.segments.iter().rev().nth(1)?.ident.to_string();
    let module = aliases.get(&qualifier).cloned().unwrap_or(qualifier);
    consts.get(&(module, name)).cloned()
}

/// The name of a struct-literal field, named or positional.
fn member_name(member: &Member) -> Option<String> {
    match member {
        Member::Named(ident) => Some(ident.to_string()),
        Member::Unnamed(_) => None,
    }
}

/// Whether the row writes `field: true`.
fn field_is_true(set: &syn::ExprStruct, field: &str) -> bool {
    set.fields.iter().any(|f| {
        member_name(&f.member).is_some_and(|name| name == field)
            && matches!(&f.expr, Expr::Lit(l) if matches!(&l.lit, syn::Lit::Bool(b) if b.value))
    })
}

/// Whether the row writes `field: …::None`.
fn field_is_none(set: &syn::ExprStruct, field: &str) -> bool {
    set.fields.iter().any(|f| {
        member_name(&f.member).is_some_and(|name| name == field)
            && matches!(&f.expr, Expr::Path(p)
                if p.path.segments.last().is_some_and(|seg| seg.ident == "None"))
    })
}
