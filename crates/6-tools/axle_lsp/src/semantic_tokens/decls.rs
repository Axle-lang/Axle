//! Declaration colouring — the names that *introduce* a binding or a type.
//!
//! `HirVisit` walks expressions, i.e. use sites; these are the definition
//! sites, read straight off the program's type table and each function's
//! parameter / local lists. Every identifier here carries the
//! [`Mod::Declaration`] modifier, plus the structural ones sema already
//! stamped (`static`, `async`, `abstract`, a body ⇒ `definition`).
//!
//! A declaration's stamped span is its *first token* (`class`, `pub`, `fn`, `@`,
//! `mut`), not its name, so every name here is recovered by [`binding_name_span`].
//! Painting the stamped span itself would put the type colour on the keyword and
//! hide the keyword colour the lexical layer gives it.

use axle_diagnostics::{SourceId, Span};
use axle_hir_core::naming;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::program::{HirField, HirFunction, HirProgram, HirTypeDef};

use axle_lexer::Token;

use super::collector::TokenCollector;
use super::legend::{Mod, Tok};
use crate::navigation::type_refs;

/// Colour every user type declaration head, plus its fields / variants /
/// trait-method signatures.
pub(super) fn color_type_defs(c: &mut TokenCollector, program: &HirProgram) {
    for (_, def) in &program.types {
        color_type_def(c, def);
    }
}

fn color_type_def(c: &mut TokenCollector, def: &HirTypeDef) {
    let decl = Mod::Declaration.bit();
    let ty = Tok::of_type_def(def);
    match def {
        HirTypeDef::Class {
            name,
            fields,
            type_params,
            span,
            ..
        } => {
            let head = color_head(c, *span, name, ty);
            // `class Box<T>` — colour the generic parameter list following
            // the class name. Non-empty only on the source template.
            color_generic_params(c, head, type_params);
            color_fields(c, fields);
        }
        HirTypeDef::Exception {
            name, fields, span, ..
        }
        | HirTypeDef::Struct {
            name, fields, span, ..
        } => {
            color_head(c, *span, name, ty);
            color_fields(c, fields);
        }
        HirTypeDef::Trait {
            name,
            methods,
            span,
            ..
        } => {
            color_head(c, *span, name, ty);
            for m in methods {
                // A defaulted method carries a body — mark it `Definition`
                // so editors shade it differently from an abstract contract.
                let method_mods = if m.has_default {
                    decl | Mod::Definition.bit()
                } else {
                    decl | Mod::Abstract.bit()
                };
                color_named(c, m.span, &m.name, Tok::Method, method_mods);
            }
        }
        HirTypeDef::Enum {
            name,
            variants,
            span,
            ..
        } => {
            color_head(c, *span, name, ty);
            for v in variants {
                color_named(c, v.span, &v.name, Tok::EnumMember, decl);
            }
        }
        HirTypeDef::Alias { name, span, .. } => {
            color_head(c, *span, name, ty);
        }
    }
}

/// Colour a type's name as a declaration and return its span, or the stamped
/// head span when the name cannot be found there (a generic-parameter scan
/// started from the head still reaches the `<`).
fn color_head(c: &mut TokenCollector, head: Span, name: &str, ty: Tok) -> Span {
    let bare = type_refs::bare_name(name);
    match binding_name_span(c, head, bare) {
        Some(span) => {
            c.push_mod(span, ty, Mod::Declaration.bit());
            span
        }
        None => head,
    }
}

/// Colour each field name as a property declaration.
fn color_fields(c: &mut TokenCollector, fields: &[HirField]) {
    for f in fields {
        color_named(c, f.span, &f.name, Tok::Property, Mod::Declaration.bit());
    }
}

/// Colour the identifier `name` found at or after `anchor`, a declaration's
/// stamped first-token span.
fn color_named(c: &mut TokenCollector, anchor: Span, name: &str, ty: Tok, mods: u32) {
    if let Some(span) = binding_name_span(c, anchor, name) {
        c.push_mod(span, ty, mods);
    }
}

/// Colour every top-level `let` / `const` global as a read-only binding
/// declaration (globals are compile-time constants in Axle).
///
/// A global's `span` covers only the `let` / `const` keyword, so the
/// token is anchored on the binding *name* recovered via
/// [`binding_name_span`] — painting the keyword span would both
/// mis-colour the keyword and leave the name uncoloured.
pub(super) fn color_globals(c: &mut TokenCollector, program: &HirProgram) {
    let mods = Mod::Declaration.bit() | Mod::Readonly.bit();
    for g in &program.globals {
        if g.span.source() != c.source {
            continue;
        }
        if let Some(span) = binding_name_span(c, g.span, &g.name) {
            c.push_mod(span, Tok::Variable, mods);
        }
    }
}

/// Colour a function's name, its parameters, and its locals at their
/// declaration sites. Constructors / destructors / synthesised functions
/// have no user-written name token (the `constructor` keyword and the
/// generated bodies), so only their parameters / locals are coloured.
pub(super) fn color_function_decl(c: &mut TokenCollector, f: &HirFunction) {
    if f.span.source() != c.source {
        return;
    }
    if let Some((name_ty, name_mods)) = name_token_kind(f) {
        if let Some(span) = name_span(c, f) {
            c.push_mod(span, name_ty, name_mods);
            // `fn id<T>(…)` — colour the generic parameter list that follows
            // the function name. Non-empty only on a generic free-function
            // template; empty for ordinary functions and specialisations.
            color_generic_params(c, span, &f.type_params);
        }
    }
    for p in &f.params {
        if p.name == naming::SELF_PARAM_NAME {
            continue;
        }
        // A parameter's span starts at its `mut` / `own` prefix when it has
        // one, so the name is searched for rather than assumed at the start.
        let mods = Mod::Declaration.bit() | c.bindings.param_modifiers(p.id);
        color_named(c, p.span, &p.name, Tok::Parameter, mods);
    }
    // A local's `span` covers its whole `let` statement; painting it would
    // emit a token overlapping every identifier on the line (the call, its
    // receiver, its args) and — because overlapping tokens render as the
    // outermost — whiten the binding. Anchor on the name instead.
    for l in &f.locals {
        let mods = Mod::Declaration.bit() | c.bindings.local_modifiers(l.id);
        color_named(c, l.span, &l.name, Tok::Variable, mods);
    }
}

/// The span of a binding's *name identifier*. A local's `span` covers the
/// whole `let` statement and a global's covers only the `let` / `const`
/// keyword, so neither is the name. Recover it by re-lexing a window from
/// the declaration start and taking the first identifier token spelled
/// `name` — the leading `let` / `const` / `pub` / `mut` keywords lex as
/// keyword tokens, never identifiers, so the first identifier match is the
/// binding name (its own initialiser can only mention `name` *after* the
/// binding position).
///
/// `None` for a span of another source (a stdlib or synthesised declaration),
/// whose offsets index a different text. The lex recovers from a stray
/// character, so a half-typed declaration keeps its name.
fn binding_name_span(c: &TokenCollector, decl_span: Span, name: &str) -> Option<Span> {
    if decl_span.source() != c.source {
        return None;
    }
    let start = decl_span.start() as usize;
    let end = (start + BINDING_LOOKAHEAD).min(c.rope.len_bytes());
    let slice = c.rope.get_byte_slice(start..end)?.to_string();
    let (toks, _) = axle_lexer::tokenize_recovering(&slice, SourceId::ANONYMOUS);
    let ident = toks
        .iter()
        .find(|t| matches!(&t.token, Token::Identifier(n) if n == name))?;
    Some(Span::with_source(
        decl_span.source(),
        start as u32 + ident.span.start(),
        start as u32 + ident.span.end(),
    ))
}

/// Byte look-ahead from a binding's declaration start, to find its
/// name identifier. A `let` / `const` header (modifiers, name, type
/// annotation) fits comfortably; the search stops at the first identifier
/// match regardless.
const BINDING_LOOKAHEAD: usize = 256;

/// Colour a generic parameter list `<T, U>` that follows a declaration's
/// name. `name_span` is the span of the type / function identifier; the
/// angle-bracketed parameters follow it directly in the source. Each
/// identifier inside the `<…>` whose text is one of the stamped
/// `type_params` is painted as a [`Tok::TypeParameter`] declaration.
///
/// The parameter names are read off the HIR (`type_params`), never
/// re-decided here: an identifier that is not a stamped parameter (a
/// future `<T: Bound>`, a stray token) is skipped rather than mis-coloured,
/// keeping the collector a transcriber of sema's facts.
fn color_generic_params(c: &mut TokenCollector, name_span: Span, type_params: &[String]) {
    if type_params.is_empty() {
        return;
    }
    let start = name_span.start() as usize;
    let end = (start + GENERIC_LOOKAHEAD).min(c.rope.len_bytes());
    let Some(text) = c.rope.get_byte_slice(start..end).map(|s| s.to_string()) else {
        return;
    };
    let Ok(toks) = axle_lexer::tokenize(&text) else {
        return;
    };
    let mut inside = false;
    for t in &toks {
        match &t.token {
            // The `<` opening the parameter list — everything up to its `>`
            // is the declaration. The leading name identifier precedes it,
            // so `inside` guards against colouring the name itself.
            Token::Less if !inside => inside = true,
            // The list closes at `>`; `(` / `{` bound the scan when the
            // source is malformed and the `>` is absent, so a same-named
            // identifier further into the signature is never reached.
            Token::Greater | Token::LParen | Token::LBrace => break,
            Token::Identifier(n) if inside && type_params.iter().any(|p| p == n) => {
                let span = Span::with_source(
                    name_span.source(),
                    start as u32 + t.span.start(),
                    start as u32 + t.span.end(),
                );
                c.push_mod(span, Tok::TypeParameter, Mod::Declaration.bit());
            }
            _ => {}
        }
    }
}

/// Byte look-ahead from a declaration's name used to find its generic
/// parameter list. A `<T, U, …>` header fits comfortably; the scan stops
/// at the closing `>` (or a following `(` / `{`) regardless.
const GENERIC_LOOKAHEAD: usize = 256;

/// The token type + modifiers for a function's *name*, or `None` when it
/// has no user-written name to colour (constructor / destructor /
/// synthesised function).
fn name_token_kind(f: &HirFunction) -> Option<(Tok, u32)> {
    if naming::is_synthetic_function(&f.name) {
        return None;
    }
    let (ty, kind_mods) = match f.kind {
        HirFunctionKind::Free => (Tok::Function, 0),
        HirFunctionKind::Method { .. } => (Tok::Method, 0),
        HirFunctionKind::StaticMethod { .. } => (Tok::Method, Mod::Static.bit()),
        HirFunctionKind::Constructor { .. } | HirFunctionKind::Destructor { .. } => return None,
    };
    let mut mods = Mod::Declaration.bit() | kind_mods;
    // A body present (not `extern "C"`) is a definition.
    if !f.is_native {
        mods |= Mod::Definition.bit();
    }
    if f.is_async {
        mods |= Mod::Async.bit();
    }
    Some((ty, mods))
}

/// The span of the function's *name identifier*. `HirFunction.span` covers
/// only the `fn` keyword, so the name is recovered by re-lexing the header
/// window — from the `fn` keyword to the body's opening brace — and taking
/// its first identifier. Every token that precedes the name in a header is
/// a keyword (`static` / `async` / `inline` / `extern "C"` / `abstract` / `fn`)
/// and the parameters / return type follow it, so the first identifier in
/// the window is unambiguously the name.
fn name_span(c: &TokenCollector, f: &HirFunction) -> Option<Span> {
    let start = f.span.start() as usize;
    // Bound the window at the body's `{` when present (a real source body),
    // else a fixed look-ahead — enough for any modifier-prefixed signature.
    let end = if f.body.span.source() == f.span.source() && (f.body.span.start() as usize) > start {
        f.body.span.start() as usize
    } else {
        (start + HEADER_LOOKAHEAD).min(c.rope.len_bytes())
    };
    let slice = c.rope.get_byte_slice(start..end)?.to_string();
    let toks = axle_lexer::tokenize(&slice).ok()?;
    let name = toks
        .iter()
        .find(|t| matches!(t.token, Token::Identifier(_)))?;
    Some(Span::with_source(
        f.span.source(),
        start as u32 + name.span.start(),
        start as u32 + name.span.end(),
    ))
}

/// Byte look-ahead from the `fn` keyword used to find a body-less function's
/// name (an `extern "C"` / `abstract` signature). A signature header — modifier
/// keywords, the name, parameters, the return type — fits comfortably; the
/// search stops at the first identifier regardless.
const HEADER_LOOKAHEAD: usize = 512;
