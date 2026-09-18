//! Which user types an AST mentions.
//!
//! Pipeline role: read by [`super::synthesize_user_class_bases`], which needs
//! the set of type names a program names before any of them is lowered — a
//! base class, a field's type, a parameter's, a `catch` binding's. Entry: the
//! parsed `Program`. Exit: every [`TypeRef`] it mentions, in walk order.
//!
//! Separate from the synthesis it feeds because the two are different jobs:
//! this one only *reads* the AST and answers a set, while its caller mutates
//! the program being built. Keeping the walk here is also what keeps it
//! exhaustive — a new declaration or member shape is a missing arm in one
//! file rather than a quiet gap inside a function that does something else.

use axle_ast::declaration::{DeclarationKind, Parameter};
/// Collect every type referenced by a class base / trait / member
/// or a free-function signature across `ast`, flattened to a list of
/// [`TypeRef`]s for `synthesize_user_class_bases` to resolve. Recording
/// the outermost `<...>` lets the caller materialise generic
/// instantiations eagerly, before `preregister_ids` reserves user slots.
use axle_ast::Program;

use super::TypeRef;
use crate::hir_builder::declaration_visitor;

pub(super) fn collect_referenced_types(ast: &Program) -> Vec<TypeRef> {
    use axle_ast::AxleType;

    // Every `Named` reference inside `ty`, paired with the AST generic
    // argument list of the outermost one (so a generic reference routes
    // through `try_instantiate`). Recurses into wrappers and aggregates.
    fn collect_named<'a>(ty: &'a AxleType, out: &mut Vec<(&'a str, Option<&'a [AxleType]>)>) {
        match ty {
            AxleType::Named {
                name, generic_args, ..
            } => {
                let args_slot = (!generic_args.is_empty()).then_some(generic_args.as_slice());
                out.push((name.as_str(), args_slot));
                for g in generic_args {
                    collect_named(g, out);
                }
            }
            AxleType::Pointer(Some(inner))
            | AxleType::Nullable(inner)
            | AxleType::Range(inner)
            | AxleType::Task(inner)
            | AxleType::Future(inner) => collect_named(inner, out),
            AxleType::Array { element_type, .. } => collect_named(element_type, out),
            AxleType::Tuple(ts, _) => {
                for t in ts {
                    collect_named(t, out);
                }
            }
            // A function type carries named references in its parameter and
            // return positions (`fn(MyStdlibClass) : Other`); a `Simd` lane
            // is a nested type too. Walking them keeps the eager-synth window
            // over a class reached only through a callback / vector type, so a
            // later lazy synth can't shift `program.types` indices.
            AxleType::Function {
                params,
                return_type,
                ..
            } => {
                for p in params {
                    collect_named(p, out);
                }
                collect_named(return_type, out);
            }
            AxleType::Simd { lane, .. } => collect_named(lane, out),
            // Ground / sentinel types carry no nested named reference.
            // Enumerated (no bare `_`) so a future type-bearing `AxleType`
            // variant breaks compilation here instead of silently escaping
            // the eager-synth window — the same discipline the sibling
            // `collect_referenced_types` DeclarationKind match keeps.
            AxleType::Pointer(None)
            | AxleType::I8
            | AxleType::I16
            | AxleType::I32
            | AxleType::I64
            | AxleType::U8
            | AxleType::U16
            | AxleType::U32
            | AxleType::U64
            | AxleType::F32
            | AxleType::F64
            | AxleType::Boolean
            | AxleType::Char
            | AxleType::String
            | AxleType::Void
            | AxleType::Inferred
            | AxleType::Error => {}
        }
    }

    let mut to_resolve: Vec<TypeRef> = Vec::new();
    let push_type = |ty: &AxleType, span: axle_diagnostics::Span, sink: &mut Vec<TypeRef>| {
        let mut names = Vec::new();
        collect_named(ty, &mut names);
        for (n, args) in names {
            sink.push((n.to_string(), args.map(|a| a.to_vec()), span));
        }
    };

    // Exhaustive over `DeclarationKind`: every variant that can carry a
    // named type reference routes it to `push_type` so the eager-synth
    // window (cf. `synthesize_user_class_bases`) covers it. Variants that
    // carry no type to materialise are explicit empty arms — adding a
    // future type-bearing variant breaks this match instead of silently
    // reopening the index-shift hole. The synthetic-decl filter is the
    // same one `walk_declarations` applies, so the eager-synth window and
    // the pre-registration pass see an identical set of declarations.
    for decl in declaration_visitor::non_synthetic_declarations(ast) {
        match &decl.kind {
            DeclarationKind::Class(c) => {
                if let Some(base) = &c.base_class {
                    push_type(base, decl.span, &mut to_resolve);
                }
                for iface in &c.traits {
                    push_type(iface, decl.span, &mut to_resolve);
                }
                for memb in &c.members {
                    collect_member_types(memb, decl.span, &push_type, &mut to_resolve);
                }
            }
            // The base carries the whole hierarchy here: `exception E : Base`
            // names a stdlib exception this window must materialise before
            // any user id is reserved, exactly as a class base does. The
            // trait entries are pushed too — they are refused later, and the
            // refusal reads a resolved type.
            DeclarationKind::Exception(e) => {
                if let Some(base) = &e.base {
                    push_type(base, decl.span, &mut to_resolve);
                }
                for iface in &e.traits {
                    push_type(iface, decl.span, &mut to_resolve);
                }
                for memb in &e.members {
                    collect_member_types(memb, decl.span, &push_type, &mut to_resolve);
                }
            }
            DeclarationKind::Function(f) => {
                collect_fn_signature_types(
                    &f.params,
                    &f.return_type,
                    &f.throws,
                    decl.span,
                    &push_type,
                    &mut to_resolve,
                );
            }
            DeclarationKind::Struct(s) => {
                for field in &s.fields {
                    push_type(&field.field_type, decl.span, &mut to_resolve);
                }
                for m in &s.methods {
                    collect_fn_signature_types(
                        &m.params,
                        &m.return_type,
                        &m.throws,
                        decl.span,
                        &push_type,
                        &mut to_resolve,
                    );
                }
            }
            DeclarationKind::Trait(t) => {
                for parent in &t.supertraits {
                    push_type(parent, decl.span, &mut to_resolve);
                }
                for m in &t.methods {
                    collect_fn_signature_types(
                        &m.params,
                        &m.return_type,
                        &m.throws,
                        decl.span,
                        &push_type,
                        &mut to_resolve,
                    );
                }
            }
            DeclarationKind::Enum(e) => {
                for v in &e.variants {
                    for field in &v.fields {
                        push_type(field, decl.span, &mut to_resolve);
                    }
                }
            }
            DeclarationKind::TypeAlias(a) => push_type(&a.target, decl.span, &mut to_resolve),
            DeclarationKind::Variable(v) => {
                if let Some(t) = &v.var_type {
                    push_type(t, decl.span, &mut to_resolve);
                }
            }
            // `use` directives carry no inline type reference to
            // materialise — their stdlib imports are synthesised by
            // `synthesize_imports`.
            DeclarationKind::Use(_) => {}
        }
    }
    to_resolve
}

/// Push every named type a function-like signature references (params,
/// return, `throws`) into `sink`. Shared by free functions, struct /
/// trait methods so the positional walk stays in one place.
fn collect_fn_signature_types(
    params: &[Parameter],
    return_type: &axle_ast::AxleType,
    throws: &[axle_ast::AxleType],
    span: axle_diagnostics::Span,
    push_type: &impl Fn(&axle_ast::AxleType, axle_diagnostics::Span, &mut Vec<TypeRef>),
    sink: &mut Vec<TypeRef>,
) {
    for p in params {
        push_type(&p.param_type, span, sink);
    }
    push_type(return_type, span, sink);
    for t in throws {
        push_type(t, span, sink);
    }
}

/// Push every type referenced by a single class member (field type,
/// method param / return / throws, constructor params) into `sink`.
/// Destructors reference no types.
fn collect_member_types(
    memb: &axle_ast::ClassMember,
    span: axle_diagnostics::Span,
    push_type: &impl Fn(&axle_ast::AxleType, axle_diagnostics::Span, &mut Vec<TypeRef>),
    sink: &mut Vec<TypeRef>,
) {
    use axle_ast::ClassMember;
    match memb {
        ClassMember::Field(f) => push_type(&f.field_type, span, sink),
        ClassMember::Method(m) => {
            for p in &m.params {
                push_type(&p.param_type, span, sink);
            }
            push_type(&m.return_type, span, sink);
            for t in &m.throws {
                push_type(t, span, sink);
            }
        }
        ClassMember::Constructor(ctor) => {
            for p in &ctor.params {
                push_type(&p.param_type, span, sink);
            }
        }
        ClassMember::Destructor(_) => {}
    }
}
