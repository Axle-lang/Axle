//! Which `string` fields hold an allocation their object owes a release for.
//!
//! Pipeline role: run once over the whole program, immediately before the
//! destructors are synthesised, and read by
//! [`super::field_cleanup::owned_field_cleanup`] to decide the `string` arm.
//! Entry: a complete [`HirProgram`]. Exit: the `(type, field index)` pairs
//! whose teardown owes a `StringFree`.
//!
//! # Why the type cannot answer
//!
//! Every other owning field shape is settled by its type: a dynamic `T[]` is a
//! buffer, a `Shared<T>` is a refcount, an owned object is an allocation. A
//! `string` is not. The same type holds a literal — static storage, where a
//! release is not a leak avoided but an immediate crash — and a fresh
//! allocation, where the absence of one is a buffer per object. Nothing in the
//! type distinguishes them, so the answer has to come from what the program
//! *stores* into the field.
//!
//! # Two ways a field is written, and the temp between them
//!
//! A class reaches its fields through its constructor, which **assigns**:
//! `self.t = a + b`. A struct is written by a literal, which does not — the
//! value never passes through an lvalue. Both are stores and both are read
//! here, because one declaration must not get two answers depending on which
//! keyword it was written under.
//!
//! Neither, in practice, hands the producer straight to the field: lowering
//! parks a string-producing expression in a temp first (`let t = concat(a, b);
//! S { t: t }`), so the store's value is a **local read** and nothing about it
//! says the buffer was fresh. Such a local is followed to its initialiser —
//! but only when this store is its *sole* reader, because a second name on the
//! same buffer is what turns a release into a use-after-free.
//!
//! # The rule, and which way it errs
//!
//! A field is owned when **every** store into it, anywhere in the program,
//! writes an owned producer or a sole-use temp holding one — and there is at
//! least one such store. One store that does not, one field whose value is
//! handed somewhere outliving the object, or a field nothing writes at all,
//! and the field is borrowed.
//!
//! Every refusal is the same direction, and it is the deliberate one: a
//! borrowed field that was really owned leaks one buffer per object, and an
//! owned field that was really borrowed frees static storage, or frees twice
//! what another name still reads. A leak is measurable and memory-safe; the
//! others are neither.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirExpr, HirExprKind, HirLValue, HirProgram, HirStmt, HirStmtKind, HirType, TypeId,
};

use crate::hir_analyses::ffi_string_ownership::{produces_owned_string, OwnedStringFacts};

/// A field key: the type that declares it, and its layout index.
type FieldKey = (TypeId, u32);

/// What one store wrote into a `string` field.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wrote {
    /// A value proven to produce an owned string.
    Owned,
    /// A read of one of this function's locals — followed to its initialiser
    /// once the walk knows how many readers that local has.
    Local(u32),
    /// Anything else: a literal, a parameter, a call nothing proves.
    Borrowed,
}

/// The `(type, field index)` pairs whose `string` field owns its buffer.
pub(super) fn owned_string_fields(program: &HirProgram) -> HashSet<FieldKey> {
    let declared = string_typed_fields(program);
    if declared.is_empty() {
        return HashSet::new();
    }
    let facts = OwnedStringFacts::build(program);
    let mut disqualified: HashSet<FieldKey> = HashSet::new();
    // Accumulated across every function: a field is owned only when *all* of
    // them agree, and one that no function writes is never confirmed at all.
    let mut confirmed: HashMap<FieldKey, bool> = HashMap::new();
    // Per function, because a local id means nothing outside the one that
    // declared it.
    for f in &program.functions {
        let mut scan = Scan {
            facts: &facts,
            stores: Vec::new(),
            fresh_locals: HashSet::new(),
            local_reads: HashMap::new(),
            escaped: HashSet::new(),
        };
        walk_hir_function(&mut scan, f);
        disqualified.extend(scan.escaped.iter().copied());
        for (key, wrote) in &scan.stores {
            let ok = match wrote {
                Wrote::Owned => true,
                // Sole reader: this store. A second read is a second name on
                // the buffer, and the field's release would free it under one.
                Wrote::Local(id) => {
                    scan.fresh_locals.contains(id) && scan.local_reads.get(id).copied() == Some(1)
                }
                Wrote::Borrowed => false,
            };
            let entry = confirmed.entry(*key).or_insert(true);
            *entry &= ok;
        }
    }
    declared
        .into_iter()
        .filter(|key| !disqualified.contains(key) && confirmed.get(key).copied() == Some(true))
        .collect()
}

/// Every `(type, field index)` whose declared type is `string`.
///
/// Read off the definitions rather than off the stores, so a field nobody
/// writes is a key that is simply never confirmed — not one that silently
/// never existed.
fn string_typed_fields(program: &HirProgram) -> HashSet<FieldKey> {
    let mut out = HashSet::new();
    for (tid, def) in program.types.iter() {
        let fields = match def {
            axle_hir::HirTypeDef::Struct { fields, .. }
            | axle_hir::HirTypeDef::Class { fields, .. }
            | axle_hir::HirTypeDef::Exception { fields, .. } => fields,
            axle_hir::HirTypeDef::Trait { .. }
            | axle_hir::HirTypeDef::Enum { .. }
            | axle_hir::HirTypeDef::Alias { .. } => continue,
        };
        for (i, f) in fields.iter().enumerate() {
            if matches!(f.ty, HirType::String) {
                out.insert((*tid, i as u32));
            }
        }
    }
    out
}

/// One function's walk: what each `string` field store wrote, which `string`
/// locals hold an owned producer, how many times each is read, and which
/// fields escape.
struct Scan<'a> {
    facts: &'a OwnedStringFacts,
    stores: Vec<(FieldKey, Wrote)>,
    fresh_locals: HashSet<u32>,
    local_reads: HashMap<u32, usize>,
    escaped: HashSet<FieldKey>,
}

impl Scan<'_> {
    /// How a store's value bears on the field's ownership.
    fn classify(&self, value: &HirExpr) -> Wrote {
        if produces_owned_string(value, self.facts) {
            return Wrote::Owned;
        }
        match &value.kind {
            HirExprKind::Local(id) => Wrote::Local(id.0),
            _ => Wrote::Borrowed,
        }
    }

    fn note_store(&mut self, key: FieldKey, value: &HirExpr) {
        let wrote = self.classify(value);
        self.stores.push((key, wrote));
    }

    /// A read of `receiver.field` handed somewhere the object does not
    /// outlive. The field would then have two owners.
    fn note_escape(&mut self, expr: &HirExpr) {
        if let HirExprKind::Field(f) = &expr.kind {
            if matches!(expr.ty, HirType::String) {
                self.escaped.insert((f.origin, f.index));
            }
        }
    }
}

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                if matches!(decl.ty, HirType::String) {
                    if let Some(init) = decl.init.as_ref() {
                        if produces_owned_string(init, self.facts) {
                            self.fresh_locals.insert(decl.local.0);
                        }
                    }
                }
            }
            // A returned or thrown field value leaves with the frame.
            HirStmtKind::Return(Some(e)) => self.note_escape(e),
            HirStmtKind::Throw(t) => self.note_escape(&t.value),
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // Every read of a `string` local, wherever it sits. The count is what
        // decides whether a temp may be followed, so it has to see the reads
        // this function makes anywhere — an argument, a second store, a
        // return.
        if let HirExprKind::Local(id) = &expr.kind {
            if matches!(expr.ty, HirType::String) {
                *self.local_reads.entry(id.0).or_insert(0) += 1;
            }
        }
        match &expr.kind {
            HirExprKind::Assign(a) => match &a.target {
                HirLValue::Field { origin, index, .. } => {
                    if matches!(a.value.ty, HirType::String) {
                        self.note_store((*origin, *index), &a.value);
                    }
                }
                // A field value written into any other place is a second
                // holder of the same buffer.
                _ => self.note_escape(&a.value),
            },
            // A struct literal writes its fields without an assignment: the
            // value never passes through an lvalue, so a scan watching only
            // stores saw a struct's fields as written by nothing — and one
            // declaration got a different answer under `class`.
            HirExprKind::StructInit(literal) => {
                for f in &literal.fields {
                    if matches!(f.value.ty, HirType::String) {
                        self.note_store((literal.ty, f.index), &f.value);
                    }
                }
            }
            // An argument may be taken over by the callee. Asked of the
            // resolved parameter rather than assumed, so an ordinary borrow
            // (`print(self.name)`) does not disqualify a field.
            HirExprKind::Call(call) => {
                for (i, arg) in call.args.iter().enumerate() {
                    if self.facts.arg_is_moved(&call.target, i) {
                        self.note_escape(arg);
                    }
                }
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}
