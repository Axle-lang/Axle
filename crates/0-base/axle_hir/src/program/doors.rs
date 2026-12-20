//! The doors of the id-addressed tables: the only way a function, type, lambda,
//! global or string enters a [`HirProgram`].
//!
//! Entry invariant: every id equals the table length at the push, so an append
//! never moves an id already handed out. That is what lets a pass run after the
//! name tables freeze (`synth_destructors`, `async_lowering`) and still push.
//! `set_function` and `set_type` overwrite a slot a push or a reservation
//! already made, which moves nothing; neither checks that the slot was still
//! empty, so the caller owns the "written once" half of the contract.
//! `check_program_tables_pushed_through_one_door.sh` holds every length-changing
//! or order-changing call on `functions` / `types` / `globals` to these doors,
//! because a caller that computed its own id, or reordered the table under one
//! already handed out, shifts a slot every consumer has indexed.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, GlobalId, LambdaId, StringId, TypeId};

use super::model::function::HirFunction;
use super::model::lambda::HirLambda;
use super::model::type_def::{DeclaredKind, HirGlobal, HirTypeDef};
use super::HirProgram;

/// The id a table of `len` entries mints next. A table past `u32::MAX` entries
/// would alias an id, so exhaustion stops the compile instead of truncating.
fn table_id(len: usize) -> u32 {
    u32::try_from(len).expect("a program table holds fewer than u32::MAX entries")
}

impl HirProgram {
    /// An empty program: no functions, types, globals or strings yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a function and return its [`FunctionId`]; the incoming `f.id` is
    /// overwritten. A new function carries no stamp derived from its body, so
    /// the program's body stamps stop being fresh.
    pub fn push_function(&mut self, mut f: HirFunction) -> FunctionId {
        let id = FunctionId::new(table_id(self.functions.len()));
        f.id = id;
        self.functions.push(f);
        self.forget_body_stamps();
        id
    }

    /// Overwrite the function at `id` with `hf`, preserving the id. Fills the
    /// slot `RegisterVisitor` reserved for the `LowerDeclarationsVisitor`. The
    /// id always comes from a prior [`Self::push_function`], so an out-of-range
    /// one is a programming error.
    pub fn set_function(&mut self, id: FunctionId, mut hf: HirFunction) {
        hf.id = id;
        *self
            .functions
            .get_mut(id.0 as usize)
            .expect("set_function id must address a slot pre-reserved by push_function") = hf;
        self.forget_body_stamps();
    }

    /// Add a type definition and return its [`TypeId`], minted here and nowhere
    /// else.
    pub fn push_type(&mut self, def: HirTypeDef) -> TypeId {
        let id = TypeId::new(table_id(self.types.len()));
        self.types.push((id, def));
        id
    }

    /// Reserve a slot for a declaration of `kind`, to be filled by
    /// [`Self::set_type`] when pass 3 reaches it. The one door for a
    /// reservation, so "is this slot still a reservation" has one writer and
    /// cannot drift from the slot's contents.
    pub fn reserve_type(&mut self, kind: DeclaredKind, name: &str, span: Span) -> TypeId {
        let id = self.push_type(HirTypeDef::reserved(kind, name, span));
        self.reserved_types.insert(id);
        id
    }

    /// The definition at `id`, or `None` while the slot is still the reservation
    /// pass 1 made.
    ///
    /// **Read this, not `types[id]`, for anything that inspects a definition's
    /// contents** — fields, variants, methods, base or implemented traits. A
    /// reservation has none yet and every predicate folding over them answers the
    /// permissive way on an empty collection; the `None` is the caller's cue to
    /// answer conservatively. A *kind* question needs no such care, because a
    /// reservation carries its kind.
    pub fn resolved_def(&self, id: TypeId) -> Option<&HirTypeDef> {
        if self.reserved_types.contains(&id) {
            return None;
        }
        self.types.get(id.0 as usize).map(|(_, def)| def)
    }

    /// Install a reserved class's or exception's inheritance clause ahead of the
    /// rest of its definition.
    ///
    /// The subtype relation (`class_declares_trait`, the base chain) reads `base` and
    /// `traits` off the type table while bodies are still being lowered, so a
    /// declaration lowered above the class would otherwise see a class that
    /// declares nothing and refuse a valid coercion. Only those two fields are
    /// written; the slot stays a reservation until [`Self::set_type`]. A slot that
    /// is not a reserved class or exception is left untouched, and the answer
    /// says so: a clause that lands nowhere leaves the subtype relation short.
    #[must_use]
    pub fn set_reserved_inheritance(
        &mut self,
        id: TypeId,
        base: Option<TypeId>,
        traits: Vec<TypeId>,
    ) -> ClauseInstalled {
        if !self.reserved_types.contains(&id) {
            return ClauseInstalled::No;
        }

        match self.types.get_mut(id.0 as usize).map(|(_, def)| def) {
            Some(
                HirTypeDef::Class {
                    base: slot_base,
                    traits: slot_traits,
                    ..
                }
                | HirTypeDef::Exception {
                    base: slot_base,
                    traits: slot_traits,
                    ..
                },
            ) => {
                *slot_base = base;
                *slot_traits = traits;
                ClauseInstalled::Yes
            }

            Some(
                HirTypeDef::Struct { .. }
                | HirTypeDef::Trait { .. }
                | HirTypeDef::Enum { .. }
                | HirTypeDef::Alias { .. },
            )
            | None => ClauseInstalled::No,
        }
    }

    /// Overwrite the type definition at `id`, preserving the id — the type
    /// counterpart of [`Self::set_function`]. This is what ends a reservation:
    /// afterwards [`Self::resolved_def`] hands the definition out.
    pub fn set_type(&mut self, id: TypeId, def: HirTypeDef) {
        *self
            .types
            .get_mut(id.0 as usize)
            .expect("set_type id must address a slot pre-reserved by push_type") = (id, def);
        self.reserved_types.remove(&id);
    }

    /// Alias of [`Self::push_type`] under the `add_*` spelling of the
    /// invariant-maintaining mutators.
    pub fn add_type(&mut self, def: HirTypeDef) -> TypeId {
        self.push_type(def)
    }

    /// In-place mutator for a registered type definition: stdlib class synthesis
    /// allocates a class `TypeId` before knowing its method list, then patches
    /// the methods in. `None` for an out-of-range id, so the caller can
    /// diagnose rather than panic.
    pub fn types_def_mut(&mut self, id: TypeId) -> Option<&mut HirTypeDef> {
        self.types.get_mut(id.0 as usize).map(|(_, d)| d)
    }

    /// Add a lambda body and return its [`LambdaId`].
    pub fn push_lambda(&mut self, mut l: HirLambda) -> LambdaId {
        let id = LambdaId::new(table_id(self.lambdas.len()));
        l.id = id;
        self.lambdas.push(l);
        id
    }

    /// Add a top-level global and return its [`GlobalId`]; the incoming `g.id`
    /// is overwritten.
    pub fn push_global(&mut self, mut g: HirGlobal) -> GlobalId {
        let id = GlobalId::new(table_id(self.globals.len()));
        g.id = id;
        self.globals.push(g);
        id
    }

    /// Intern a string literal and return its [`StringId`]; the same bytes
    /// yield the same id.
    pub fn intern_string(&mut self, s: String) -> StringId {
        if let Some(&id) = self.string_index.get(&s) {
            return id;
        }

        let id = StringId::new(table_id(self.strings.len()));
        self.string_index.insert(s.clone(), id);
        self.strings.push(s);
        id
    }
}

/// Whether [`HirProgram::set_reserved_inheritance`] wrote the clause onto its
/// slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClauseInstalled {
    /// The slot was a reserved class or exception and now carries the clause.
    Yes,
    /// The slot was not a reservation of a class or an exception.
    No,
}
