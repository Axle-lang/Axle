//! One more hand-placed pass — the thing the gate exists to catch, in each
//! shape a pass reaches a driver.
//!
//! `transforms::brand_new_idiom::run` is invoked as a statement,
//! `transforms::brand_new_wrapped::run` is handed on as a function value,
//! `analyses::dispatch::brand_new_stamp::run` is named through its folder, and
//! `hir_passes::brand_new_v2::run` is named from the family and not its alias. A
//! wrapper, a longer path or another root must not make a pass invisible here.
//! All four must be rejected.

impl SemaPipeline<'_> {
    fn run_on_clean_program(&mut self) {
        // A listed exception: allowed, and not what this fixture is about.
        transforms::machine_lowering::run(&mut self.ctx.program);
        // Must run before the checks. Nothing enforces that.
        transforms::brand_new_idiom::run(&mut self.ctx.program);
        // Handed to a helper, and still declaring nothing about its position.
        observed(
            &mut self.ctx.program,
            "brand-new-wrapped",
            prof,
            transforms::brand_new_wrapped::run,
        );
        // Named through the folder it lives in.
        analyses::dispatch::brand_new_stamp::run(&mut self.ctx.program);
        // Named from the family module, with a digit in its name.
        hir_passes::brand_new_v2::run(&mut self.ctx.program);
        transforms::transforms_schedule::run_pre_check(&mut self.ctx.program);
    }
}
