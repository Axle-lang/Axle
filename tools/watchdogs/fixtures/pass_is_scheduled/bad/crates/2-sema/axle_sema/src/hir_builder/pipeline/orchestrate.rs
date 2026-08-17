//! A twelfth hand-placed pass — the thing the gate exists to catch.
//!
//! `transforms::brand_new_idiom::run` is invoked as a statement in the driver,
//! so its position is checked by nothing and its ordering constraint lives only
//! in the comment above it. It must be rejected.

impl SemaPipeline<'_> {
    fn run_on_clean_program(&mut self) {
        // A listed exception: allowed, and not what this fixture is about.
        transforms::materialize_temps::run(&mut self.ctx.program);
        // Must run before the checks. Nothing enforces that.
        transforms::brand_new_idiom::run(&mut self.ctx.program);
        transforms::transforms_schedule::run_pre_check(&mut self.ctx.program);
    }
}
