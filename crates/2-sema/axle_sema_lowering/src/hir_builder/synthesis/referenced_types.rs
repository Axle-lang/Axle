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
use axle_ast::program::Program;

use super::TypeRef;
use crate::hir_builder::declaration_visitor;

pub(super) fn collect_referenced_types(ast: &Program) -> Vec<TypeRef> {
    use axle_ast::types::AxleType;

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
            | AxleType::Future(inner) => collect_named(inner, out),
            AxleType::Array { element_type, .. } => collect_named(element_type, out),
            AxleType::Tuple(ts, _) => {
                for t in ts {
                    collect_named(t, out);
                }
            }
            // A function type carries named references in its parameter and
            // return positions (`fn(MyStdlibClass) : Other`), a `Simd` lane a
            // nested type. Walking them keeps the eager-synth window over a
            // class reached only through a callback / vector type, so a later
            // lazy synth cannot shift `program.types` indices.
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
            AxleType::Bounded { base, .. } => collect_named(base, out),
            // Ground / sentinel types carry no nested named reference.
            // Enumerated (no bare `_`) so a new type-bearing `AxleType` variant
            // breaks compilation here instead of silently escaping the
            // eager-synth window — the discipline the sibling
            // `collect_referenced_types` match keeps.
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

    // Exhaustive over `DeclarationKind`: every variant carrying a named type
    // reference routes it to `push_type` for the eager-synth window; the rest
    // are explicit empty arms, so a new type-bearing variant breaks this match
    // rather than silently reopening the index-shift hole.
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
            // The base carries the whole hierarchy here: `exception E extends Base`
            // names a stdlib exception this window must materialise before any
            // user id is reserved, exactly as a class base does. The trait
            // entries are pushed too — they are refused later, and the refusal
            // reads a resolved type.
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
                    FnSignature {
                        params: &f.params,
                        return_type: &f.return_type,
                        throws: &f.throws,
                    },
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
                        FnSignature {
                            params: &m.params,
                            return_type: &m.return_type,
                            throws: &m.throws,
                        },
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
                        FnSignature {
                            params: &m.params,
                            return_type: &m.return_type,
                            throws: &m.throws,
                        },
                        decl.span,
                        &push_type,
                        &mut to_resolve,
                    );
                }
            }
            // The target may be a stdlib type this window must materialise
            // before the block is lowered against it.
            DeclarationKind::Impl(block) => {
                push_type(&block.target, decl.span, &mut to_resolve);
                for m in &block.methods {
                    collect_fn_signature_types(
                        FnSignature {
                            params: &m.params,
                            return_type: &m.return_type,
                            throws: &m.throws,
                        },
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

/// The type-bearing parts of a function-like declaration.
struct FnSignature<'a> {
    params: &'a [Parameter],
    return_type: &'a axle_ast::types::AxleType,
    throws: &'a [axle_ast::types::AxleType],
}

/// Push every named type a function-like signature references (params,
/// return, `throws`) into `sink`. Shared by free functions, struct /
/// trait methods so the positional walk stays in one place.
fn collect_fn_signature_types(
    signature: FnSignature<'_>,
    span: axle_diagnostics::Span,
    push_type: &impl Fn(&axle_ast::types::AxleType, axle_diagnostics::Span, &mut Vec<TypeRef>),
    sink: &mut Vec<TypeRef>,
) {
    for p in signature.params {
        push_type(&p.param_type, span, sink);
    }
    push_type(signature.return_type, span, sink);
    for t in signature.throws {
        push_type(t, span, sink);
    }
}

/// Push every type referenced by a single class member (field type,
/// method param / return / throws, constructor params) into `sink`.
/// Destructors reference no types.
fn collect_member_types(
    memb: &axle_ast::declaration::ClassMember,
    span: axle_diagnostics::Span,
    push_type: &impl Fn(&axle_ast::types::AxleType, axle_diagnostics::Span, &mut Vec<TypeRef>),
    sink: &mut Vec<TypeRef>,
) {
    use axle_ast::declaration::ClassMember;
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
