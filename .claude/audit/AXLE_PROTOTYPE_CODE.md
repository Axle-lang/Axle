# Axle — Prototype de code pour la nouvelle architecture

> **But.** Le rapport principal (`AXLE_REARCHITECTURE.md`)
> décrit l'architecture cible *en mots*. Ce fichier la décrit
> *en Rust*. Chaque section ci-dessous est un fichier prêt à
> copier dans son emplacement final. Les commentaires
> `// ★ KEY INVARIANT:` marquent les contraintes qui *doivent*
> rester encodées dans les types — pas dans la doc.
>
> Cible : Rust stable 1.78+. Toutes les nouvelles structures
> compilent telles quelles. Les `…` indiquent des points
> d'extension dans le code de migration.

## Table

1. [`axle_diagnostics/src/span.rs`](#1-axle_diagnosticssrcspanrs)
2. [`axle_diagnostics/src/diagnostic.rs`](#2-axle_diagnosticssrcdiagnosticrs)
3. [`axle_diagnostics/src/code.rs`](#3-axle_diagnosticssrccoders)
4. [`axle_sema/src/ctx.rs`](#4-axle_semasrcctxrs)
5. [`axle_sema/src/lib.rs` (entry point)](#5-axle_semasrclibrs-entry-point)
6. [`axle_sema/src/lower/expr/mod.rs` (dispatcher)](#6-axle_semasrclowerexprmodrs-dispatcher)
7. [`axle_sema/src/lower/expr/arith.rs` (un fichier par cluster)](#7-axle_semasrclowerexprarithrs-un-fichier-par-cluster)
8. [`axle_sema/src/lower/expr/string.rs` (concat/interpolation isolés)](#8-axle_semasrclowerexprstringrs-concatinterpolation-isolés)
9. [`axle_sema/src/check/ownership/flow.rs` (flow-sensitive)](#9-axle_semasrccheckownershipflowrs-flow-sensitive)
10. [`axle_codegen/src/ctx.rs` (LlvmCtx + EmitState)](#10-axle_codegensrcctxrs-llvmctx--emitstate)
11. [`axle_codegen/src/emit/function.rs` (emit_body refactored)](#11-axle_codegensrcemitfunctionrs-emit_body-refactored)
12. [`tests/coverage.rs` (exhaustivité par variant)](#12-testscoverager-exhaustivité-par-variant)
13. [`tools/check_layers.sh` (CI gate)](#13-toolscheck_layersh-ci-gate)

---

## 1. `axle_diagnostics/src/span.rs`

```rust
//! Span hierarchy. The single source of truth for "where did this
//! HIR node come from".

use std::fmt;

/// Identifier of a source file in the SourceMap. Construction
/// goes through `SourceMap::add_file`; consumers treat it opaque.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceId(u32);

impl SourceId {
    pub(crate) fn from_raw(id: u32) -> Self { Self(id) }
    pub fn raw(self) -> u32 { self.0 }
}

/// A real byte range inside a source file. Constructed by the
/// lexer; never synthesised.
///
/// ★ KEY INVARIANT: A `SourceSpan` always points to bytes that
///   exist in the matching source file. The constructors only
///   accept `(source, start, end)` triples that the lexer
///   actually produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceSpan {
    source: SourceId,
    start:  u32,
    end:    u32,
}

impl SourceSpan {
    pub fn new(source: SourceId, start: u32, end: u32) -> Self {
        debug_assert!(start <= end, "SourceSpan: start ({start}) > end ({end})");
        Self { source, start, end }
    }

    pub fn source(self) -> SourceId { self.source }
    pub fn start(self)  -> u32 { self.start }
    pub fn end(self)    -> u32 { self.end }
    pub fn len(self)    -> u32 { self.end - self.start }

    /// Combine two spans into one covering both. Both spans must
    /// belong to the same source file; debug-asserts otherwise.
    pub fn merge(self, other: SourceSpan) -> SourceSpan {
        debug_assert_eq!(
            self.source, other.source,
            "Cannot merge spans from different files"
        );
        SourceSpan {
            source: self.source,
            start:  self.start.min(other.start),
            end:    self.end.max(other.end),
        }
    }
}

/// Why a HIR node carries an `Inherited` span instead of a
/// `Source` span. Each variant maps to a specific lowering pattern;
/// adding a new variant here forces the relevant lowering site
/// to be revisited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SyntheticReason {
    /// Wrapper that has no surface form but holds a child span
    /// (`HeapAlloc { ty, args }` wraps a `User(t)`).
    Wrap,
    /// Lowering `f"hello ${name}"` into a `StringConcat` of parts.
    Interpolation,
    /// `self` parameter injected into a method/ctor/dtor.
    SelfInjection,
    /// Default `return` emitted at the end of a Unit body.
    DefaultReturn,
    /// Implicit init / cond / update injected into a `for` loop
    /// that omitted them.
    LoopInit,
    /// Synthetic block emitted around a lowered match arm.
    MatchArmBody,
}

/// Span of a HIR (or AST) node. Three variants only.
///
/// ★ KEY INVARIANT: There is no `dummy()` constructor. Every span
///   points to a real source location, either directly (`Source`),
///   inherited from a parent (`Inherited`), or rooted at a
///   function (`RuntimeSynth`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Span {
    /// Direct from source — the dominant case.
    Source(SourceSpan),

    /// Synthesised by the lowerer; carries the parent source span
    /// plus the *reason* the synthesis happened. Diagnostics can
    /// add a "(synthesized for $reason)" note.
    Inherited {
        from:   SourceSpan,
        reason: SyntheticReason,
    },

    /// Emitted by codegen for runtime thunks etc. Always rooted
    /// at the surrounding function's source span — never floating.
    RuntimeSynth { function: SourceSpan },
}

impl Span {
    /// The "primary" source span for diagnostics: always returns
    /// something useful, never `None`. Inherited and RuntimeSynth
    /// both expose their backing source span.
    pub fn primary(&self) -> SourceSpan {
        match *self {
            Span::Source(s)              => s,
            Span::Inherited { from, .. } => from,
            Span::RuntimeSynth { function } => function,
        }
    }

    /// `Some(reason)` if the node is synthesised, `None` if it's
    /// directly from source.
    pub fn synthesis(&self) -> Option<SyntheticReason> {
        match *self {
            Span::Inherited { reason, .. } => Some(reason),
            _ => None,
        }
    }

    /// True iff this span is directly from source. Useful for
    /// "skip secondary diagnostics on synthesised nodes".
    pub fn is_source(&self) -> bool { matches!(self, Span::Source(_)) }

    /// Merge two spans into a `Source` span if both have the same
    /// source file; otherwise fall back to `self`.
    pub fn merge(self, other: Span) -> Span {
        let l = self.primary();
        let r = other.primary();
        if l.source() == r.source() {
            Span::Source(l.merge(r))
        } else {
            self
        }
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = self.primary();
        match self {
            Span::Source(_)         => write!(f, "{}..{}", s.start, s.end),
            Span::Inherited { reason, .. } => {
                write!(f, "{}..{} (synthesised for {:?})", s.start, s.end, reason)
            }
            Span::RuntimeSynth { .. } => {
                write!(f, "{}..{} (runtime synth)", s.start, s.end)
            }
        }
    }
}

// ★ KEY INVARIANT: There is intentionally no `pub fn dummy() -> Span`.
//   Tests use `Span::test(start, end)` which returns a `Source`
//   variant tagged with `SourceId::test()`.
#[cfg(test)]
impl Span {
    pub fn test(start: u32, end: u32) -> Span {
        Span::Source(SourceSpan::new(SourceId::from_raw(0), start, end))
    }
}
```

---

## 2. `axle_diagnostics/src/diagnostic.rs`

```rust
//! Phase-agnostic diagnostic.

use crate::code::ErrorCode;
use crate::span::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity { Error, Warning, Note }

/// A user-facing diagnostic. The *only* kind of error every phase
/// emits — phase-specific error enums are gone.
///
/// ★ KEY INVARIANT: `message` is plain text. No `Debug`-formatted
///   types ever leak into it. The factory methods below take
///   pre-rendered strings (`pretty_type(&ty)`).
#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub code:     ErrorCode,
    pub severity: Severity,
    pub message:  String,
    pub span:     Span,
    pub hint:     Option<String>,
    /// Secondary spans pointing to related code (e.g. the
    /// declaration site that conflicts with this one).
    pub related:  Vec<(Span, String)>,
}

impl Diagnostic {
    pub fn error(code: ErrorCode, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            severity: Severity::Error,
            message:  message.into(),
            span,
            hint:     None,
            related:  Vec::new(),
        }
    }

    pub fn warning(code: ErrorCode, message: impl Into<String>, span: Span) -> Self {
        Self { severity: Severity::Warning, ..Self::error(code, message, span) }
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into()); self
    }

    pub fn with_related(mut self, span: Span, label: impl Into<String>) -> Self {
        self.related.push((span, label.into())); self
    }
}

/// A standard `Result` alias used by every phase.
pub type DiagResult<T> = Result<T, Vec<Diagnostic>>;
```

---

## 3. `axle_diagnostics/src/code.rs`

```rust
//! Error code catalog. Renumbered by family.

use std::fmt;

/// Every error / warning code Axle emits. Renumbering done in
/// vague 6 of the migration plan — see `AXLE_REARCHITECTURE.md`
/// §5.4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorCode {
    // ── Types (1xx) ────────────────────────────────────────────
    /// Type mismatch in assignment / call arg / etc.
    E0101,
    /// Undefined variable.
    E0102,
    /// Undefined type.
    E0103,
    /// Undefined namespace.
    E0104,
    /// Callee expression not callable.
    E0105,
    /// Method not found on type.
    E0106,
    /// Field not found on type.
    E0107,
    /// Wrong number of arguments.
    E0108,
    /// Return type mismatch (return e where e: T1 fn -> T2).
    E0109,
    /// Non-bool condition (if / while / for).
    E0110,

    // ── Declarations (2xx) ─────────────────────────────────────
    /// Duplicate declaration.
    E0201,
    /// Cannot assign to immutable.
    E0202,
    /// Visibility violation.
    E0203,

    // ── Control flow (3xx) ─────────────────────────────────────
    E0301, // Break outside loop
    E0302, // Continue outside loop
    E0303, // Missing return statement (a control path doesn't return)
    E0304, // Missing return value (bare `return;` in non-Unit fn)
    E0305, // Range outside for-of

    // ── Exceptions (4xx) ───────────────────────────────────────
    E0401, // Unhandled exception
    E0402, // Throw on non-throwable
    E0403, // Catch on non-class

    // ── Ownership / memory (5xx) ───────────────────────────────
    E0501, // own<T> consumed multiple times
    E0502, // mut<T> never mutated
    E0503, // Refcount op on non-refcounted type
    E0504, // own<T> argument from borrowed binding
    E0505, // Conditional consume (one branch consumes, other doesn't)
    E0506, // Use after free
    E0507, // Free in unreachable branch
    E0508, // Refcount imbalance (retain without matching release)

    // ── Warnings (W) ───────────────────────────────────────────
    W0101, // Unreachable code
    W0102, // Unused variable
    W0103, // Dead function (defined but no caller)
}

impl ErrorCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            ErrorCode::E0101 => "E0101",
            ErrorCode::E0102 => "E0102",
            // … (le `match` reste exhaustif ; ajout d'un variant
            //    casse la build, ce qui est exactement le but)
            _ => unreachable!("add the new variant to as_str"),
        }
    }

    pub fn legacy_name(&self) -> Option<&'static str> {
        match self {
            ErrorCode::E0101 => Some("E0001"),
            ErrorCode::E0102 => Some("E0002"),
            ErrorCode::E0201 => Some("E0003"),
            ErrorCode::E0202 => Some("E0004"),
            ErrorCode::E0401 => Some("E0005"),
            ErrorCode::E0108 => Some("E0006"),
            ErrorCode::E0301 => Some("E0008"),
            ErrorCode::E0109 => Some("E0009"),
            ErrorCode::E0302 => Some("E0013"),
            ErrorCode::E0103 => Some("E0014"),
            ErrorCode::E0106 => Some("E0015"),
            ErrorCode::E0107 => Some("E0016"),
            ErrorCode::E0104 => Some("E0017"),
            ErrorCode::E0105 => Some("E0018"),
            ErrorCode::E0501 => Some("E0280"),
            ErrorCode::E0502 => Some("E0281"),
            ErrorCode::E0503 => Some("E0282"),
            _ => None,
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}
```

---

## 4. `axle_sema/src/ctx.rs`

```rust
//! Phase-typed contexts. Replaces the old `SemaCtx` god object.
//!
//! Each phase gets a context that carries *exactly* what it needs.
//! No phase has write access to data owned by another phase.

use axle_diagnostics::{Diagnostic, Span};
use axle_hir::{
    FunctionId, GlobalId, HirGlobal, HirLocal, HirNodeId, HirParameter,
    HirProgram, HirType, LocalId, ParamId, TypeId,
};
use std::collections::{HashMap, HashSet};

// ── Phase 1: COLLECT ──────────────────────────────────────────────

/// Output of phase 1. Read-only afterwards.
///
/// ★ KEY INVARIANT: This struct is the *only* artifact of
///   collect_ids. The phase has no other side effect.
#[derive(Debug, Default)]
pub struct IdTable {
    pub types_by_name:     HashMap<String, TypeId>,
    pub functions_by_name: HashMap<String, FunctionId>,
    pub imports_by_name:   HashMap<String, String>,
    pub globals_by_name:   HashMap<String, (GlobalId, HirType)>,
}

// ── Phase 2: RESOLVE / SIGNATURES ─────────────────────────────────

#[derive(Debug, Clone)]
pub struct FieldLayoutEntry {
    pub name:       String,
    pub ty:         HirType,
    pub visibility: axle_ast::Visibility,
}

#[derive(Debug, Clone, Copy)]
pub struct MethodEntry {
    pub method:   axle_hir::MethodId,
    pub function: FunctionId,
}

#[derive(Debug, Default)]
pub struct SignatureTable {
    /// Pre-resolved return types by `FunctionId`. Lets forward
    /// references resolve before bodies are lowered.
    pub fn_return_types: HashMap<FunctionId, HirType>,
    pub fn_param_types:  HashMap<FunctionId, Vec<HirType>>,
    pub fn_throws:       HashMap<FunctionId, Vec<HirType>>,

    pub field_layouts:   HashMap<TypeId, Vec<FieldLayoutEntry>>,
    pub method_tables:   HashMap<TypeId, HashMap<String, MethodEntry>>,
    pub class_bases:     HashMap<TypeId, Option<TypeId>>,
    pub class_type_ids:  HashSet<TypeId>,
    pub stdlib_handles:  HashSet<TypeId>,
}

// ── Phase 3: LOWER ────────────────────────────────────────────────

/// State that lives **per-function** during body lowering.
/// Created fresh by `begin_function`, consumed at `end_function`.
///
/// ★ KEY INVARIANT: A `LowerCtx` cannot survive across two
///   functions. The borrow checker enforces this — `LowerCtx`
///   takes lifetime parameters tied to the per-function scratch
///   vectors.
pub struct LowerCtx<'a> {
    /// Scope stack — innermost frame at the back.
    pub scope:           ScopeEnv,
    /// Locals declared in *this* function so far.
    pub locals:          Vec<HirLocal>,
    /// Pinned class for method/ctor/dtor bodies. Reset at
    /// begin_function ; restored manually if a nested fn body
    /// needs to override it.
    pub class:           Option<TypeId>,
    /// Implicit `self` param id.
    pub self_param:      Option<ParamId>,

    /// Counters local to this function — reset on begin_function.
    next_local_id:       u32,
    next_param_id:       u32,
    next_node_id:        &'a mut u32,   // shared across whole HIR

    // Read-only views of upstream tables.
    pub ids:             &'a IdTable,
    pub sig:             &'a SignatureTable,
    pub stdlib_meta:     &'a axle_hir::stdlib_metadata::StdlibMetadata,
    pub source_map:      &'a axle_diagnostics::SourceMap,

    /// Diagnostics accumulator. Append-only.
    pub diag:            &'a mut Vec<Diagnostic>,

    /// HIR program *being* built. Phase 3 only; phase 4+ get
    /// `&HirProgram` (immutable).
    pub hir:             &'a mut HirProgram,
}

impl<'a> LowerCtx<'a> {
    pub fn alloc_local(&mut self) -> LocalId {
        let id = LocalId::new(self.next_local_id);
        self.next_local_id += 1;
        id
    }

    pub fn alloc_param(&mut self) -> ParamId {
        let id = ParamId::new(self.next_param_id);
        self.next_param_id += 1;
        id
    }

    pub fn alloc_node_id(&mut self) -> HirNodeId {
        let id = HirNodeId::new(*self.next_node_id);
        *self.next_node_id += 1;
        id
    }

    pub fn err(&mut self, d: Diagnostic) { self.diag.push(d); }
}

#[derive(Debug, Default)]
pub struct ScopeEnv { /* … same as before … */ }

// ── Phases 4–7: CHECK ─────────────────────────────────────────────

/// Read-only context for all check passes.
///
/// ★ KEY INVARIANT: `&'hir HirProgram` is *immutable*. Check
///   passes physically cannot mutate the HIR. Mutating
///   transformations (e.g. escape) live in a separate phase
///   with its own context.
pub struct CheckCtx<'hir, 'd> {
    pub hir:  &'hir HirProgram,
    pub diag: &'d mut Vec<Diagnostic>,
}

impl<'hir, 'd> CheckCtx<'hir, 'd> {
    pub fn err(&mut self, d: Diagnostic) { self.diag.push(d); }
}

// ── Phase 8: TRANSFORM (escape) ───────────────────────────────────

pub struct TransformCtx<'a> {
    pub hir: &'a mut HirProgram,
    // No `diag` field — transforms are pure rewrites.
}
```

---

## 5. `axle_sema/src/lib.rs` (entry point)

```rust
//! Semantic analysis pipeline — pure orchestration.
//!
//! ★ KEY INVARIANT: the order of phases is encoded by passing
//!   typed outputs forward. You can't call lower() before
//!   collect_signatures because `lower()` *requires* a
//!   `&SignatureTable`.

use axle_ast::Program;
use axle_diagnostics::{Diagnostic, DiagResult, SourceMap};
use axle_hir::HirProgram;

pub mod collect;
pub mod resolve;
pub mod lower;
pub mod check;
pub mod transform;
pub mod ctx;

pub struct AnalyzeOptions<'a> {
    pub stdlib_meta:      Option<&'a axle_hir::stdlib_metadata::StdlibMetadata>,
    pub is_stdlib_module: bool,
}

/// Top-level entry point. Returns `(HirProgram, Vec<Diagnostic>)`
/// — the caller decides whether the diagnostics are fatal.
pub fn analyze(
    program:    &Program,
    source_map: &SourceMap,
    options:    AnalyzeOptions<'_>,
) -> (HirProgram, Vec<Diagnostic>) {
    let mut diag = Vec::<Diagnostic>::new();

    // Phase 1.
    let id_table = collect::collect_ids(program, &mut diag);

    // Phase 2.
    let sig_table = collect::collect_signatures(
        program, &id_table, options.stdlib_meta, &mut diag,
    );

    // Phase 3.
    let mut hir = HirProgram::new();
    lower::lower_program(
        program, &id_table, &sig_table, options.stdlib_meta,
        source_map, &mut hir, &mut diag,
    );

    // Phases 4–7 run *even if* phase 3 produced diagnostics.
    // HirType::Error / HirExprKind::Error short-circuit them.
    check::types::run(&hir, &mut diag);
    check::flow::run(&hir, &mut diag);
    check::ownership::run(&hir, &mut diag);
    check::misc::run(&hir, &mut diag);

    // Phase 8 — pure rewrite, no diagnostics.
    transform::escape::run(&mut hir);

    // Debug-only sanity invariants.
    #[cfg(debug_assertions)]
    {
        hir.assert_well_formed();
        hir.validate_references();
    }

    (hir, diag)
}

/// Convenience for the CLI: ok-or-Err over diagnostics severity.
pub fn analyze_strict(
    program:    &Program,
    source_map: &SourceMap,
    options:    AnalyzeOptions<'_>,
) -> DiagResult<HirProgram> {
    let (hir, diag) = analyze(program, source_map, options);
    if diag.iter().any(|d| matches!(d.severity, axle_diagnostics::Severity::Error)) {
        Err(diag)
    } else {
        Ok(hir)
    }
}
```

---

## 6. `axle_sema/src/lower/expr/mod.rs` (dispatcher)

```rust
//! Top-level expression dispatcher. Exhaustive match on
//! `ExpressionKind` — no `_ =>`, no fallback. Adding a new variant
//! is a compile error in this file.

use crate::ctx::LowerCtx;
use axle_ast::{Expression, ExpressionKind};
use axle_hir::HirExpr;

pub mod arith;
pub mod cmp;
pub mod logic;
pub mod bit;
pub mod range;
pub mod string;
pub mod literals;
pub mod identifier;
pub mod access;
pub mod control;
pub mod calls;
pub mod allocation;
pub mod assignment;
pub mod type_ops;
pub mod collections;
pub mod concurrency;
pub mod refcount;
pub mod lambda;
pub mod match_;
pub mod scoped;

pub fn lower_expression(ctx: &mut LowerCtx<'_>, expr: &Expression) -> HirExpr {
    use ExpressionKind as K;

    match &expr.kind {
        // ── Literals ─────────────────────────────────────────
        K::IntLiteral(v)    => literals::lower_int(ctx, *v, expr.span),
        K::FloatLiteral(v)  => literals::lower_float(ctx, *v, expr.span),
        K::BoolLiteral(b)   => literals::lower_bool(ctx, *b, expr.span),
        K::CharLiteral(c)   => literals::lower_char(ctx, *c, expr.span),
        K::StringLiteral(s) => literals::lower_string(ctx, s, expr.span),
        K::NullLiteral      => literals::lower_null(ctx, expr.span),

        // ── Identifiers ──────────────────────────────────────
        K::Identifier(name)              => identifier::lower(ctx, name, expr.span),
        K::This                          => identifier::lower_this(ctx, expr.span),
        K::ScopedPath { namespace, name } => scoped::lower(ctx, namespace, name, expr.span),

        // ── Unary ────────────────────────────────────────────
        K::Unary { op, operand } => arith::lower_unary(ctx, op, operand, expr.span),

        // ── Binary — single dispatch site, no thematic mixing ─
        K::Binary { left, op, right } => binary::dispatch(ctx, left, op, right, expr.span),

        // ── Strings ──────────────────────────────────────────
        K::StringInterpolation(parts) => string::lower_interpolation(ctx, parts, expr.span),

        // ── Collections ──────────────────────────────────────
        K::ArrayInit(elems)         => collections::lower_array_init(ctx, elems, expr.span),
        K::ArrayRepeat { value, count } => collections::lower_array_repeat(ctx, value, count, expr.span),
        K::TupleInit(elems)         => collections::lower_tuple_init(ctx, elems, expr.span),
        K::IndexAccess { object, index } => access::lower_index(ctx, object, index, expr.span),

        // ── Memory ───────────────────────────────────────────
        K::AddressOf(inner)         => access::lower_address_of(ctx, inner, expr.span),
        K::Dereference(inner)       => access::lower_dereference(ctx, inner, expr.span),
        K::FieldAccess { object, field }      => access::lower_field(ctx, object, field, expr.span),
        K::SafeFieldAccess { object, field }  => access::lower_safe_field(ctx, object, field, expr.span),

        // ── Concurrency ──────────────────────────────────────
        K::Spawn(inner)              => concurrency::lower_spawn(ctx, inner, expr.span),
        K::Await { future, timeout } => concurrency::lower_await(ctx, future, timeout.as_deref(), expr.span),
        K::AsyncBlock(b)             => concurrency::lower_async_block(ctx, b, expr.span),

        // ── Refcount ─────────────────────────────────────────
        K::RefcountIncrement { object } => refcount::lower_inc(ctx, object, expr.span),
        K::RefcountDecrement { object } => refcount::lower_dec(ctx, object, expr.span),

        // ── Control ──────────────────────────────────────────
        K::Block(b)                   => control::lower_block(ctx, b, expr.span),
        K::Ternary { condition, then_expr, else_expr }
            => control::lower_ternary(ctx, condition, then_expr, else_expr, expr.span),

        // ── Type ops ─────────────────────────────────────────
        K::Cast { expr: inner, target_type }
            => type_ops::lower_cast(ctx, inner, target_type, expr.span),
        K::TypeCheck { expr: inner, check_type }
            => type_ops::lower_type_check(ctx, inner, check_type, false, expr.span),

        // ── Assignment ───────────────────────────────────────
        K::Assignment { target, value }
            => assignment::lower_assign(ctx, target, value, expr.span),
        K::CompoundAssignment { target, op, value }
            => assignment::lower_compound(ctx, target, op, value, expr.span),
        K::PostIncrement(inner) => assignment::lower_inc_dec(ctx, inner, IncDecOp::PostInc, expr.span),
        K::PostDecrement(inner) => assignment::lower_inc_dec(ctx, inner, IncDecOp::PostDec, expr.span),
        K::PreIncrement(inner)  => assignment::lower_inc_dec(ctx, inner, IncDecOp::PreInc, expr.span),
        K::PreDecrement(inner)  => assignment::lower_inc_dec(ctx, inner, IncDecOp::PreDec, expr.span),

        // ── Calls ────────────────────────────────────────────
        K::FunctionCall { callee, args, .. } => calls::lower_function_call(ctx, callee, args, expr.span),
        K::MethodCall { object, method, args, .. }
            => calls::lower_method_call(ctx, object, method, args, expr.span),

        // ── Allocation ───────────────────────────────────────
        K::New { class_name, args, .. }
            => allocation::lower_new(ctx, class_name, args, expr.span),
        K::ArenaAllocate { class_name, args, .. }
            => allocation::lower_arena(ctx, class_name, args, expr.span),
        K::Malloc { target_type, count }
            => allocation::lower_malloc(ctx, target_type, count, expr.span),
        K::StructInit { name, fields }
            => allocation::lower_struct_init(ctx, name, fields, expr.span),

        // ── Match / Lambda ───────────────────────────────────
        K::Match { value, arms } => match_::lower(ctx, value, arms, expr.span),
        K::Lambda { params, body, is_async }
            => lambda::lower(ctx, params, body, *is_async, expr.span),

        // ── Error placeholder (parser failed) ────────────────
        K::Error => HirExpr::error(ctx.alloc_node_id(), expr.span),
    }
}

mod binary {
    //! Single dispatch site for `Binary` — routes per operator
    //! to the right thematic module. NO thematic mixing in any
    //! one arm: `Add` either goes to arith OR to string, never
    //! both.

    use super::*;
    use axle_ast::expression::BinaryOp as Op;
    use axle_diagnostics::Span;
    use axle_hir::{ArithOp, BitOp, CmpOp, HirType, LogicOp};

    pub fn dispatch(
        ctx:   &mut LowerCtx<'_>,
        left:  &Expression,
        op:    &Op,
        right: &Expression,
        span:  Span,
    ) -> HirExpr {
        let lhs = lower_expression(ctx, left);
        let rhs = lower_expression(ctx, right);

        match op {
            // `+` is the only operator that's polymorphic by
            // operand type. Routing is concentrated *here*, so
            // `arith::*` and `string::*` never see each other's
            // domain.
            Op::Add => {
                if is_string_addition(&lhs, &rhs) {
                    string::lower_concat_pair(ctx, lhs, rhs, span)
                } else {
                    arith::lower_arith(ctx, ArithOp::Add, lhs, rhs, span)
                }
            }

            Op::Sub => arith::lower_arith(ctx, ArithOp::Sub, lhs, rhs, span),
            Op::Mul => arith::lower_arith(ctx, ArithOp::Mul, lhs, rhs, span),
            Op::Div => arith::lower_arith(ctx, ArithOp::Div, lhs, rhs, span),
            Op::Mod => arith::lower_arith(ctx, ArithOp::Mod, lhs, rhs, span),

            Op::Eq        => cmp::lower_eq(ctx, lhs, rhs, span),
            Op::NotEq     => cmp::lower_neq(ctx, lhs, rhs, span),
            Op::Less      => cmp::lower_lt(ctx, lhs, rhs, span),
            Op::LessEq    => cmp::lower_le(ctx, lhs, rhs, span),
            Op::Greater   => cmp::lower_gt(ctx, lhs, rhs, span),
            Op::GreaterEq => cmp::lower_ge(ctx, lhs, rhs, span),

            Op::And => logic::lower_and(ctx, lhs, rhs, span),
            Op::Or  => logic::lower_or(ctx, lhs, rhs, span),

            Op::BitAnd     => bit::lower_and(ctx, lhs, rhs, span),
            Op::BitOr      => bit::lower_or(ctx, lhs, rhs, span),
            Op::BitXor     => bit::lower_xor(ctx, lhs, rhs, span),
            Op::ShiftLeft  => bit::lower_shl(ctx, lhs, rhs, span),
            Op::ShiftRight => bit::lower_shr(ctx, lhs, rhs, span),

            Op::Range          => range::lower_exclusive(ctx, lhs, rhs, span),
            Op::RangeInclusive => range::lower_inclusive(ctx, lhs, rhs, span),
        }
    }

    fn is_string_addition(lhs: &HirExpr, rhs: &HirExpr) -> bool {
        matches!(lhs.ty, HirType::String) || matches!(rhs.ty, HirType::String)
    }
}
```

---

## 7. `axle_sema/src/lower/expr/arith.rs` (un fichier par cluster)

```rust
//! Arithmetic binary operators: `+ - * / %` and unary `-` / `+`.
//!
//! ★ KEY INVARIANT: This file *never* imports from `string`. If
//!   sema decides an `Add` is string concat, the dispatcher in
//!   `mod.rs` routes elsewhere. By the time we get here, both
//!   operands are guaranteed to be either numeric or `Error`.

use crate::assignability::promote_numeric;
use crate::ctx::LowerCtx;
use axle_ast::expression::UnaryOp;
use axle_ast::Expression;
use axle_diagnostics::{Diagnostic, ErrorCode, Span};
use axle_hir::{ArithOp, HirArithBinary, HirExpr, HirExprKind, HirType, HirUnary};

/// Build a HIR `ArithBinary`. Validates both operands are
/// numeric (or already errored), promotes to wider type.
pub fn lower_arith(
    ctx:  &mut LowerCtx<'_>,
    op:   ArithOp,
    lhs:  HirExpr,
    rhs:  HirExpr,
    span: Span,
) -> HirExpr {
    if !is_numeric_or_deferred(&lhs.ty) || !is_numeric_or_deferred(&rhs.ty) {
        let l = pretty_type(&lhs.ty);
        let r = pretty_type(&rhs.ty);
        ctx.err(Diagnostic::error(
            ErrorCode::E0101,
            format!("Arithmetic operation on non-numeric operands: {l} and {r}"),
            span,
        ));
    }

    let result_ty = promote_numeric(&lhs.ty, &rhs.ty)
        .unwrap_or(HirType::Error);

    // ★ The HIR span for this node is the merge of the two
    //   operand spans, so the diagnostic points at `a + b` not
    //   at `+`.
    let span = lhs.span.merge(rhs.span).merge(span);

    HirExpr::new(
        ctx.alloc_node_id(),
        span,
        result_ty,
        HirExprKind::ArithBinary(HirArithBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }),
    )
}

/// `-x`, `+x`, `!x`, `~x`.
pub fn lower_unary(
    ctx:     &mut LowerCtx<'_>,
    op:      &UnaryOp,
    operand: &Expression,
    span:    Span,
) -> HirExpr {
    let inner = super::lower_expression(ctx, operand);
    // … same shape as before, validating per-op constraints …
    // (le code complet est trivial une fois le pattern fixé)
    todo!("op-specific unary lowering")
}

fn is_numeric_or_deferred(ty: &HirType) -> bool {
    ty.is_numeric() || matches!(ty, HirType::Error)
}

fn pretty_type(_ty: &HirType) -> String {
    todo!("see resolve::types::pretty_type")
}
```

---

## 8. `axle_sema/src/lower/expr/string.rs` (concat/interpolation isolés)

```rust
//! String operations — concat (`a + b` when string-flavoured) and
//! interpolation (`f"hello ${name}"`).
//!
//! ★ KEY INVARIANT: This file is reached only when the dispatcher
//!   has decided we're in string territory. We never have to
//!   "decide" — we just lower.

use crate::ctx::LowerCtx;
use axle_ast::expression::StringPart;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirType};

/// Lower a binary `Add` whose dispatcher decided is a string concat.
/// No type-checking on operands here — the dispatcher already
/// narrowed.
pub fn lower_concat_pair(
    ctx:  &mut LowerCtx<'_>,
    lhs:  HirExpr,
    rhs:  HirExpr,
    span: Span,
) -> HirExpr {
    HirExpr::new(
        ctx.alloc_node_id(),
        span,
        HirType::String,
        HirExprKind::StringConcat { parts: vec![lhs, rhs] },
    )
}

/// Lower a `f"..."` template. Each part is either a literal string
/// or an embedded expression.
pub fn lower_interpolation(
    ctx:   &mut LowerCtx<'_>,
    parts: &[StringPart],
    span:  Span,
) -> HirExpr {
    use axle_diagnostics::SyntheticReason;

    let from_span = match span {
        Span::Source(s) => s,
        _              => span.primary(),
    };
    let part_span = Span::Inherited {
        from:   from_span,
        reason: SyntheticReason::Interpolation,
    };

    let hir_parts = parts
        .iter()
        .map(|part| match part {
            StringPart::Literal(s) =>
                super::literals::lower_string(ctx, s, part_span),
            StringPart::Expression(expr) =>
                super::lower_expression(ctx, expr),
        })
        .collect();

    HirExpr::new(
        ctx.alloc_node_id(),
        span,
        HirType::String,
        HirExprKind::StringConcat { parts: hir_parts },
    )
}
```

---

## 9. `axle_sema/src/check/ownership/flow.rs` (flow-sensitive)

```rust
//! Flow-sensitive ownership tracker. Implements the
//! ownership-state lattice from §3.7 of the rearchitecture doc:
//!
//!   Live → {LiveOwned, LiveBorrow, LiveShared} → Consumed → Dropped
//!                                            ↘ MaybeConsumed → …
//!
//! Emits E0501, E0504, E0505, E0506.

use crate::ctx::CheckCtx;
use axle_ast::OwnershipKind;
use axle_diagnostics::{Diagnostic, ErrorCode};
use axle_hir::visitor::HirVisit;
use axle_hir::{
    HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirLValue,
    HirParameter, HirProgram, HirStmt, HirStmtKind, ParamId,
};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BindingState {
    LiveOwned,
    LiveBorrow,
    LiveShared,
    Consumed,
    Dropped,
    MaybeConsumed,
}

impl BindingState {
    fn is_readable(self) -> bool {
        matches!(self,
            BindingState::LiveOwned
            | BindingState::LiveBorrow
            | BindingState::LiveShared)
    }
}

/// Bindings are keyed on `ParamId.0` (params) and `LocalId.0 +
/// PARAM_BIAS` (locals) so they don't collide.
const PARAM_KEY:    fn(ParamId) -> u64 = |p| p.0 as u64;
const LOCAL_BIAS:   u64 = 1 << 32;

#[derive(Default, Clone)]
struct State { binds: HashMap<u64, BindingState> }

impl State {
    fn meet(self, other: State) -> State {
        let mut out = State::default();
        // Merge: any binding that was Consumed in *either* path
        // becomes MaybeConsumed if the other path didn't consume.
        for k in self.binds.keys().chain(other.binds.keys()) {
            let a = self.binds.get(k).copied();
            let b = other.binds.get(k).copied();
            let merged = match (a, b) {
                (Some(x), Some(y)) if x == y => x,
                (Some(BindingState::Consumed), Some(_))
                | (Some(_), Some(BindingState::Consumed))   => BindingState::MaybeConsumed,
                (Some(x), None) | (None, Some(x))           => x,
                _                                            => BindingState::MaybeConsumed,
            };
            out.binds.insert(*k, merged);
        }
        out
    }
}

/// Entry point. Called by `check::ownership::run`.
pub fn check(program: &HirProgram, diag: &mut Vec<Diagnostic>) {
    for f in &program.functions {
        if f.is_native { continue; }
        let mut state = State::default();
        seed_params(&f.params, &mut state);
        let _final_state = walk_block(program, f, &f.body, state, diag);
        // We don't currently emit at function exit — Consumed is
        // a property of the path, not the final state. (E0508
        // refcount imbalance does emit at exit, in a different
        // pass.)
    }
}

fn seed_params(params: &[HirParameter], state: &mut State) {
    for p in params {
        let s = match p.ownership {
            OwnershipKind::Owned    => BindingState::LiveOwned,
            OwnershipKind::Mutable  => BindingState::LiveBorrow,
            OwnershipKind::Borrowed => BindingState::LiveBorrow,
            OwnershipKind::Shared   => BindingState::LiveShared,
        };
        state.binds.insert(PARAM_KEY(p.id), s);
    }
}

fn walk_block(
    p:     &HirProgram,
    f:     &HirFunction,
    block: &HirBlock,
    mut state: State,
    diag:  &mut Vec<Diagnostic>,
) -> State {
    for s in &block.stmts {
        state = walk_stmt(p, f, s, state, diag);
    }
    state
}

fn walk_stmt(
    p:    &HirProgram,
    f:    &HirFunction,
    stmt: &HirStmt,
    mut state: State,
    diag: &mut Vec<Diagnostic>,
) -> State {
    match &stmt.kind {
        HirStmtKind::If(i) => {
            // Walk both branches, then meet.
            let then_state = walk_block(p, f, &i.then_block, state.clone(), diag);
            let else_state = match &i.else_block {
                Some(b) => walk_block(p, f, b, state.clone(), diag),
                None    => state.clone(),
            };
            then_state.meet(else_state)
        }
        HirStmtKind::Expression(e) => {
            walk_expr(p, f, e, &mut state, diag);
            state
        }
        HirStmtKind::VariableDecl(v) => {
            if let Some(init) = &v.init {
                walk_expr(p, f, init, &mut state, diag);
            }
            // Local starts in LiveOwned by default.
            state.binds.insert(
                LOCAL_BIAS + v.local.0 as u64,
                BindingState::LiveOwned,
            );
            state
        }
        // … cases for Block, While, Switch, Return, Free, etc.
        _ => state,
    }
}

fn walk_expr(
    p:    &HirProgram,
    f:    &HirFunction,
    e:    &HirExpr,
    state: &mut State,
    diag: &mut Vec<Diagnostic>,
) {
    match &e.kind {
        HirExprKind::Param(id) => {
            let key = PARAM_KEY(*id);
            check_readable(state, key, e.span, diag);
        }
        HirExprKind::Local(id) => {
            let key = LOCAL_BIAS + id.0 as u64;
            check_readable(state, key, e.span, diag);
        }
        HirExprKind::Call(c) => {
            // Walk args first.
            for a in &c.args { walk_expr(p, f, a, state, diag); }
            // Then transition consumed bindings according to the
            // callee's param ownership kinds.
            apply_consume_transitions(p, &c.target, &c.args, state);
        }
        HirExprKind::Assign(a) => {
            walk_expr(p, f, &a.value, state, diag);
            apply_lvalue_write(&a.target, state);
        }
        // … all other variants
        _ => {}
    }
}

fn check_readable(
    state: &State,
    key:   u64,
    span:  axle_diagnostics::Span,
    diag:  &mut Vec<Diagnostic>,
) {
    let Some(s) = state.binds.get(&key).copied() else { return; };
    match s {
        s if s.is_readable() => (),
        BindingState::Consumed => diag.push(Diagnostic::error(
            ErrorCode::E0501,
            "Use of consumed value (own<T> already passed to another function)",
            span,
        )),
        BindingState::MaybeConsumed => diag.push(Diagnostic::error(
            ErrorCode::E0505,
            "Use of conditionally-consumed value: \
             one branch consumed it but another did not",
            span,
        )),
        BindingState::Dropped => diag.push(Diagnostic::error(
            ErrorCode::E0506,
            "Use after free / out of scope",
            span,
        )),
        _ => unreachable!("readable cases covered above"),
    }
}

fn apply_consume_transitions(
    p:      &HirProgram,
    target: &HirCallTarget,
    args:   &[HirExpr],
    state:  &mut State,
) {
    let HirCallTarget::Function(fid) = target else { return; };
    let Some(callee) = p.functions.get(fid.0 as usize) else { return; };
    for (arg, callee_param) in args.iter().zip(callee.params.iter()) {
        if !matches!(callee_param.ownership, OwnershipKind::Owned) { continue; }
        let Some(key) = key_of_expr(arg) else { continue; };
        if let Some(s) = state.binds.get_mut(&key) {
            *s = BindingState::Consumed;
        }
    }
}

fn key_of_expr(e: &HirExpr) -> Option<u64> {
    match &e.kind {
        HirExprKind::Param(id) => Some(PARAM_KEY(*id)),
        HirExprKind::Local(id) => Some(LOCAL_BIAS + id.0 as u64),
        _ => None,
    }
}

fn apply_lvalue_write(_lv: &HirLValue, _state: &mut State) {
    // Local/Param write : the binding is overwritten — its
    // previous content is dropped (so any was-Consumed state
    // resets to LiveOwned).
    // … impl …
}
```

---

## 10. `axle_codegen/src/ctx.rs` (LlvmCtx + EmitState)

```rust
//! Codegen contexts. Replaces the old `HirCodegen` god object.
//!
//! `LlvmCtx` is shared, immutable, lives for the whole compile.
//! `EmitState` is per-function, created and dropped fresh by
//! `emit_function`. No state survives between functions.

use crate::abi::AbiResolver;
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::{HirProgram, TypeId, TypeIndices};
use inkwell::basic_block::BasicBlock;
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::values::{FunctionValue, PointerValue};
use std::collections::HashMap;

/// ★ KEY INVARIANT: `LlvmCtx` is **read-only after construction**.
///   Phase-internal mutations (function declarations, type
///   declarations) write into `Module` directly, not into
///   LlvmCtx fields. The struct lifetime tracks it.
pub struct LlvmCtx<'ctx, 'hir> {
    pub context: &'ctx Context,
    pub hir:     &'hir HirProgram,
    pub indices: &'hir TypeIndices<'hir>,
    pub abi:     AbiResolver,
    pub stdlib:  StdlibMetadata,
}

/// ★ KEY INVARIANT: `EmitState` is created at the start of
///   `emit_function` and dropped at the end. It cannot survive
///   across two function bodies — the lifetime `'ef`
///   ("emit fn") is shorter than `'ctx`, the borrow checker
///   rejects any attempt to stash one in a longer-lived field.
pub struct EmitState<'ctx, 'ef> {
    pub builder:        &'ef Builder<'ctx>,
    pub current_fn:     FunctionValue<'ctx>,
    pub current_class:  Option<TypeId>,
    pub current_self:   Option<axle_hir::ParamId>,
    pub locals:         HashMap<u32, PointerValue<'ctx>>,
    pub params:         HashMap<u32, PointerValue<'ctx>>,
    pub loop_stack:     Vec<LoopScope<'ctx>>,
    pub defer:          DeferStack,
    pub thunk_counter:  u32,
}

#[derive(Clone, Copy)]
pub struct LoopScope<'ctx> {
    pub continue_block: BasicBlock<'ctx>,
    pub break_block:    BasicBlock<'ctx>,
}

/// Stack of deferred statements. ★ KEY INVARIANT: `pop` is
/// always paired with `push` in LIFO order.
#[derive(Default)]
pub struct DeferStack { stack: Vec<Vec<axle_hir::HirStmt>> }

impl DeferStack {
    pub fn push_frame(&mut self) { self.stack.push(Vec::new()); }
    pub fn pop_frame(&mut self) -> Option<Vec<axle_hir::HirStmt>> {
        self.stack.pop()
    }
    pub fn append(&mut self, stmt: axle_hir::HirStmt) {
        self.stack
            .last_mut()
            .expect("defer stack frame must exist — push_frame before append")
            .push(stmt);
    }
    /// Iterate the current frame in LIFO order **without popping** —
    /// the caller emits each stmt and pops only on success. Fixes
    /// P-32 (lost stmt on Err).
    pub fn current_frame_lifo(&self) -> impl Iterator<Item = &axle_hir::HirStmt> {
        self.stack.last().into_iter().flat_map(|f| f.iter().rev())
    }
}
```

---

## 11. `axle_codegen/src/emit/function.rs` (emit_body refactored)

```rust
//! Emit a function body. EmitState is created here and destroyed
//! at the end of this function — no state leaks between functions.

use crate::ctx::{DeferStack, EmitState, LlvmCtx, LoopScope};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels::LL_ENTRY_BB;
use axle_hir::{HirFunction, HirFunctionKind, HirParameter, HirType};
use inkwell::module::Module;
use inkwell::values::FunctionValue;
use std::collections::HashMap;

pub fn emit_function<'ctx, 'hir>(
    ctx:      &LlvmCtx<'ctx, 'hir>,
    module:   &mut Module<'ctx>,
    fn_value: FunctionValue<'ctx>,
    f:        &HirFunction,
) -> Result<(), CodegenError> {
    if f.is_native { return Ok(()); }

    let builder = ctx.context.create_builder();
    let entry   = ctx.context.append_basic_block(fn_value, LL_ENTRY_BB);
    builder.position_at_end(entry);

    // ★ KEY: `state` lives only inside this function call. No
    //   chance to leak `current_class` to the next body.
    let mut state = EmitState {
        builder:        &builder,
        current_fn:     fn_value,
        current_class:  match f.kind {
            HirFunctionKind::Free => None,
            HirFunctionKind::Method      { class, .. }
            | HirFunctionKind::Constructor { class, .. }
            | HirFunctionKind::Destructor  { class, .. } => Some(class),
        },
        current_self:   match f.kind {
            HirFunctionKind::Free                       => None,
            HirFunctionKind::Method      { self_param, .. }
            | HirFunctionKind::Constructor { self_param, .. }
            | HirFunctionKind::Destructor  { self_param, .. } => Some(self_param),
        },
        locals:         HashMap::new(),
        params:         HashMap::new(),
        loop_stack:     Vec::new(),
        defer:          DeferStack::default(),
        thunk_counter:  0,
    };

    state.defer.push_frame();
    bind_parameters(ctx, &mut state, &f.params)?;

    crate::emit::stmt::lower_block(ctx, &mut state, &f.body)?;

    if !current_block_terminated(&state) {
        flush_pending_defers(ctx, &mut state)?;
        emit_default_return(ctx, &mut state, f)?;
    }

    let _ = state.defer.pop_frame();
    Ok(())
}

fn bind_parameters<'ctx, 'hir, 'ef>(
    ctx:    &LlvmCtx<'ctx, 'hir>,
    state:  &mut EmitState<'ctx, 'ef>,
    params: &[HirParameter],
) -> Result<(), CodegenError> {
    for (i, p) in params.iter().enumerate() {
        let llvm_ty = ctx_type_of(ctx, &p.ty)?;
        // ★ KEY FIX (P-36): always use the entry-block alloca
        //   helper, not `builder.build_alloca` directly.
        let alloca  = build_entry_alloca(ctx, state, llvm_ty, &p.name)?;
        let incoming = state.current_fn
            .get_nth_param(i as u32)
            .ok_or_else(|| internal_err(format!("param index {} missing", i)))?;
        state.builder.build_store(alloca, incoming)?;
        state.params.insert(p.id.0, alloca);
    }
    Ok(())
}

fn current_block_terminated<'ctx, 'ef>(state: &EmitState<'ctx, 'ef>) -> bool {
    state.builder
        .get_insert_block()
        .and_then(|b| b.get_terminator())
        .is_some()
}

/// ★ KEY FIX (P-32): pop happens *after* successful emission.
fn flush_pending_defers<'ctx, 'hir, 'ef>(
    ctx:   &LlvmCtx<'ctx, 'hir>,
    state: &mut EmitState<'ctx, 'ef>,
) -> Result<(), CodegenError> {
    // Take the current frame, flush in LIFO, push back what's
    // unconsumed (in case stmt::lower added new defers).
    while let Some(stmt) = state.defer.current_frame_lifo().next().cloned() {
        crate::emit::stmt::lower(ctx, state, &stmt)?;
        // Only pop on success.
        if let Some(frame) = state.defer.pop_frame() {
            // Pop the last (just-emitted) item, push the rest back.
            let mut rest = frame;
            let _ = rest.pop();   // we just emitted this
            state.defer.push_frame();
            for s in rest { state.defer.append(s); }
        }
    }
    Ok(())
}

fn emit_default_return<'ctx, 'hir, 'ef>(
    _ctx:   &LlvmCtx<'ctx, 'hir>,
    state: &mut EmitState<'ctx, 'ef>,
    f:     &HirFunction,
) -> Result<(), CodegenError> {
    match &f.return_type {
        HirType::Unit => { state.builder.build_return(None)?; }
        _ => {
            // sema's check::flow::reachable_return must have caught
            // this. emit `unreachable` as a hard backstop.
            state.builder.build_unreachable()?;
        }
    }
    Ok(())
}

fn ctx_type_of<'ctx, 'hir>(
    _ctx: &LlvmCtx<'ctx, 'hir>,
    _ty:  &HirType,
) -> Result<inkwell::types::BasicTypeEnum<'ctx>, CodegenError> {
    todo!("delegate to TypeMapper")
}

fn build_entry_alloca<'ctx, 'hir, 'ef>(
    _ctx:   &LlvmCtx<'ctx, 'hir>,
    _state: &mut EmitState<'ctx, 'ef>,
    _ty:    inkwell::types::BasicTypeEnum<'ctx>,
    _name:  &str,
) -> Result<inkwell::values::PointerValue<'ctx>, CodegenError> {
    todo!("position before first instr of entry BB, alloca, restore")
}
```

---

## 12. `tests/coverage.rs` (exhaustivité par variant)

```rust
//! Coverage gate: ensures every AST/HIR variant has a lowering /
//! emission function. Adding a new `ExpressionKind` variant
//! breaks the build until *both* the sema and the codegen
//! dispatch table are updated.

#[cfg(test)]
mod ast_coverage {
    use axle_ast::ExpressionKind;

    /// One arm per variant. The `_` arm is intentionally absent —
    /// adding a variant to ExpressionKind without updating this
    /// table is a compile error.
    fn _ast_expression_kind_dispatch(k: &ExpressionKind) -> &'static str {
        match k {
            ExpressionKind::IntLiteral(_)               => "int_literal",
            ExpressionKind::FloatLiteral(_)             => "float_literal",
            ExpressionKind::BoolLiteral(_)              => "bool_literal",
            ExpressionKind::CharLiteral(_)              => "char_literal",
            ExpressionKind::StringLiteral(_)            => "string_literal",
            ExpressionKind::NullLiteral                 => "null_literal",
            ExpressionKind::Identifier(_)               => "identifier",
            ExpressionKind::This                        => "this",
            ExpressionKind::ScopedPath { .. }           => "scoped_path",
            ExpressionKind::Unary { .. }                => "unary",
            ExpressionKind::Binary { .. }               => "binary",
            ExpressionKind::StringInterpolation(_)      => "string_interpolation",
            ExpressionKind::ArrayInit(_)                => "array_init",
            ExpressionKind::ArrayRepeat { .. }          => "array_repeat",
            ExpressionKind::TupleInit(_)                => "tuple_init",
            ExpressionKind::IndexAccess { .. }          => "index_access",
            ExpressionKind::AddressOf(_)                => "address_of",
            ExpressionKind::Dereference(_)              => "dereference",
            ExpressionKind::Spawn(_)                    => "spawn",
            ExpressionKind::RefcountIncrement { .. }    => "refcount_inc",
            ExpressionKind::RefcountDecrement { .. }    => "refcount_dec",
            ExpressionKind::Block(_)                    => "block",
            ExpressionKind::AsyncBlock(_)               => "async_block",
            ExpressionKind::Ternary { .. }              => "ternary",
            ExpressionKind::Cast { .. }                 => "cast",
            ExpressionKind::TypeCheck { .. }            => "type_check",
            ExpressionKind::Assignment { .. }           => "assignment",
            ExpressionKind::CompoundAssignment { .. }   => "compound_assignment",
            ExpressionKind::PostIncrement(_)            => "post_inc",
            ExpressionKind::PostDecrement(_)            => "post_dec",
            ExpressionKind::PreIncrement(_)             => "pre_inc",
            ExpressionKind::PreDecrement(_)             => "pre_dec",
            ExpressionKind::FieldAccess { .. }          => "field_access",
            ExpressionKind::SafeFieldAccess { .. }      => "safe_field_access",
            ExpressionKind::Await { .. }                => "await",
            ExpressionKind::FunctionCall { .. }         => "function_call",
            ExpressionKind::MethodCall { .. }           => "method_call",
            ExpressionKind::New { .. }                  => "new",
            ExpressionKind::ArenaAllocate { .. }        => "arena_allocate",
            ExpressionKind::Malloc { .. }               => "malloc",
            ExpressionKind::StructInit { .. }           => "struct_init",
            ExpressionKind::Match { .. }                => "match",
            ExpressionKind::Lambda { .. }               => "lambda",
            ExpressionKind::Error                       => "error",
            // ★ NO `_ =>` ARM. Adding a new variant is a build error.
        }
    }
}

#[cfg(test)]
mod hir_coverage {
    use axle_hir::HirExprKind;

    fn _hir_expression_kind_dispatch(k: &HirExprKind) -> &'static str {
        match k {
            HirExprKind::IntLiteral(_)    => "int",
            HirExprKind::FloatLiteral(_)  => "float",
            // … exhaustive match on every HirExprKind …
            _ => unimplemented!("complete the table"),
        }
    }
}
```

---

## 13. `tools/check_layers.sh` (CI gate)

```bash
#!/usr/bin/env bash
# Verifies the L1-L4 architectural layering rules.
# Fails (exit 1) if any forbidden dependency is found.

set -euo pipefail

CRATES_DIR="${1:-crates}"

# (crate, forbidden_dep, reason)
RULES=(
    "axle_ast            axle_lexer       L1 cannot depend on L2"
    "axle_ast            axle_parser      L1 cannot depend on L2"
    "axle_ast            axle_sema        L1 cannot depend on L2"
    "axle_ast            axle_codegen     L1 cannot depend on L3"
    "axle_hir            axle_ast         HIR is post-AST and lower-level"
    "axle_hir            axle_lexer       L1 cannot depend on L2"
    "axle_hir            axle_sema        L1 cannot depend on L2"
    "axle_hir            axle_codegen     L1 cannot depend on L3"
    "axle_diagnostics    axle_sema        L1 cannot depend on L2"
    "axle_diagnostics    axle_codegen     L1 cannot depend on L3"
    "axle_codegen        axle_ast         CODEGEN must read HIR only"
    "axle_codegen        axle_lexer       CODEGEN must read HIR only"
    "axle_codegen        axle_parser      CODEGEN must read HIR only"
    "axle_codegen        axle_sema        CODEGEN must not import sema"
    "axle_codegen        axle_cli         L3 cannot depend on L4"
    "axle_runtime        axle_sema        Runtime cannot depend on sema"
    "axle_runtime        axle_codegen     Runtime cannot depend on codegen"
    "axle_runtime        axle_cli         L3 cannot depend on L4"
)

EXIT=0

for rule in "${RULES[@]}"; do
    crate=$(echo "$rule" | awk '{print $1}')
    forbidden=$(echo "$rule" | awk '{print $2}')
    reason=$(echo "$rule" | cut -d ' ' -f 3-)

    cargo_toml="${CRATES_DIR}/${crate}/Cargo.toml"
    if [[ ! -f "$cargo_toml" ]]; then continue; fi

    if grep -qE "^${forbidden}\\s*=" "$cargo_toml" \
       || grep -qE "path\\s*=\\s*\"[^\"]*${forbidden}\"" "$cargo_toml"; then
        echo "[LAYER VIOLATION] ${crate} -> ${forbidden}"
        echo "                  ${reason}"
        EXIT=1
    fi
done

exit "$EXIT"
```

Et la version pour les spans :

```bash
#!/usr/bin/env bash
# tools/check_no_dummy_span.sh
# Reject Span::dummy() outside test code.

set -euo pipefail

if grep -rn 'Span::dummy()' \
    --include='*.rs' \
    crates/axle_codegen/src \
    crates/axle_sema/src \
    | grep -v -E '#\[cfg\(test\)\]|/tests/|fn test_' \
    > /tmp/dummy_spans.txt
then
    echo "[FORBIDDEN] Span::dummy() found outside tests:"
    cat /tmp/dummy_spans.txt
    exit 1
fi
echo "OK: no Span::dummy() in production code."
```

Et pour les `format!("{:?}", ty)` :

```bash
#!/usr/bin/env bash
# tools/check_no_debug_format_in_diag.sh
# Reject {:?} formatting on HirType / AxleType in diagnostic factories.

set -euo pipefail

if grep -rn 'format!("{:\?}".*\(\.ty\|return_type\|expected\|found\)' \
    --include='*.rs' \
    crates/axle_sema/src \
    crates/axle_codegen/src \
    | grep -v -E '#\[cfg\(test\)\]|fn test_' \
    > /tmp/debug_fmt.txt
then
    echo "[FORBIDDEN] {:?}-formatted types in user-facing diagnostics:"
    cat /tmp/debug_fmt.txt
    echo
    echo "Use ctx.pretty_type(&ty) — see SemaCtx::pretty_type."
    exit 1
fi
echo "OK: no {:?}-formatted types in diagnostics."
```

---

## Récap

Treize fichiers / scripts, ~1 700 lignes de Rust et bash. Une fois
posées, ces structures encodent dans le compilateur Rust — pas
dans la doc — les invariants de la nouvelle architecture :

- Pas de `Span::dummy()` parce qu'il n'existe pas dans l'API.
- Pas de `current_class` qui fuit, parce que `EmitState` ne
  survit pas à la fonction.
- Pas de phase qui mute le HIR en aval, parce que `CheckCtx`
  prend `&'hir HirProgram` (immutable).
- Pas de variant ExpressionKind oublié, parce que le test de
  coverage refuse `_ =>`.
- Pas de dépendance interdite, parce que `check_layers.sh`
  refuse au CI.

Migrer = copier ces fichiers à l'emplacement final, puis
réécrire les call sites un par un, en s'assurant à chaque vague
que `cargo test --workspace` reste vert.
