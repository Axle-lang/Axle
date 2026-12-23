//! The accepting twin: a driver that only runs tables plus the listed
//! exceptions.

impl SemaPipeline<'_> {
    fn run_on_clean_program(&mut self) {
        transforms::machine_lowering::run(&mut self.ctx.program);
        transforms::string_array_release::run(&mut self.ctx.program);
        transforms::reach::drop_unemittable(&mut self.ctx.program);
        // Running a table is the mechanism, not a bypass of it.
        transforms::transforms_schedule::run_pre_check(&mut self.ctx.program);
        analyses::run_all(&mut self.ctx.program);
    }
}
