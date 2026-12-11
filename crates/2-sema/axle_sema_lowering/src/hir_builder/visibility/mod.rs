//! Member visibility — the ladder, resolved in one place.
//!
//! A class member's reach is one question with one answer, and the question is
//! the same whether the member is a field or a method: the rung it was
//! declared at, the module that declared it, and the type that declared it,
//! weighed against the site doing the asking. [`Sight`] is that triple;
//! [`is_visible_here`] is that answer.
//!
//! Two rules live here, and they live together because they are two halves of
//! one sentence — *what a marker grants* and *what its absence means*:
//!
//! - [`is_visible_here`] resolves the five rungs in a single exhaustive
//!   `match`, so a sixth cannot arrive half-honoured.
//! - [`resolve_rung`] resolves the **unmarked** rung from the declaration
//!   form, so "no marker" cannot mean the class in one file and the file in
//!   another.
//!
//! # What is deliberately not here
//!
//! The messages, which are [`SemanticError`] factories (CONV-008), and the
//! decision of *when* to ask. That second one is the load-bearing part: a
//! check is only a check if it cannot be skipped, so each kind of access asks
//! at the single point where that access is **built** — a field in
//! `expr::access_grp::access::lookup_field`, a method in
//! `expr::dispatch::calls::method::finish::finish_method_call`. Asking at the
//! call sites instead is how `obj?.field` once reached a field it could not
//! see: there was one more site than anyone had counted.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_ast::declaration::Visibility;
use axle_hir::program::HirTypeDef;

use crate::error::SemanticError;
use crate::hir_builder::ctx::{LowerCtx, Sight};
use crate::hir_builder::module_key::ModuleKey;

/// The declaration form a member was written in — which is what decides the
/// scope an *absent* marker names.
///
/// The two forms differ because what they are differs. A `class` hides its
/// state behind its methods, so the smallest scope enclosing one of its
/// members is the class. A `struct` **is** its state — it declares nothing
/// else — so it is open data: an unmarked member is as visible as the struct
/// itself, and the struct's own visibility is the only gate. A struct that
/// needs an invariant is a class. An `enum` is a value in the same way, and
/// follows the struct. A member can still be narrowed by writing a rung
/// (`pub(file)`, `pub(crate)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MemberForm {
    /// A member of a `class`.
    Class,
    /// A member of a `struct` or an `enum`.
    Value,
}

/// The rung a member actually sits at: `written` when the author wrote a
/// marker, and the form's own smallest scope when they wrote none.
///
/// Resolved once, when the declaration is lowered, so what reaches
/// [`is_visible_here`] is already a rung and the check has no second question
/// to ask. Resolving it in the parser instead would put `pub(file)` into
/// `axle fmt`'s output on every struct member, rewriting a source its author
/// never wrote.
pub(crate) fn resolve_rung(form: MemberForm, written: Visibility) -> Visibility {
    match (form, written) {
        // Only the absent marker is form-dependent; every written one means
        // exactly what it says, on either form.
        (MemberForm::Value, Visibility::Private) => Visibility::Public,
        (_, marked) => marked,
    }
}

/// Whether code being lowered at `ctx` may reach a member with this `sight`.
///
/// Four rungs name a place, nested — the declaring class, its file, its
/// crate, everywhere — and `pub(derived)` names a set of types instead, so it
/// is answered by the inheritance relation rather than by the module key.
pub(crate) fn is_visible_here(ctx: &LowerCtx, sight: Sight) -> bool {
    // The stdlib compiling itself reaches its own members. The flag is set
    // only when the *source* being compiled is a stdlib module, so it grants
    // user code nothing — and it is what keeps the modules that declare no
    // marker at all compiling.
    if ctx.opts.is_stdlib_module {
        return true;
    }
    let Sight {
        visibility,
        declared_in,
        declared_by,
    } = sight;
    match visibility {
        Visibility::Public => true,
        Visibility::Crate => match (declared_in, ctx.current_module) {
            (ModuleKey::User { krate: a, .. }, ModuleKey::User { krate: b, .. }) => a == b,
            // A stdlib member never reaches a user crate, whatever it is
            // marked: the two are not the same crate.
            _ => false,
        },
        Visibility::File => declared_in == ctx.current_module,
        // The two rungs below refuse on a missing owner rather than admit:
        // unattributable members are compiler-synthesised, so refusing costs an
        // untriggerable diagnostic while admitting would open them all.
        // Matches the class being lowered or a subclass — trait implementers too.
        Visibility::Derived => match (declared_by, ctx.fn_ctx.current_class) {
            (Some(owner), Some(here)) => ctx.is_subclass_or_same(here, owner),
            _ => false,
        },
        // Without a marker a member is its own declaration's. Keyed on
        // `declared_by` rather than on the class the table belongs to: an
        // inherited member is declared by the base, and inheriting one does
        // not grant the subclass a reach its author never gave.
        Visibility::Private => match (declared_by, ctx.fn_ctx.current_class) {
            (Some(owner), Some(here)) => owner == here,
            _ => false,
        },
    }
}

/// The ladder rung a stdlib export's recorded visibility stands for.
///
/// The blob keeps three rungs where the source ladder has five, and nothing
/// is lost: `pub(file)` and `pub(crate)` name scopes inside the stdlib, and
/// [`is_visible_here`] already refuses both to a user crate. Widening them
/// back would invent a reach the source never granted.
pub(crate) fn from_export(v: axle_hir_core::naming::Visibility) -> Visibility {
    use axle_hir_core::naming::Visibility as Exported;
    match v {
        Exported::Public => Visibility::Public,
        Exported::Derived => Visibility::Derived,
        Exported::Private => Visibility::Private,
    }
}

/// Whether `method` on `owner` is how the class keeps a trait's contract.
///
/// A trait member takes no rung of its own — it is as visible as the trait —
/// so a class that declares `: Quacker` has already published `quack`. Reading
/// the class's own rung there would give one method two answers: reachable
/// through the trait, refused on the receiver's own type, for the same call.
///
/// Asked only on the refusal path, which is why the closure walk costs
/// nothing: a call that its rung already admits never reaches here.
fn honours_a_trait_contract(ctx: &LowerCtx, method: &str, owner: Option<TypeId>) -> bool {
    let Some(owner) = owner else {
        return false;
    };
    ctx.program
        .implemented_trait_closure(owner)
        .into_iter()
        .any(|t| match ctx.program.type_def(t) {
            HirTypeDef::Trait { methods, .. } => methods.iter().any(|m| m.name == method),
            _ => false,
        })
}

/// Report a method the site cannot reach, and say which rung refused it.
///
/// The call is still built afterwards: one refused call yields one diagnostic
/// rather than a cascade of "method not found" from a caller that gave up.
pub(crate) fn check_method_visible(
    ctx: &mut LowerCtx,
    method: &str,
    sight: Sight,
    span: Span,
) -> bool {
    if is_visible_here(ctx, sight) || honours_a_trait_contract(ctx, method, sight.declared_by) {
        return true;
    }
    // The class to name is the one that *declared* the method, not the one
    // the call went through: an inherited method is the base's, and the
    // declaration a reader must go widen is the base's too.
    let owner = match sight.declared_by {
        Some(id) => ctx.pretty_type(&HirType::User(id)),
        None => String::new(),
    };
    ctx.err(SemanticError::method_not_visible(
        method,
        &owner,
        sight.visibility,
        span,
    ));
    false
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::SourceId;
    use axle_hir_core::ids::{CrateId, TypeId};

    use super::*;
    use crate::error::ErrorCode;

    /// A sight naming `owner`, declared in `module`, at `rung`.
    fn sight(rung: Visibility, module: ModuleKey, owner: Option<TypeId>) -> Sight {
        Sight {
            visibility: rung,
            declared_in: module,
            declared_by: owner,
        }
    }

    fn other_file() -> ModuleKey {
        ModuleKey::User {
            krate: CrateId::ROOT,
            file: SourceId(7),
        }
    }

    fn other_crate() -> ModuleKey {
        ModuleKey::User {
            krate: CrateId(9),
            file: SourceId(7),
        }
    }

    /// Lowering inside `class`, in the default module.
    fn ctx_in(class: Option<TypeId>) -> LowerCtx {
        let mut ctx = LowerCtx::new();
        ctx.fn_ctx.current_class = class;
        ctx
    }

    /// A context holding one real class, so the refusal can name it — the
    /// diagnostic resolves the owner's id against the program, exactly as it
    /// does in a compilation.
    fn ctx_with_a_class() -> (LowerCtx, TypeId) {
        let mut ctx = LowerCtx::new();
        let id = ctx.program.push_type(HirTypeDef::Class {
            name: "Counter".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            facts: Default::default(),
            span: Span::dummy(),
        });
        (ctx, id)
    }

    // ── resolve_rung: what an absent marker means ────────────────────────

    #[test]
    fn test_resolve_rung_class_unmarked_is_the_class() {
        assert_eq!(
            resolve_rung(MemberForm::Class, Visibility::Private),
            Visibility::Private
        );
    }

    /// A struct *is* its state, so an unmarked member is open: the struct's own
    /// visibility is what decides who reaches it.
    #[test]
    fn test_resolve_rung_value_unmarked_is_public() {
        assert_eq!(
            resolve_rung(MemberForm::Value, Visibility::Private),
            Visibility::Public
        );
    }

    /// Only the absent marker is form-dependent. A written one means exactly
    /// what it says on either form — including a `pub(file)` on a class
    /// member, which must not be mistaken for the struct default.
    #[test]
    fn test_resolve_rung_written_marker_is_untouched_on_both_forms() {
        for rung in [
            Visibility::Derived,
            Visibility::File,
            Visibility::Crate,
            Visibility::Public,
        ] {
            for form in [MemberForm::Class, MemberForm::Value] {
                assert_eq!(resolve_rung(form, rung), rung, "{form:?} / {rung:?}");
            }
        }
    }

    // ── is_visible_here: each rung ───────────────────────────────────────

    #[test]
    fn test_is_visible_here_public_reaches_a_foreign_crate() {
        let ctx = ctx_in(None);
        let s = sight(Visibility::Public, other_crate(), Some(TypeId::new(1)));
        assert!(is_visible_here(&ctx, s));
    }

    #[test]
    fn test_is_visible_here_unmarked_reaches_its_own_class() {
        let ctx = ctx_in(Some(TypeId::new(3)));
        let s = sight(
            Visibility::Private,
            ModuleKey::default(),
            Some(TypeId::new(3)),
        );
        assert!(is_visible_here(&ctx, s));
    }

    /// The case the whole rule turns on: a free function is in no class, so
    /// an unmarked member is out of its reach even in the same file.
    #[test]
    fn test_is_visible_here_unmarked_refuses_a_free_function() {
        let ctx = ctx_in(None);
        let s = sight(
            Visibility::Private,
            ModuleKey::default(),
            Some(TypeId::new(3)),
        );
        assert!(!is_visible_here(&ctx, s));
    }

    /// `pub(file)` exists as a rung precisely because the unmarked one is
    /// narrower: a sibling class in the same file must not reach it.
    #[test]
    fn test_is_visible_here_unmarked_refuses_a_sibling_class() {
        let ctx = ctx_in(Some(TypeId::new(4)));
        let s = sight(
            Visibility::Private,
            ModuleKey::default(),
            Some(TypeId::new(3)),
        );
        assert!(!is_visible_here(&ctx, s));
    }

    #[test]
    fn test_is_visible_here_file_reaches_a_sibling_class() {
        let ctx = ctx_in(Some(TypeId::new(4)));
        let s = sight(Visibility::File, ModuleKey::default(), Some(TypeId::new(3)));
        assert!(is_visible_here(&ctx, s));
    }

    #[test]
    fn test_is_visible_here_file_refuses_another_file() {
        let ctx = ctx_in(None);
        let s = sight(Visibility::File, other_file(), Some(TypeId::new(3)));
        assert!(!is_visible_here(&ctx, s));
    }

    #[test]
    fn test_is_visible_here_crate_reaches_another_file_of_the_same_crate() {
        let ctx = ctx_in(None);
        let s = sight(Visibility::Crate, other_file(), Some(TypeId::new(3)));
        assert!(is_visible_here(&ctx, s));
    }

    #[test]
    fn test_is_visible_here_crate_refuses_another_crate() {
        let ctx = ctx_in(None);
        let s = sight(Visibility::Crate, other_crate(), Some(TypeId::new(3)));
        assert!(!is_visible_here(&ctx, s));
    }

    /// A stdlib member never reaches a user crate whatever it is marked —
    /// the two are not the same crate, so `pub(crate)` is not a back door.
    #[test]
    fn test_is_visible_here_crate_refuses_a_stdlib_member_from_user_code() {
        let ctx = ctx_in(None);
        let s = sight(Visibility::Crate, ModuleKey::Stdlib, Some(TypeId::new(3)));
        assert!(!is_visible_here(&ctx, s));
    }

    /// An unattributable member is one the compiler synthesised, and no user
    /// source names one. Refusing costs a diagnostic nobody can trigger;
    /// admitting would open every synthesised member to every module.
    #[test]
    fn test_is_visible_here_missing_owner_refuses_rather_than_admits() {
        let ctx = ctx_in(Some(TypeId::new(3)));
        for rung in [Visibility::Private, Visibility::Derived] {
            let s = sight(rung, ModuleKey::default(), None);
            assert!(!is_visible_here(&ctx, s), "{rung:?}");
        }
    }

    /// The short-circuit that lets the stdlib's own modules compile with no
    /// markers. It reads the *source being compiled*, so it grants user code
    /// nothing.
    #[test]
    fn test_is_visible_here_stdlib_build_reaches_every_rung() {
        let mut ctx = ctx_in(None);
        ctx.opts.is_stdlib_module = true;
        for rung in [Visibility::Private, Visibility::Derived, Visibility::File] {
            let s = sight(rung, ModuleKey::Stdlib, None);
            assert!(is_visible_here(&ctx, s), "{rung:?}");
        }
    }

    // ── from_export: reading a rung back off the blob ────────────────────

    #[test]
    fn test_from_export_maps_each_recorded_rung() {
        use axle_hir_core::naming::Visibility as Exported;
        assert_eq!(from_export(Exported::Public), Visibility::Public);
        assert_eq!(from_export(Exported::Derived), Visibility::Derived);
        assert_eq!(from_export(Exported::Private), Visibility::Private);
    }

    // ── check_method_visible: the diagnostic half ────────────────────────

    #[test]
    fn test_check_method_visible_reports_the_refusal_once() {
        let (mut ctx, owner) = ctx_with_a_class();
        let s = sight(Visibility::Private, ModuleKey::default(), Some(owner));
        let ok = check_method_visible(&mut ctx, "inc", s, Span::dummy());
        assert!(!ok);
        assert_eq!(ctx.errors.len(), 1, "one refusal, one diagnostic");
        assert_eq!(ctx.errors[0].code, ErrorCode::E0004);
    }

    #[test]
    fn test_check_method_visible_stays_silent_when_reachable() {
        let (mut ctx, owner) = ctx_with_a_class();
        let s = sight(Visibility::Public, ModuleKey::default(), Some(owner));
        let ok = check_method_visible(&mut ctx, "value", s, Span::dummy());
        assert!(ok);
        assert!(ctx.errors.is_empty());
    }
}
