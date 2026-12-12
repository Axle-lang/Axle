//! Which `string` fields hold an allocation their object owes a release for.
//!
//! Pipeline role: run once over the whole program, immediately before the
//! destructors are synthesised, and read by
//! [`super::field_cleanup::owned_field_cleanup`] to decide the `string` arm.
//! Entry: a complete [`HirProgram`]. Exit: the `(type, field index)` pairs whose
//! teardown owes a `StringFree`.
//!
//! # Why the type cannot answer
//!
//! Every other owning field shape is settled by its type — a dynamic `T[]` is a
//! buffer, a `Shared<T>` a refcount, an owned object an allocation — but a
//! `string` is not: the same type holds a literal (static storage, where a release
//! is not a leak avoided but an immediate crash) and a fresh allocation (where the
//! absence of one is a buffer per object). Nothing in the type distinguishes them,
//! so the answer comes from what the program *stores* into the field.
//!
//! # Two ways a field is written, and the temp between them
//!
//! A class reaches its fields through its constructor, which **assigns**
//! (`self.t = a + b`); a struct is written by a literal, which does not — the value
//! never passes through an lvalue. Both are stores, both are read here, because one
//! declaration must not get two answers depending on which keyword it was written
//! under.
//!
//! Neither hands the producer straight to the field: lowering parks a
//! string-producing expression in a temp first (`let t = concat(a, b); S { t: t }`),
//! so the store's value is a **local read** and nothing about it says the buffer was
//! fresh. Such a local is followed to its initialiser — but only when this store is
//! its *sole* reader, because a second name on the same buffer is what turns a
//! release into a use-after-free.
//!
//! # The rule, and which way it errs
//!
//! A field is owned when **every** store into it, anywhere in the program, writes an
//! owned producer, a sole-use temp holding one, or an `own` parameter this store is
//! its sole reader of — and there is at least one such store. One store that does
//! not, one field whose value is handed somewhere outliving the object, or a field
//! nothing writes at all, and the field is borrowed. Every refusal runs that way
//! deliberately: a borrowed field that was really owned leaks one buffer per object,
//! while an owned field that was really borrowed frees static storage or frees twice
//! what another name still reads. A leak is measurable and memory-safe; the others
//! are neither.
//!
//! The `own` parameter is the one store a plain borrowed shape would wrongly
//! refuse. The caller relinquished its reference at the call, so the field the
//! buffer lands in is its sole holder and owes the release. It still has to be
//! that parameter's only reader: a second read is a second place the same
//! buffer may be handed, and the field's release would free it under that place
//! — the same sole-use condition a temp is held to.
//!
//! A `borrowed` parameter keeps its refusal: the caller still owns the buffer,
//! and the field is not its to free.

use std::collections::{HashMap, HashSet};

use axle_common::abi::EXCEPTION_MESSAGE_FIELD_INDEX;
use axle_common::OwnershipKind;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::FieldSlot;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit};

use crate::hir_analyses::ffi_string_ownership::{produces_owned_string, OwnedStringFacts};

/// What one store wrote into a `string` field.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wrote {
    /// A value proven to produce an owned string.
    Owned,
    /// A read of one of this function's locals — followed to its initialiser
    /// once the walk knows how many readers that local has.
    Local(u32),
    /// A read of one of this function's `own` parameters — an owned producer by
    /// the caller's transfer, confirmed once the walk knows this store is its
    /// sole reader.
    OwnedParam(u32),
    /// Anything else: a literal, a borrowed parameter, a call nothing proves.
    Borrowed,
}

/// The `(type, field index)` pairs whose `string` field owns its buffer, under
/// the owned-string `facts` of the same program.
pub(crate) fn owned_string_fields(
    program: &HirProgram,
    facts: &OwnedStringFacts,
) -> HashSet<FieldSlot> {
    let declared = string_typed_fields(program);
    if declared.is_empty() {
        return HashSet::new();
    }
    let mut disqualified: HashSet<FieldSlot> = HashSet::new();

    // Accumulated across every function: a field is owned only when *all* of
    // them agree, and one that no function writes is never confirmed at all.
    let mut confirmed: HashMap<FieldSlot, bool> = HashMap::new();

    // Per function, because a local id means nothing outside the one that
    // declared it.
    for f in &program.functions {
        let mut scan = Scan {
            facts,
            own_params: f
                .params
                .iter()
                .filter(|p| p.ownership == OwnershipKind::Owned)
                .map(|p| p.id.0)
                .collect(),
            stores: Vec::new(),
            fresh_locals: HashSet::new(),
            local_reads: HashMap::new(),
            param_reads: HashMap::new(),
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

                // The caller gave the reference up, so the read is an owned
                // producer — once this store is the parameter's only reader.
                Wrote::OwnedParam(id) => scan.param_reads.get(id).copied() == Some(1),
                Wrote::Borrowed => false,
            };
            let entry = confirmed.entry(*key).or_insert(true);
            *entry &= ok;
        }
    }
    declared
        .into_iter()
        .filter(|key| !disqualified.contains(key) && confirmed.get(key).copied() == Some(true))
        .chain(exception_message_fields(program))
        .collect()
}

/// The `message` slot of the exception hierarchy's root — owned by contract,
/// whatever the constructor's own store looks like to the scan above.
///
/// Every buffer that reaches the slot is one nobody else owns:
/// `hir_passes::string_acquire` hands a producer over and clones everything
/// else **at the `new`/`throw` site**, so the constructor only forwards a
/// parameter whose copy its caller already decided. The scan reads that forward
/// as a borrowed store and would leave the field unowned; the object is then
/// the buffer's only holder and must release it, or an exception never thrown
/// leaks its message.
///
/// Only the root declares the slot: a derived exception's own field 0 is a
/// different layout position, and it reaches `message` through the destructor
/// chain.
fn exception_message_fields(program: &HirProgram) -> HashSet<FieldSlot> {
    program
        .types
        .iter()
        .filter_map(|(tid, def)| match def {
            HirTypeDef::Exception {
                base: None, fields, ..
            } if fields
                .get(EXCEPTION_MESSAGE_FIELD_INDEX as usize)
                .is_some_and(|f| matches!(f.ty, HirType::String)) =>
            {
                Some(FieldSlot {
                    origin: *tid,
                    index: EXCEPTION_MESSAGE_FIELD_INDEX,
                })
            }
            _ => None,
        })
        .collect()
}

/// Every field slot whose declared type is `string`.
///
/// Read off the definitions rather than off the stores, so a field nobody
/// writes is a key that is simply never confirmed — not one that silently
/// never existed.
fn string_typed_fields(program: &HirProgram) -> HashSet<FieldSlot> {
    let mut out = HashSet::new();
    for (tid, def) in program.types.iter() {
        let fields = match def {
            HirTypeDef::Struct { fields, .. }
            | HirTypeDef::Class { fields, .. }
            | HirTypeDef::Exception { fields, .. } => fields,
            HirTypeDef::Trait { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => {
                continue;
            }
        };
        for (i, f) in fields.iter().enumerate() {
            if matches!(f.ty, HirType::String) {
                out.insert(FieldSlot {
                    origin: *tid,
                    index: i as u32,
                });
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
    /// `ParamId.0` of every parameter this function declared `own`. Read off the
    /// declaration, not the call sites: the caller's transfer is what the
    /// keyword records, and it holds however the caller spelled the argument.
    own_params: HashSet<u32>,
    stores: Vec<(FieldSlot, Wrote)>,
    fresh_locals: HashSet<u32>,
    local_reads: HashMap<u32, usize>,
    param_reads: HashMap<u32, usize>,
    escaped: HashSet<FieldSlot>,
}

impl Scan<'_> {
    /// How a store's value bears on the field's ownership.
    fn classify(&self, value: &HirExpr) -> Wrote {
        if produces_owned_string(value, self.facts) {
            return Wrote::Owned;
        }
        match &value.kind {
            HirExprKind::Local(id) => Wrote::Local(id.0),
            HirExprKind::Param(id) if self.own_params.contains(&id.0) => Wrote::OwnedParam(id.0),
            // Any other shape is refused ownership: the leak-safe direction
            // named in the module doc.
            _ => Wrote::Borrowed,
        }
    }

    fn note_store(&mut self, key: FieldSlot, value: &HirExpr) {
        let wrote = self.classify(value);
        self.stores.push((key, wrote));
    }

    /// A read of `receiver.field` handed somewhere the object does not
    /// outlive. The field would then have two owners.
    fn note_escape(&mut self, expr: &HirExpr) {
        if let HirExprKind::Field(f) = &expr.kind {
            if matches!(expr.ty, HirType::String) {
                self.escaped.insert(f.slot());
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

        // Same count for a parameter: an `own` one is followed only while this
        // store is its sole reader.
        if let HirExprKind::Param(id) = &expr.kind {
            if matches!(expr.ty, HirType::String) {
                *self.param_reads.entry(id.0).or_insert(0) += 1;
            }
        }
        match &expr.kind {
            HirExprKind::Assign(a) => match &a.target {
                HirLValue::Field { origin, index, .. } => {
                    if matches!(a.value.ty, HirType::String) {
                        self.note_store(
                            FieldSlot {
                                origin: *origin,
                                index: *index,
                            },
                            &a.value,
                        );
                    }
                }

                // A field value written into any other place is a second
                // holder of the same buffer.
                HirLValue::Local(_)
                | HirLValue::Param(_)
                | HirLValue::Index { .. }
                | HirLValue::Deref(_)
                | HirLValue::Error => self.note_escape(&a.value),
            },

            // A struct literal writes its fields without an assignment: the
            // value never passes through an lvalue, so a scan watching only
            // stores saw a struct's fields as written by nothing — and one
            // declaration got a different answer under `class`.
            HirExprKind::StructInit(literal) => {
                for f in &literal.fields {
                    if matches!(f.value.ty, HirType::String) {
                        self.note_store(
                            FieldSlot {
                                origin: literal.ty,
                                index: f.index,
                            },
                            &f.value,
                        );
                    }
                }
            }

            // An argument may be taken over by the callee. Asked of the
            // resolved parameter rather than assumed, so an ordinary borrow
            // (`print(self.name)`) does not disqualify a field.
            HirExprKind::Call(call) => {
                for (i, arg) in call.args.iter().enumerate() {
                    if self.facts.moves_string_into_callee(&call.target, i) {
                        self.note_escape(arg);
                    }
                }
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId, StringId, TypeId};
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{AccessBytes, HirFunctionKind};

    use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
    use axle_hir::program::{HirField, HirFunction, HirParameter, HirProgram, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// `Box` with `field_count` `string` fields, so every index is a key the
    /// classifier can report.
    fn class_def(field_count: usize) -> HirTypeDef {
        HirTypeDef::Class {
            name: "Box".into(),
            base: None,
            traits: Vec::new(),
            fields: (0..field_count)
                .map(|i| HirField {
                    name: format!("f{i}"),
                    ty: HirType::String,
                    span: sp(),
                    visibility: Visibility::default(),
                })
                .collect(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            facts: Default::default(),
            span: sp(),
        }
    }

    /// `Box::__ctor(self, <ownership> s : string) { body }`.
    fn ctor(class: TypeId, ownership: OwnershipKind, body: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            name: "Box::__ctor".into(),
            kind: HirFunctionKind::Constructor {
                class,
                self_param: ParamId::new(0),
            },
            params: vec![
                HirParameter::self_ptr(class, sp()),
                HirParameter {
                    id: ParamId::new(1),
                    name: "s".into(),
                    ty: HirType::String,
                    ownership,
                    span: sp(),
                    ..Default::default()
                },
            ],
            return_type: HirType::Unit,
            body: HirBlock::new(body, sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// `self.<index> = value`.
    fn store_field(class: TypeId, index: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(10 + index),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Field {
                        receiver: Box::new(HirExpr::new(
                            HirNodeId::new(20 + index),
                            sp(),
                            HirType::heap_owned_class(class),
                            HirExprKind::Param(ParamId::new(0)),
                        )),
                        index,
                        origin: class,
                        bytes: AccessBytes::default(),
                    },
                    value: Box::new(value),
                }),
            )),
            sp(),
        )
    }

    /// A read of the constructor's `s` parameter.
    fn param_value() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(30),
            sp(),
            HirType::String,
            HirExprKind::Param(ParamId::new(1)),
        )
    }

    /// `"a" + "b"` — a fresh producer whatever any name holds.
    fn concat_value() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(40),
            sp(),
            HirType::String,
            HirExprKind::StringConcat {
                parts: vec![
                    HirExpr::new(
                        HirNodeId::new(41),
                        sp(),
                        HirType::String,
                        HirExprKind::StringLiteral(StringId::new(0)),
                    ),
                    HirExpr::new(
                        HirNodeId::new(42),
                        sp(),
                        HirType::String,
                        HirExprKind::StringLiteral(StringId::new(1)),
                    ),
                ],
            },
        )
    }

    /// The class id and the fields [`owned_string_fields`] reports for a
    /// `field_count`-field class whose constructor stores each `(index, value)`
    /// of `stores` into the field at that index.
    fn owned_fields(
        field_count: usize,
        ownership: OwnershipKind,
        stores: Vec<(u32, HirExpr)>,
    ) -> (TypeId, HashSet<FieldSlot>) {
        let mut program = HirProgram::new();
        let class = program.push_type(class_def(field_count));
        let body = stores
            .into_iter()
            .map(|(index, value)| store_field(class, index, value))
            .collect();
        program.push_function(ctor(class, ownership, body));
        let facts = OwnedStringFacts::build(&program);
        (class, owned_string_fields(&program, &facts))
    }

    /// A plain parameter is the caller's buffer; the field is borrowed and no
    /// destructor releases it. This is the shape the classification already
    /// refuses, and the fix must not widen it.
    #[test]
    fn test_owned_string_fields_plain_param_store_leaves_the_field_borrowed() {
        let (class, owned) = owned_fields(1, OwnershipKind::Borrowed, vec![(0, param_value())]);
        assert!(
            !owned.contains(&FieldSlot {
                origin: class,
                index: 0
            }),
            "a borrowed parameter is still the caller's buffer — the field must not free it"
        );
    }

    /// An `own` parameter transferred the buffer, so the field the store lands
    /// in is its sole holder and the destructor owes the release. This is the
    /// verdict the fix adds; it is red without it.
    #[test]
    fn test_owned_string_fields_own_param_store_makes_the_field_owned() {
        let (class, owned) = owned_fields(1, OwnershipKind::Owned, vec![(0, param_value())]);
        assert!(
            owned.contains(&FieldSlot { origin: class, index: 0 }),
            "an `own` parameter gives the buffer up, so the field holds it alone and owes a release"
        );
    }

    /// A value the constructor builds itself is a fresh buffer, owned whatever
    /// the parameter keyword — the unchanged half of the rule.
    #[test]
    fn test_owned_string_fields_ctor_built_value_leaves_the_field_owned() {
        let (class, owned) = owned_fields(1, OwnershipKind::Borrowed, vec![(0, concat_value())]);
        assert!(
            owned.contains(&FieldSlot {
                origin: class,
                index: 0
            }),
            "a value the constructor builds itself is a fresh buffer the field owns"
        );
    }

    /// `self.f0 = s; self.f1 = s` — the second read leaves a second name the
    /// first field's release would free under, so neither field is owned. The
    /// guard that keeps the fix from turning an alias into a double free.
    #[test]
    fn test_owned_string_fields_own_param_read_twice_leaves_the_field_borrowed() {
        let stores = vec![(0, param_value()), (1, param_value())];
        let (class, owned) = owned_fields(2, OwnershipKind::Owned, stores);
        assert!(
            !owned.contains(&FieldSlot {
                origin: class,
                index: 0
            }) && !owned.contains(&FieldSlot {
                origin: class,
                index: 1
            }),
            "an `own` parameter read twice is not a sole-use producer"
        );
    }

    /// The hierarchy root's `message` slot is owned by contract: the
    /// acquisition pass decides at the `new` site whether to hand a buffer over
    /// or clone it, so the constructor only forwards a parameter. The store scan
    /// reads that forward as borrowed, and the object — the slot's only holder —
    /// must still release it, or an exception that is never thrown leaks its
    /// message.
    #[test]
    fn test_owned_string_fields_exception_message_is_owned() {
        let program = crate::tests::analyze_code(
            "exception Boom {
    constructor(m : string) { self.message = m; }
}
fn main() : i32 {
    let e : Boom = new Boom(\"boom\");
    return 0;
}
",
        )
        .expect("the fixture compiles");
        let root = program
            .types
            .iter()
            .find(|(_, def)| def.name() == "Exception")
            .map(|(id, _)| id)
            .expect("the analyzed program declares the exception root");
        assert!(
            owned_string_fields(&program, &OwnedStringFacts::build(&program)).contains(
                &FieldSlot {
                    origin: *root,
                    index: EXCEPTION_MESSAGE_FIELD_INDEX
                }
            ),
            "the message slot is the object's, whatever store wrote it"
        );
    }
}
