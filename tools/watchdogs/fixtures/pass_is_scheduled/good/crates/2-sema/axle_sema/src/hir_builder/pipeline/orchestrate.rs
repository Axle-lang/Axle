//! The accepting twin: a driver that only runs tables plus the listed
//! exceptions.

impl SemaPipeline<'_> {
    fn run_on_clean_program(&mut self) {
        transforms::materialize_temps::run(&mut self.ctx.program);
        analysis::ffi_string_ownership::compute(&mut self.ctx.program);
        // Running a table is the mechanism, not a bypass of it.
        transforms::transforms_schedule::run_pre_check(&mut self.ctx.program);
        analysis::run_all(&mut self.ctx.program);
    }
}
