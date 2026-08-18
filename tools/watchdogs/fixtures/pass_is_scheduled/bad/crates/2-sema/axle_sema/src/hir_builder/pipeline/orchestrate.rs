//! A twelfth hand-placed pass — the thing the gate exists to catch, in both
//! shapes a pass reaches a driver.
//!
//! `transforms::brand_new_idiom::run` is invoked as a statement, and
//! `transforms::brand_new_wrapped::run` is handed to the observation wrapper
//! `pass_watch::run_step` as a function value. Wrapping a pass makes it visible
//! to the decision journal; it must not make it invisible here. Both must be
//! rejected.

impl SemaPipeline<'_> {
    fn run_on_clean_program(&mut self) {
        // A listed exception: allowed, and not what this fixture is about.
        transforms::materialize_temps::run(&mut self.ctx.program);
        // Must run before the checks. Nothing enforces that.
        transforms::brand_new_idiom::run(&mut self.ctx.program);
        // Observed by the journal, and still declaring nothing about its position.
        analysis::pass_watch::run_step(
            &mut self.ctx.program,
            "brand-new-wrapped",
            prof,
            transforms::brand_new_wrapped::run,
        );
        transforms::transforms_schedule::run_pre_check(&mut self.ctx.program);
    }
}
