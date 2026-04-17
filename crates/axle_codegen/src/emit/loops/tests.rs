//! Integration tests for loop codegen.

#[cfg(test)]
mod tests {
    use crate::codegen::Codegen;
    use inkwell::context::Context;

    #[test]
    fn test_break_outside_loop_errors() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");
        let result = codegen.codegen_break();
        assert!(result.is_err());
    }

    #[test]
    fn test_continue_outside_loop_errors() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");
        let result = codegen.codegen_continue();
        assert!(result.is_err());
    }
}
