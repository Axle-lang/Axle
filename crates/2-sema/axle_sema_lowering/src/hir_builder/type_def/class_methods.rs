//! The method half of a class declaration: the id list in declaration order,
//! and the name → overload table every call is resolved against.
//!
//! Built from **one** walk, called twice. Once in
//! [`crate::hir_builder::pre_passes::preregister_method_tables`], before any body
//! is lowered, so a call reaches a method of a class declared further down the
//! file; and once while the class itself is lowered, where the same walk is
//! the one that reports a member whose pre-pass id is missing.
//!
//! The two calls differ only in whether they speak: a diagnostic raised by
//! both would reach the user twice on one span, the way pass 2 avoids by
//! resolving types silently. Nothing here resolves a type or reads a body, so
//! the pre-pass needs neither a type-parameter scope nor a lowered base.
//!
//! Entry: a parsed `ClassDecl` whose members hold the `FunctionId`s pass 1
//! reserved. Exit: the two tables, and nothing installed — the caller decides
//! where they go.

use std::collections::HashMap;

use axle_ast::declaration::{ClassBody, ClassMember};
use axle_ast::declaration::{FunctionDecl, Visibility};
use axle_ast::types::AxleType;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, MethodId};
use axle_hir_core::naming;
use axle_hir_core::naming::is_internal;

use crate::error::msg::internal::pre_pass_label;
use crate::error::SemanticError;
use crate::hir_builder::ctx::{LowerCtx, MethodEntry};
use crate::hir_builder::module_key::ModuleKey;
use crate::hir_builder::visibility::{resolve_rung, MemberForm};

/// Whether this walk is the one that reports what it finds wrong.
///
/// The pre-pass walk is [`Self::Silent`]: it runs over every class before any
/// body is lowered, and the lowering walk covers the same members on the same
/// spans. Two speakers would double every diagnostic in here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_builder) enum Diagnostics {
    /// The lowering walk — the canonical source of these diagnostics.
    Emit,
    /// The pre-pass walk — same verdicts, no output.
    Silent,
}

/// A class's methods as the tables see them.
pub(in crate::hir_builder) struct ClassMethods {
    /// One `FunctionId` per method / constructor / destructor, in declaration
    /// order. A `MethodId` is a position in this list.
    pub method_ids: Vec<FunctionId>,
    /// Every name a call may write, to the overloads declared under it.
    pub method_table: HashMap<String, Vec<MethodEntry>>,
}

/// Walk `decl`'s members and collect its method ids and overload table.
///
/// A member whose pre-reserved `FunctionId` is missing is skipped rather than
/// bound to a wrong id — under [`Diagnostics::Emit`] it is reported first.
/// Fields are not this walk's business: they are lowered where their types
/// are resolved.
pub(in crate::hir_builder) fn class_methods(
    ctx: &mut LowerCtx,
    decl: ClassBody<'_>,
    span: Span,
    diagnostics: Diagnostics,
) -> ClassMethods {
    let mut out = ClassMethods {
        method_ids: Vec::new(),
        method_table: HashMap::new(),
    };

    if diagnostics == Diagnostics::Emit {
        diagnose_unreachable_statics(ctx, decl, span);
    }

    // Method overload disambiguation: the IdTable maps `<class>::<method>` to one
    // fid (last write wins), so two overloads of `hash` look up to the same id.
    // `naming.class_method_fids` joins the class's `TypeId` to the
    // per-declaration-position fids — the SSOT for the `(method, fid)` match;
    // ctor / dtor stay IdTable-unique. Collected up front, releasing the shared
    // borrow of `ctx.naming`, then consumed in source-member order through a
    // method counter, so the interleaved ordering (ctor / dtor included) holds.
    let method_fids = ctx.naming.class_method_fids(decl);
    let mut method_pos: usize = 0;
    // Constructors may overload, so each is looked up under its own
    // declaration-indexed key while the table still binds them all under
    // `CTOR_NAME` (the group the call-site resolution reads).
    let mut ctor_index: usize = 0;

    for member in decl.members {
        match member {
            // A field takes no slot in either table. The static one is a
            // global pass 1 registered under `Class::FIELD`; the instance one
            // is lowered beside its type.
            ClassMember::Field(_) => {}
            ClassMember::Method(m) => {
                let fid = method_fids.get(method_pos).copied().flatten();
                method_pos += 1;
                let Some(fid) = fid else {
                    if diagnostics == Diagnostics::Emit {
                        ctx.err(SemanticError::pre_pass_missing(
                            &pre_pass_label::method(&naming::qualify(decl.name, &m.name)),
                            span,
                        ));
                    }
                    continue;
                };
                let visibility = member_rung(ctx, m, span, diagnostics);
                out.push_entry(m.name.clone(), fid, visibility, ctx.current_module);
            }
            ClassMember::Constructor(_) => {
                let key = naming::ctor_of_indexed(decl.name, ctor_index);
                ctor_index += 1;
                register_member_fn(
                    ctx,
                    MemberFn {
                        lookup_key: &key,
                        display_key: &pre_pass_label::constructor(&key),
                        table_key: naming::CTOR_NAME,
                        span,
                        diagnostics,
                    },
                    &mut out,
                );
            }
            ClassMember::Destructor(_) => {
                let key = naming::dtor_of(decl.name);
                register_member_fn(
                    ctx,
                    MemberFn {
                        lookup_key: &key,
                        display_key: &pre_pass_label::destructor(&key),
                        table_key: naming::DTOR_NAME,
                        span,
                        diagnostics,
                    },
                    &mut out,
                );
            }
        }
    }

    out
}

impl ClassMethods {
    /// Bind one member: its position becomes its [`MethodId`].
    fn push_entry(
        &mut self,
        name: String,
        function: FunctionId,
        visibility: Visibility,
        declared_in: ModuleKey,
    ) {
        let method = MethodId::new(self.method_ids.len() as u32);
        self.method_ids.push(function);
        self.method_table
            .entry(name)
            .or_default()
            .push(MethodEntry {
                method,
                function,
                visibility,
                declared_in,
            });
    }
}

/// What a constructor / destructor registration needs — grouped because the
/// three keys travel together and two of them are strings a caller could
/// otherwise hand over in the wrong order.
struct MemberFn<'a> {
    /// The IdTable key pass 1 reserved the function under.
    lookup_key: &'a str,
    /// How the member is named in a `pre_pass_missing` diagnostic.
    display_key: &'a str,
    /// The name the table binds it to (`naming::CTOR_NAME` / `DTOR_NAME`).
    table_key: &'a str,
    span: Span,
    diagnostics: Diagnostics,
}

/// Register a constructor or destructor: look up the id pass 1 reserved,
/// append it, and bind it under its reserved table key.
fn register_member_fn(ctx: &mut LowerCtx, member: MemberFn<'_>, out: &mut ClassMethods) {
    let Some(function) = ctx.naming.ids.lookup_function(member.lookup_key) else {
        if member.diagnostics == Diagnostics::Emit {
            ctx.err(SemanticError::pre_pass_missing(
                member.display_key,
                member.span,
            ));
        }
        return;
    };
    // A constructor / destructor is reached by `new C()` and by teardown, not
    // through a name the ladder governs: a class you can name is a class you
    // can build.
    out.push_entry(
        member.table_key.to_string(),
        function,
        Visibility::Public,
        ctx.current_module,
    );
}

/// How many arguments a call to `m` writes: its declared parameters, less the
/// receiver an instance method carries at position 0.
fn user_arity(m: &FunctionDecl) -> usize {
    if is_instance(m) {
        m.params.len().saturating_sub(1)
    } else {
        m.params.len()
    }
}

/// Whether `m` is declared with a receiver — the shape `class_methods` keys
/// its two halves on, spelled once.
fn is_instance(m: &FunctionDecl) -> bool {
    let has_self = m.params.first().is_some_and(|p| {
        p.name == naming::SELF_PARAM_NAME && matches!(p.param_type, AxleType::Inferred)
    });
    has_self && !m.is_static
}

/// Refuse every `static fn` a same-named instance method of the same arity
/// makes unreachable.
///
/// Both call forms reach the instance one: `C::m(args)` desugars to
/// `(new C()).m(args)` — the form that lets `HttpClient::get(url)` be written
/// without `get` being static — and `x.m(args)` names it outright. So such a
/// static body is code no call can name, and a reader who wrote it reads its
/// answer from the other method. Refused at the declaration, naming the pair,
/// rather than left to be found in a wrong value.
///
/// Equal arity only: overload resolution separates `static m(a)` from
/// `m(self, a, b)` and both stay reachable, which is how a class offers a
/// static verb beside an instance one.
fn diagnose_unreachable_statics(ctx: &mut LowerCtx, decl: ClassBody<'_>, span: Span) {
    let methods: Vec<&FunctionDecl> = decl
        .members
        .iter()
        .filter_map(|m| match m {
            ClassMember::Method(m) => Some(m),
            _ => None,
        })
        .collect();

    for m in methods.iter().filter(|m| !is_instance(m)) {
        let arity = user_arity(m);
        let shadowed = methods
            .iter()
            .any(|other| is_instance(other) && other.name == m.name && user_arity(other) == arity);
        if shadowed {
            ctx.err(SemanticError::static_shadowed_by_instance_method(
                decl.name, &m.name, arity, span,
            ));
        }
    }
}

/// The rung a class method sits at, refusing the one contradiction the two
/// spellings of privacy can produce.
///
/// `__` names the reserved internal namespace, which carries three jobs
/// besides privacy — collision refusal, builtin dispatch key, ABI symbol
/// name. A widening marker on such a name would leave the method reachable
/// while every reader of [`axle_hir::program::HirFunction::is_private`] still derived
/// "private" from the prefix, and the relational discharges read that field
/// to claim a class's own methods are the complete set of a helper's call
/// sites. Refusing the pair keeps the two answers one answer.
fn member_rung(
    ctx: &mut LowerCtx,
    m: &FunctionDecl,
    span: Span,
    diagnostics: Diagnostics,
) -> Visibility {
    let rung = resolve_rung(MemberForm::Class, m.visibility);
    if is_internal(&m.name) && rung != Visibility::Private {
        if diagnostics == Diagnostics::Emit {
            ctx.err(SemanticError::visibility_on_internal_method(&m.name, span));
        }
        return Visibility::Private;
    }
    rung
}
