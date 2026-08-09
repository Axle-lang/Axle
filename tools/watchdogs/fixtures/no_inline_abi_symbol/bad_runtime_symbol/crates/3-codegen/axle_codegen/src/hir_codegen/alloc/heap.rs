//! Fixture: the originally-covered shape — a runtime FFI symbol spelled at
//! the declaration site instead of imported from the table. A rename in the
//! runtime no longer flows through codegen. Must stay rejected.

fn declare_alloc(cg: &mut ProgramCodegen) {
    let f = cg.mcg.module.add_function("__axle_arena_allocate", ty, None);
}
