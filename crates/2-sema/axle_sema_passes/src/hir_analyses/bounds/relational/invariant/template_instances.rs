//! Which instantiation of a generic class derives the invariant its siblings
//! share.
//!
//! The instances of one template share its field layout, and an invariant names
//! only field indices, so the fixpoint is run on the first instance that has a
//! constructor to read and its answer is handed to the others. "First" is the
//! kernel's [`ClaimTable`]: the instance that claims its template derives, every
//! later one is told who holds it.
//!
//! Entry: the program's type table. Exit: one deriving instance per template
//! that had a claimant, and [`TemplateInstances::share`] copying its invariant.

use std::collections::HashMap;

use axle_hir_core::ids::TypeId;

use axle_hir::program::{HirProgram, HirTypeDef};

use axle_sema_kernel::claim::ClaimTable;

use super::InvEdge;

/// The template of every instantiated class, and the instance deriving for each.
pub(super) struct TemplateInstances {
    /// Instance → the template it was instantiated from.
    template_of: HashMap<TypeId, TypeId>,
    /// Template → the instance that derives its invariant.
    deriving: ClaimTable<TypeId, TypeId>,
}

impl TemplateInstances {
    pub(super) fn of(program: &HirProgram) -> Self {
        let template_of = program
            .types
            .iter()
            .filter_map(|(instance, def)| match def {
                HirTypeDef::Class {
                    template_id: Some(template),
                    ..
                } => Some((*instance, *template)),
                _ => None,
            })
            .collect();
        TemplateInstances {
            template_of,
            deriving: ClaimTable::new(),
        }
    }

    /// Whether `class` derives an invariant of its own. A class no template
    /// made always does; an instance does when it is the first of its template
    /// to ask, and then stands for its siblings.
    ///
    /// Asked only of an instance that has a constructor to read: one nothing
    /// constructs must not claim its template, or its siblings that do run
    /// would be left without an invariant.
    pub(super) fn derives(&mut self, class: TypeId) -> bool {
        match self.template_of.get(&class) {
            Some(&template) => self.deriving.claim(template, class).is_granted(),
            None => true,
        }
    }

    /// Hand every instance the invariant its template's deriving instance
    /// earned. An instance whose template nobody claimed, or whose deriving
    /// instance earned none, gets none.
    pub(super) fn share(&self, invariants: &mut HashMap<TypeId, Vec<InvEdge>>) {
        let shared: Vec<(TypeId, Vec<InvEdge>)> = self
            .template_of
            .iter()
            .filter_map(|(&instance, template)| {
                let deriving = *self.deriving.holder(template)?;
                let edges = invariants.get(&deriving)?;
                (deriving != instance).then(|| (instance, edges.clone()))
            })
            .collect();
        invariants.extend(shared);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use axle_hir_core::positions::FieldIndex;

    use super::*;
    use crate::hir_analyses::relational::domain::terms::Term;

    const LEN_LE_CAP: InvEdge = (
        Term::Field(FieldIndex::new(1)),
        Term::Field(FieldIndex::new(0)),
        0,
    );

    fn push_class(program: &mut HirProgram, name: &str, template: Option<TypeId>) -> TypeId {
        program.push_type(HirTypeDef::Class {
            name: name.to_string(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: template,
            span: Span::new(0, 1),
            facts: Default::default(),
        })
    }

    /// A template `List`, three instances of it, and a plain class.
    struct Fixture {
        program: HirProgram,
        of_i32: TypeId,
        of_i64: TypeId,
        of_string: TypeId,
        plain: TypeId,
    }

    fn fixture() -> Fixture {
        let mut program = HirProgram::new();
        let template = push_class(&mut program, "List", None);
        let of_i32 = push_class(&mut program, "List<i32>", Some(template));
        let of_i64 = push_class(&mut program, "List<i64>", Some(template));
        let of_string = push_class(&mut program, "List<string>", Some(template));
        let plain = push_class(&mut program, "Ring", None);
        Fixture {
            program,
            of_i32,
            of_i64,
            of_string,
            plain,
        }
    }

    #[test]
    fn test_template_instances_first_instance_derives_and_the_next_do_not() {
        let fx = fixture();
        let mut instances = TemplateInstances::of(&fx.program);
        assert!(instances.derives(fx.of_i32));
        assert!(!instances.derives(fx.of_i64));
        assert!(!instances.derives(fx.of_string));
    }

    #[test]
    fn test_template_instances_whichever_instance_asks_first_derives() {
        let fx = fixture();
        let mut instances = TemplateInstances::of(&fx.program);
        assert!(instances.derives(fx.of_string));
        assert!(!instances.derives(fx.of_i32));
    }

    #[test]
    fn test_template_instances_plain_class_always_derives() {
        let fx = fixture();
        let mut instances = TemplateInstances::of(&fx.program);
        assert!(instances.derives(fx.plain));
        assert!(instances.derives(fx.plain));
    }

    #[test]
    fn test_template_instances_plain_class_does_not_claim_for_the_instances() {
        let fx = fixture();
        let mut instances = TemplateInstances::of(&fx.program);
        assert!(instances.derives(fx.plain));
        assert!(instances.derives(fx.of_i32));
    }

    #[test]
    fn test_template_instances_share_copies_to_every_sibling() {
        // `List<string>` never asked: it had no constructor to read, and still
        // shares what the deriving instance earned.
        let fx = fixture();
        let mut instances = TemplateInstances::of(&fx.program);
        instances.derives(fx.of_i32);
        instances.derives(fx.of_i64);
        let mut invariants = HashMap::from([(fx.of_i32, vec![LEN_LE_CAP])]);
        instances.share(&mut invariants);
        assert_eq!(invariants.get(&fx.of_i64), Some(&vec![LEN_LE_CAP]));
        assert_eq!(invariants.get(&fx.of_string), Some(&vec![LEN_LE_CAP]));
        assert_eq!(invariants.get(&fx.of_i32), Some(&vec![LEN_LE_CAP]));
    }

    #[test]
    fn test_template_instances_share_gives_nothing_when_the_deriving_instance_earned_none() {
        let fx = fixture();
        let mut instances = TemplateInstances::of(&fx.program);
        instances.derives(fx.of_i32);
        let mut invariants = HashMap::new();
        instances.share(&mut invariants);
        assert!(invariants.is_empty());
    }

    #[test]
    fn test_template_instances_share_gives_nothing_when_no_instance_claimed() {
        let fx = fixture();
        let instances = TemplateInstances::of(&fx.program);
        let mut invariants = HashMap::from([(fx.plain, vec![LEN_LE_CAP])]);
        instances.share(&mut invariants);
        assert_eq!(invariants.len(), 1);
    }

    #[test]
    fn test_template_instances_share_leaves_a_plain_class_alone() {
        let fx = fixture();
        let mut instances = TemplateInstances::of(&fx.program);
        instances.derives(fx.of_i32);
        let mut invariants = HashMap::from([(fx.of_i32, vec![LEN_LE_CAP])]);
        instances.share(&mut invariants);
        assert!(!invariants.contains_key(&fx.plain));
    }
}
