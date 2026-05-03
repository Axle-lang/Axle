//! AST type declarations → `HirTypeDef`.
//!
//! Handles `StructDecl`, `ClassDecl`, `InterfaceDecl`, `EnumDecl`,
//! `TypeAliasDecl`. The `TypeId` for each definition is allocated
//! by `build_hir`'s pre-pass; these converters receive both the
//! AST declaration and the id its stub already occupies, so the
//! returned `HirTypeDef` can be slotted in by index.

use super::ctx::{FieldLayoutEntry, LowerCtx, MethodEntry};
use super::types::resolve_type;
use crate::error::SemanticError;
use axle_ast::declaration::{
    ClassDecl, ClassMember, EnumDecl, InterfaceDecl, StructDecl, StructField, TypeAliasDecl,
};
use axle_diagnostics::Span;
use axle_hir::{
    naming, FunctionId, HirEnumVariant, HirField, HirInterfaceMethod, HirParameter, HirTypeDef,
    MethodId, TypeId,
};

pub fn struct_def(ctx: &mut LowerCtx, id: TypeId, decl: &StructDecl, span: Span) -> HirTypeDef {
    let fields: Vec<HirField> = decl
        .fields
        .iter()
        .map(|f| lower_field(ctx, f, span))
        .collect();
    // Capture per-field visibility from the AST so
    // `access::field_access` can enforce the visibility rules.
    let layout: Vec<FieldLayoutEntry> = decl
        .fields
        .iter()
        .zip(&fields)
        .map(|(ast_field, hir_field)| FieldLayoutEntry {
            name: hir_field.name.clone(),
            ty: hir_field.ty.clone(),
            visibility: ast_field.visibility,
        })
        .collect();
    record_field_layout_with_vis(ctx, id, layout);
    // On a miss we emit the diagnostic but skip the entry — no
    // `TypeId::new(0)` sentinel leaks into the `implements` list
    // where it would silently reference whichever type owns slot 0.
    let implements = decl
        .implements
        .iter()
        .filter_map(|name| match ctx.naming.ids.lookup_type(name) {
            Some(id) => Some(id),
            None => {
                ctx.err(SemanticError::undefined_type(name, span));
                None
            }
        })
        .collect();
    HirTypeDef::Struct {
        name: decl.name.clone(),
        fields,
        implements,
    }
}

pub fn class_def(ctx: &mut LowerCtx, id: TypeId, decl: &ClassDecl, span: Span) -> HirTypeDef {
    let (fields, layout, methods, method_table) = lower_class_members(ctx, decl, span);

    record_field_layout_with_vis(ctx, id, layout);
    ctx.naming.sigs.method_tables.insert(id, method_table);
    ctx.naming.sigs.class_type_ids.insert(id);

    let (base, interfaces) = lower_class_inheritance(ctx, decl, span);
    HirTypeDef::Class {
        name: decl.name.clone(),
        is_abstract: decl.is_abstract,
        base,
        interfaces,
        fields,
        methods,
    }
}

/// Walk every member of a class declaration and split into:
/// - the field layout (HirField + visibility for access checks),
/// - the method id list (in declaration order),
/// - the per-class method table mapping method name → (id, fn).
///
/// Each method/ctor/dtor reference looks up the placeholder id
/// reserved by pass 1; a missed lookup emits `E0014` (pre-pass
/// missing) and skips the member rather than poisoning later
/// dispatch.
fn lower_class_members(
    ctx: &mut LowerCtx,
    decl: &ClassDecl,
    span: Span,
) -> (
    Vec<HirField>,
    Vec<FieldLayoutEntry>,
    Vec<FunctionId>,
    std::collections::HashMap<String, MethodEntry>,
) {
    let mut fields: Vec<HirField> = Vec::new();
    let mut layout: Vec<FieldLayoutEntry> = Vec::new();
    let mut method_ids: Vec<FunctionId> = Vec::new();
    let mut method_table: std::collections::HashMap<String, MethodEntry> =
        std::collections::HashMap::new();

    for member in &decl.members {
        match member {
            ClassMember::Field(f) => {
                let hir_field = lower_field(ctx, f, span);
                layout.push(FieldLayoutEntry {
                    name: hir_field.name.clone(),
                    ty: hir_field.ty.clone(),
                    visibility: f.visibility,
                });
                fields.push(hir_field);
            }
            ClassMember::Method(m) => {
                let key = naming::qualify(&decl.name, &m.name);
                register_class_method(ctx, &key, &m.name, span, &mut method_ids, &mut method_table);
            }
            ClassMember::Constructor(_) => {
                let key = axle_hir::naming::ctor_of(&decl.name);
                let display_key = format!("constructor `{}`", key);
                register_class_member_fn(
                    ctx,
                    &key,
                    &display_key,
                    axle_hir::naming::CTOR_NAME,
                    span,
                    &mut method_ids,
                    &mut method_table,
                );
            }
            ClassMember::Destructor(_) => {
                let key = naming::dtor_of(&decl.name);
                let display_key = format!("destructor `{}`", key);
                register_class_member_fn(
                    ctx,
                    &key,
                    &display_key,
                    naming::DTOR_NAME,
                    span,
                    &mut method_ids,
                    &mut method_table,
                );
            }
        }
    }

    (fields, layout, method_ids, method_table)
}

/// Resolve `decl.base_class` and `decl.interfaces` to concrete
/// `TypeId`s via the `IdTable`. Unknown names silently drop —
/// the duplicate diagnostic would have already fired during
/// preregister; emitting again here would double-report.
fn lower_class_inheritance(
    ctx: &mut LowerCtx,
    decl: &ClassDecl,
    span: Span,
) -> (Option<TypeId>, Vec<TypeId>) {
    let base = decl
        .base_class
        .as_ref()
        .and_then(|t| resolve_inherited_type(ctx, t, span));
    let interfaces = decl
        .interfaces
        .iter()
        .filter_map(|t| resolve_inherited_type(ctx, t, span))
        .collect();
    (base, interfaces)
}

/// Resolve a base-class / interface reference to a registered
/// `TypeId`. An unnamed (e.g. structural / tuple / function) base
/// pushes E0001 and an unknown named base pushes E0014; both return
/// `None` so the caller keeps walking the rest of the inheritance
/// list without poisoning the HIR.
///
/// Audit AUDIT_MAINTENANCE_AXLE_v2 § 13.1.14 — previously the
/// non-named case fell through `as_named?` and was silently dropped
/// (no diagnostic).
fn resolve_inherited_type(
    ctx: &mut LowerCtx,
    ty: &axle_ast::AxleType,
    span: Span,
) -> Option<TypeId> {
    let Some(name) = as_named(ty) else {
        ctx.err(SemanticError::type_mismatch(
            "class base must be a named type (interfaces or classes)",
            span,
        ));
        return None;
    };
    if let Some(id) = ctx.naming.ids.lookup_type(name) {
        return Some(id);
    }
    ctx.err(SemanticError::undefined_type(name, span));
    None
}

/// Body shared by Method / Constructor / Destructor registration
/// — look up the pre-reserved `FunctionId`, append it to the
/// method id list, and bind it in the method table under
/// `table_key`. On a miss, emit `pre_pass_missing(display_key)`
/// and skip the member.
fn register_class_member_fn(
    ctx: &mut LowerCtx,
    lookup_key: &str,
    display_key: &str,
    table_key: &str,
    span: Span,
    method_ids: &mut Vec<FunctionId>,
    method_table: &mut std::collections::HashMap<String, MethodEntry>,
) {
    let Some(fn_id) = ctx.naming.ids.lookup_function(lookup_key) else {
        ctx.err(SemanticError::pre_pass_missing(display_key, span));
        return;
    };
    let meth_id = MethodId::new(method_ids.len() as u32);
    method_ids.push(fn_id);
    method_table.insert(
        table_key.to_string(),
        MethodEntry {
            method: meth_id,
            function: fn_id,
        },
    );
}

/// Method-specific wrapper around [`register_class_member_fn`] —
/// the display message format and table key both derive from the
/// method's own name.
fn register_class_method(
    ctx: &mut LowerCtx,
    lookup_key: &str,
    method_name: &str,
    span: Span,
    method_ids: &mut Vec<FunctionId>,
    method_table: &mut std::collections::HashMap<String, MethodEntry>,
) {
    let display_key = format!("class method `{}`", lookup_key);
    register_class_member_fn(
        ctx,
        lookup_key,
        &display_key,
        method_name,
        span,
        method_ids,
        method_table,
    );
}

/// Record the per-type field layout (name, HIR type, visibility)
/// so access checks and codegen can look up fields by TypeId.
/// Called from `struct_def` / `class_def` once the AST source is
/// aligned with the lowered HIR fields.
fn record_field_layout_with_vis(ctx: &mut LowerCtx, id: TypeId, entries: Vec<FieldLayoutEntry>) {
    ctx.naming.sigs.field_layouts.insert(id, entries);
}

pub fn interface_def(ctx: &mut LowerCtx, decl: &InterfaceDecl, _span: Span) -> HirTypeDef {
    let methods = decl
        .methods
        .iter()
        .map(|m| {
            let params: Vec<HirParameter> = m
                .params
                .iter()
                .map(|p| HirParameter {
                    id: ctx.alloc_param_id(),
                    name: p.name.clone(),
                    ty: resolve_type(ctx, &p.param_type, p.span),
                    ownership: p.ownership,
                    span: p.span,
                    noalias: false,
                    slot_class: axle_hir::SlotClass::default(),
                })
                .collect();
            let return_type = resolve_type(ctx, &m.return_type, m.span);
            let throws = m
                .throws
                .iter()
                .map(|t| resolve_type(ctx, t, m.span))
                .collect();
            HirInterfaceMethod {
                name: m.name.clone(),
                params,
                return_type,
                throws,
                span: m.span,
            }
        })
        .collect();
    HirTypeDef::Interface {
        name: decl.name.clone(),
        methods,
    }
}

pub fn enum_def(ctx: &mut LowerCtx, decl: &EnumDecl, _span: Span) -> HirTypeDef {
    // Audit AUDIT_MAINTENANCE_AXLE_v2 § 13.1.13 — diagnose duplicate
    // variant names. Without this `scoped_path` would silently bind to
    // the first occurrence and the others become unreachable.
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for v in &decl.variants {
        if !seen.insert(v.name.as_str()) {
            ctx.err(SemanticError::duplicate_enum_variant(
                &decl.name,
                &v.name,
                v.span,
            ));
        }
    }
    let variants = decl
        .variants
        .iter()
        .map(|v| HirEnumVariant {
            name: v.name.clone(),
            fields: v
                .fields
                .iter()
                .map(|t| resolve_type(ctx, t, v.span))
                .collect(),
            span: v.span,
        })
        .collect();
    HirTypeDef::Enum {
        name: decl.name.clone(),
        variants,
    }
}

pub fn alias_def(ctx: &mut LowerCtx, decl: &TypeAliasDecl, span: Span) -> HirTypeDef {
    HirTypeDef::Alias {
        name: decl.name.clone(),
        target: resolve_type(ctx, &decl.target, span),
    }
}

fn lower_field(ctx: &mut LowerCtx, f: &StructField, _span: Span) -> HirField {
    HirField {
        name: f.name.clone(),
        ty: resolve_type(ctx, &f.field_type, f.span),
        span: f.span,
    }
}

fn as_named(t: &axle_ast::AxleType) -> Option<&str> {
    match t {
        axle_ast::AxleType::Named { name, .. } => Some(name),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::declaration::{EnumVariant, Mutability, StructField};
    // `Visibility` is re-exported from `axle_ast::declaration`.
    use axle_ast::declaration::Visibility;
    use axle_ast::AxleType;
    use axle_hir::HirType;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn field(name: &str, ty: AxleType) -> StructField {
        StructField {
            name: name.into(),
            field_type: ty,
            annotations: vec![],
            visibility: Visibility::Public,
            is_shared: false,
            mutability: Mutability::Mutable,
            is_volatile: false,
            span: sp(),
        }
    }

    #[test]
    fn struct_with_two_fields_records_layout() {
        let mut ctx = LowerCtx::new();
        let decl = StructDecl {
            name: "Point".into(),
            fields: vec![field("x", AxleType::I32), field("y", AxleType::I32)],
            methods: vec![],
            generic_params: vec![],
            implements: vec![],
        };
        let id = TypeId::new(3);
        let def = struct_def(&mut ctx, id, &decl, sp());
        let HirTypeDef::Struct { name, fields, .. } = def else {
            panic!();
        };
        assert_eq!(name, "Point");
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].ty, HirType::I32);
        // Layout registered under `id`.
        let layout = ctx.naming.sigs.field_layouts.get(&id).unwrap();
        assert_eq!(layout.len(), 2);
        assert_eq!(layout[0].name, "x");
        assert_eq!(layout[1].name, "y");
    }

    #[test]
    fn enum_with_variants() {
        let mut ctx = LowerCtx::new();
        let decl = EnumDecl {
            name: "Color".into(),
            variants: vec![
                EnumVariant {
                    name: "Red".into(),
                    fields: vec![],
                    span: sp(),
                },
                EnumVariant {
                    name: "Rgb".into(),
                    fields: vec![AxleType::I32, AxleType::I32, AxleType::I32],
                    span: sp(),
                },
            ],
        };
        let def = enum_def(&mut ctx, &decl, sp());
        let HirTypeDef::Enum { variants, .. } = def else {
            panic!();
        };
        assert_eq!(variants.len(), 2);
        assert_eq!(variants[1].fields.len(), 3);
    }

    #[test]
    fn alias_resolves_target() {
        let mut ctx = LowerCtx::new();
        let decl = TypeAliasDecl {
            name: "Word".into(),
            target: AxleType::I32,
        };
        let def = alias_def(&mut ctx, &decl, sp());
        let HirTypeDef::Alias { target, .. } = def else {
            panic!();
        };
        assert_eq!(target, HirType::I32);
    }
}
