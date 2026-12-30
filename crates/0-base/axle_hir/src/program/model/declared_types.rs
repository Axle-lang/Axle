//! Every type a program writes outside a body: a function's signature and its
//! locals, a definition's members, a global, the tables a trait edge fills.
//!
//! A pass that replaces a type replaces it here and in the bodies, or the two name
//! different things. The walks are written once so that a new declaration that
//! carries a type has one place to be added to; the matches name every shape of a
//! definition for the same reason.

use axle_hir_core::ty::HirType;

use crate::program::{HirFunction, HirProgram, HirTypeDef};

impl HirFunction {
    /// Hand `visit` the type of each parameter and local, what the function
    /// returns, and what it throws.
    pub fn for_each_signature_type(&self, visit: &mut impl FnMut(&HirType)) {
        self.params.iter().for_each(|param| visit(&param.ty));
        self.locals.iter().for_each(|local| visit(&local.ty));
        self.throws.iter().for_each(&mut *visit);
        visit(&self.return_type);
        visit(&self.effective_return_type);
    }

    /// [`Self::for_each_signature_type`], for a pass that replaces them.
    pub fn for_each_signature_type_mut(&mut self, visit: &mut impl FnMut(&mut HirType)) {
        self.params
            .iter_mut()
            .for_each(|param| visit(&mut param.ty));
        self.locals
            .iter_mut()
            .for_each(|local| visit(&mut local.ty));
        self.throws.iter_mut().for_each(&mut *visit);
        visit(&mut self.return_type);
        visit(&mut self.effective_return_type);
    }
}

impl HirTypeDef {
    fn for_each_member_type_mut(&mut self, visit: &mut impl FnMut(&mut HirType)) {
        match self {
            HirTypeDef::Struct {
                fields, type_args, ..
            }
            | HirTypeDef::Class {
                fields, type_args, ..
            } => {
                fields.iter_mut().for_each(|field| visit(&mut field.ty));
                type_args.iter_mut().for_each(visit);
            }
            HirTypeDef::Exception { fields, .. } => {
                fields.iter_mut().for_each(|field| visit(&mut field.ty));
            }
            HirTypeDef::Enum { variants, .. } => variants
                .iter_mut()
                .flat_map(|variant| &mut variant.fields)
                .for_each(visit),
            HirTypeDef::Trait { methods, .. } => {
                for contract in methods {
                    contract.params.iter_mut().for_each(|p| visit(&mut p.ty));
                    contract.throws.iter_mut().for_each(&mut *visit);
                    visit(&mut contract.return_type);
                }
            }
            HirTypeDef::Alias { target, .. } => visit(target),
        }
    }
}

impl HirProgram {
    /// Hand `visit` every type written outside a function, for a pass that
    /// replaces them.
    pub fn for_each_declared_type_mut(&mut self, visit: &mut impl FnMut(&mut HirType)) {
        for (_, definition) in &mut self.types {
            definition.for_each_member_type_mut(visit);
        }
        self.globals.iter_mut().for_each(|g| visit(&mut g.ty));

        let edges = self.trait_edge_args.iter_mut();
        edges.flat_map(|edge| &mut edge.args).for_each(&mut *visit);

        let bodies = self.impl_methods.iter_mut();
        bodies.for_each(|body| visit(&mut body.receiver));

        let boxes = self.trait_box_rows.iter_mut();
        boxes.for_each(|row| visit(&mut row.value_ty));
    }
}
