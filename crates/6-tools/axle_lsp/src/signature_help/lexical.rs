//! Lexical fallback for signature help — resolving a callee straight from
//! the rope when the parser couldn't form a `Call` node (an unterminated
//! `foo(a, ` / `obj.method(` mid-edit).
//!
//! Entry invariant: a cursor offset into the open document and the
//! names-analysis HIR (current or last-good) to resolve symbol names from.
//! Exit invariant: the enclosing open `(`, the lexically read callee, and
//! its resolution to a `HirFunction` — byte offsets taken from the rope so
//! the result stays accurate even when the HIR's own offsets are stale.

use axle_diagnostics::SourceId;
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
use axle_hir_core::ids::TypeId;
use axle_lexer::{innermost_open_before, tokenize_recovering, BracketFamily};

use crate::completion::ReceiverSite;

/// A callee read lexically from the text before an open `(`.
pub(super) enum LexCallee {
    /// A bare name: a free function, or a `new Type(` constructor.
    Free { name: String, is_ctor: bool },
    /// A `receiver.method(` instance-method call.
    Method { receiver: String, method: String },
    /// A `Namespace::name(` scoped / static call — a single-segment
    /// namespace naming a user class and the static method called on it.
    Scoped { namespace: String, name: String },
}

impl LexCallee {
    /// Resolve this callee against `hir`, returning the `HirFunction` and
    /// whether it came through the method path (which can carry `@param`
    /// docs).
    pub(super) fn resolve<'a>(
        &self,
        hir: &'a HirProgram,
        site: ReceiverSite,
    ) -> Option<(&'a HirFunction, bool)> {
        match self {
            Self::Free { name, is_ctor } => {
                resolve_callee_by_name(hir, name, *is_ctor).map(|f| (f, false))
            }
            Self::Method { receiver, method } => {
                resolve_method_callee(hir, receiver, method, site).map(|f| (f, true))
            }
            // A static callee resolves by namespace + name; like the free path
            // its offsets are treated as stale mid-edit, so no per-parameter doc.
            Self::Scoped { namespace, name } => {
                resolve_scoped_callee(hir, namespace, name).map(|f| (f, false))
            }
        }
    }
}

/// Byte offset of the innermost still-open `(` enclosing the cursor — the
/// open paren of a call the parser couldn't complete. Reads the lexer's
/// tokens of the rope prefix through the lexer's bracket matcher, so a bracket
/// inside a comment, a string or a char literal is never seen, a closer of the
/// wrong family (`f(a]`) closes nothing, and an inner unmatched `[` / `{` (an
/// array literal or block inside the argument) is looked past. `None` when no
/// `(` encloses the cursor.
pub(super) fn innermost_open_paren(rope: &ropey::Rope, cursor: u32) -> Option<u32> {
    let end = (cursor as usize).min(rope.len_bytes());
    if end == 0 {
        return None;
    }
    let text = rope.get_byte_slice(0..end)?.to_string();
    let (tokens, _) = tokenize_recovering(&text, SourceId::ANONYMOUS);
    let open = innermost_open_before(&tokens, tokens.len(), BracketFamily::Paren)?;
    tokens.get(open).map(|opener| opener.span.start())
}

/// Read the callee sitting immediately before the open paren at `paren`.
/// Skips whitespace, reads an `[A-Za-z_][A-Za-z0-9_]*` run, and classifies
/// it: a `receiver.method(` reads the receiver too (a single bare
/// identifier), a `Namespace::name(` reads the single-segment namespace
/// before the `::`, a `new Type(` is a constructor, anything else a bare
/// function. `None` when no identifier precedes the paren (a grouping
/// `(a + b)`) or the receiver / namespace is a chain too complex to
/// resolve from text.
pub(super) fn read_callee_before(rope: &ropey::Rope, paren: u32) -> Option<LexCallee> {
    let head = rope_prefix(rope, paren)?;
    let bytes = head.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let id_end = end;
    while end > 0 && is_ident_byte(bytes[end - 1]) {
        end -= 1;
    }
    let id_start = end;
    if id_start == id_end || bytes[id_start].is_ascii_digit() {
        return None;
    }
    let name = head.get(id_start..id_end)?.to_string();
    // Look at what sits before the identifier (after whitespace).
    let mut pre = id_start;
    while pre > 0 && bytes[pre - 1].is_ascii_whitespace() {
        pre -= 1;
    }
    // A `Namespace::name(` scoped / static call — read the single-segment
    // namespace before the `::`.
    if pre > 0 && bytes[pre - 1] == b':' {
        return read_scoped_namespace(&head, bytes, pre - 1, name);
    }
    // A `receiver.method(` call — read the receiver before the `.`.
    if pre > 0 && bytes[pre - 1] == b'.' {
        return read_method_receiver(&head, bytes, pre - 1, name);
    }
    Some(LexCallee::Free {
        name,
        is_ctor: preceding_word_is_new(&head, pre),
    })
}

/// Read the receiver of a `receiver.method(` call: a single bare
/// identifier immediately before the `.` at `dot`. A longer chain
/// (`a.b.method(`), a `Type::` scope, or an index/call result before the
/// receiver can't be resolved from text alone, so it is declined — the
/// HIR path covers those once the call is complete. `None` when no plain
/// identifier precedes the `.`.
fn read_method_receiver(head: &str, bytes: &[u8], dot: usize, method: String) -> Option<LexCallee> {
    let mut end = dot;
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let recv_end = end;
    while end > 0 && is_ident_byte(bytes[end - 1]) {
        end -= 1;
    }
    let recv_start = end;
    if recv_start == recv_end || bytes[recv_start].is_ascii_digit() {
        return None;
    }
    let receiver = head.get(recv_start..recv_end)?.to_string();
    // Anything other than a bare identifier before the receiver — a longer
    // dotted chain or a `Type::` scope — is too complex to resolve here.
    let mut pre = recv_start;
    while pre > 0 && bytes[pre - 1].is_ascii_whitespace() {
        pre -= 1;
    }
    if pre > 0 && (bytes[pre - 1] == b'.' || bytes[pre - 1] == b':') {
        return None;
    }
    Some(LexCallee::Method { receiver, method })
}

/// Read the namespace of a `Namespace::name(` scoped / static call: step
/// past the `::` ending at `colon` (`bytes[colon] == b':'`), then read a
/// single bare identifier immediately before it. A deeper scope or dotted
/// chain before the namespace (`A::B::c(`, `a.B::c(`) can't be resolved
/// from text alone, so it is declined — only a single-segment namespace
/// yields a `Scoped` callee. `None` when no plain identifier names it.
fn read_scoped_namespace(
    head: &str,
    bytes: &[u8],
    colon: usize,
    name: String,
) -> Option<LexCallee> {
    let mut end = colon;
    while end > 0 && bytes[end - 1] == b':' {
        end -= 1;
    }
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let ns_end = end;
    while end > 0 && is_ident_byte(bytes[end - 1]) {
        end -= 1;
    }
    let ns_start = end;
    if ns_start == ns_end || bytes[ns_start].is_ascii_digit() {
        return None;
    }
    let namespace = head.get(ns_start..ns_end)?.to_string();
    // Anything other than a plain start before the namespace — a deeper
    // `A::B::c(` scope or a `a.B::c(` chain — is too complex to resolve here.
    let mut pre = ns_start;
    while pre > 0 && bytes[pre - 1].is_ascii_whitespace() {
        pre -= 1;
    }
    if pre > 0 && (bytes[pre - 1] == b'.' || bytes[pre - 1] == b':') {
        return None;
    }
    Some(LexCallee::Scoped { namespace, name })
}

/// Whether the identifier ending at `end` in `head` is the keyword
/// `new` — the marker that the following identifier names a constructed
/// type rather than a free function.
fn preceding_word_is_new(head: &str, end: usize) -> bool {
    let bytes = head.as_bytes();
    let word_end = end;
    let mut start = end;
    while start > 0 && is_ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    head.get(start..word_end).is_some_and(|w| w == "new")
}

/// A byte that can appear inside an Axle identifier.
fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// The rope text in `[0, end)`, or `None` when `end` runs past the buffer.
fn rope_prefix(rope: &ropey::Rope, end: u32) -> Option<String> {
    let e = end as usize;
    if e > rope.len_bytes() {
        return None;
    }
    Some(rope.byte_slice(0..e).to_string())
}

/// Resolve a callee by name for the lexical fallback. A constructor
/// (`new Type(`) resolves to the type's `Type::__ctor`; a bare name
/// resolves to a top-level [`axle_hir_core::verdict::HirFunctionKind::Free`] function —
/// never a method body that merely shares the name, so the rendered
/// signature can't misattribute a `self`-taking method to a free call.
fn resolve_callee_by_name<'a>(
    hir: &'a HirProgram,
    name: &str,
    is_ctor: bool,
) -> Option<&'a HirFunction> {
    if is_ctor {
        let ctor_name = format!("{}{}", name, axle_hir_core::naming::CTOR_SUFFIX);
        hir.functions.iter().find(|f| f.name == ctor_name)
    } else {
        hir.functions.iter().find(|f| {
            f.name == name && matches!(f.kind, axle_hir_core::verdict::HirFunctionKind::Free)
        })
    }
}

/// Resolve a `receiver.method(` call to the method's `HirFunction`. The
/// receiver's declared type is looked up by name (the same resolution
/// completion uses for `receiver.|`), peeled to its class id, and the
/// instance method named `method` is found on the class or an inherited
/// base / trait. `None` when the receiver type or the method can't be
/// resolved — the help is declined rather than guessing a wrong overload.
fn resolve_method_callee<'a>(
    hir: &'a HirProgram,
    receiver: &str,
    method: &str,
    site: ReceiverSite,
) -> Option<&'a HirFunction> {
    let ty = site.declared_type_of(hir, receiver)?;
    let id = ty.peel_class_id()?;
    find_instance_method(hir, id, method, 0)
}

/// Resolve a `Namespace::name(` scoped / static call to its `HirFunction`.
/// The user [`axle_hir::program::HirTypeDef::Class`] whose declared name equals
/// `namespace` is found, and among its methods the `static fn` whose bare
/// name is `name` (skipping a synthetic function) is returned. `None` when
/// the namespace isn't a user class or it exposes no such static — a
/// stdlib-namespace static (`Console::log`) has no `HirFunction` body, so
/// it is declined rather than guessing.
fn resolve_scoped_callee<'a>(
    hir: &'a HirProgram,
    namespace: &str,
    name: &str,
) -> Option<&'a HirFunction> {
    for (_, def) in &hir.types {
        let (HirTypeDef::Class {
            name: class_name,
            methods,
            ..
        }
        | HirTypeDef::Exception {
            name: class_name,
            methods,
            ..
        }) = def
        else {
            continue;
        };
        if class_name != namespace {
            continue;
        }
        for &fid in methods {
            let Some(f) = hir.functions.get(fid.0 as usize) else {
                continue;
            };
            if !f.kind.is_static_method() || axle_hir_core::naming::is_synthetic_function(&f.name) {
                continue;
            }
            if f.member_name() == name {
                return Some(f);
            }
        }
    }
    None
}

/// Find the instance method named `method` on type `id`, walking inherited
/// bases and traits under the shared inheritance-depth cap so a
/// malformed cycle can't loop. Static methods are skipped — a `receiver.`
/// call is an instance dispatch.
fn find_instance_method<'a>(
    hir: &'a HirProgram,
    id: TypeId,
    method: &str,
    depth: u32,
) -> Option<&'a HirFunction> {
    if depth as usize > axle_common::limits::MAX_INHERITANCE_DEPTH {
        return None;
    }
    let (_, def) = hir.types.get(id.0 as usize)?;
    let (HirTypeDef::Class {
        methods,
        base,
        traits,
        ..
    }
    | HirTypeDef::Exception {
        methods,
        base,
        traits,
        ..
    }) = def
    else {
        return None;
    };
    for &fid in methods {
        let Some(f) = hir.functions.get(fid.0 as usize) else {
            continue;
        };
        if f.kind.is_static_method() {
            continue;
        }
        if f.member_name() == method {
            return Some(f);
        }
    }
    if let Some(b) = base {
        if let Some(f) = find_instance_method(hir, *b, method, depth + 1) {
            return Some(f);
        }
    }
    traits
        .iter()
        .find_map(|iface| find_instance_method(hir, *iface, method, depth + 1))
}
