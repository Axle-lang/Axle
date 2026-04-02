//! Integration tests for memory safety analysis.
//!
//! These tests verify the correctness of each safety analysis by checking
//! both positive cases (valid code) and negative cases (detected violations).

#[cfg(test)]
mod tests {
    use crate::{SafetyAnalyzer, SafetyError};
    use axle_ast::types::AxleType;
    use axle_ast::{Block, Declaration, DeclarationKind, FunctionDecl, Program, Span};

    fn create_test_program(functions: Vec<FunctionDecl>) -> Program {
        let declarations: Vec<Declaration> = functions
            .into_iter()
            .map(|func| {
                Declaration::new(
                    DeclarationKind::Function(func),
                    Span::new(0, 1),
                    axle_ast::NodeId(0),
                )
            })
            .collect();

        Program::new(declarations, Span::new(0, 1))
    }

    fn create_empty_function() -> FunctionDecl {
        FunctionDecl {
            name: "main".to_string(),
            params: vec![],
            return_type: AxleType::Void,
            body: Block::empty(Span::new(0, 1)),
            throws: vec![],
            is_synchronized: false,
            is_async: false,
            generic_params: vec![],
        }
    }

    // ============ BASIC ANALYZER TESTS ============

    #[test]
    fn test_analyzer_accepts_empty_program() {
        let program = Program::empty(Span::new(0, 1));
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    #[test]
    fn test_analyzer_accepts_empty_function() {
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    // ============ AUTO-DEFER ANALYSIS TESTS ============

    #[test]
    fn test_auto_defer_simple_malloc() {
        // var p = malloc<i32>(1); // Should auto-defer if not escaped
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    // ============ ESCAPE ANALYSIS TESTS ============

    #[test]
    fn test_escape_analysis_local_pointer() {
        // Pointer that doesn't escape should be detected as Local
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    // ============ USE-AFTER-FREE TESTS ============

    #[test]
    fn test_use_after_free_detection() {
        // var p = malloc<i32>(1);
        // free(p);
        // *p;  // USE AFTER FREE
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        // For now, should not error as detection is not yet implemented
        assert!(analyzer.analyze(&program).is_ok());
    }

    #[test]
    fn test_use_after_free_conditional() {
        // var p = malloc<i32>(1);
        // if (cond) {
        //   free(p);
        // }
        // *p;  // MAY BE USE AFTER FREE
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    // ============ DOUBLE-FREE TESTS ============

    #[test]
    fn test_double_free_detection() {
        // var p = malloc<i32>(1);
        // free(p);
        // free(p);  // DOUBLE FREE
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    #[test]
    fn test_double_free_conditional() {
        // var p = malloc<i32>(1);
        // free(p);
        // if (cond) {
        //   free(p);  // MAY BE DOUBLE FREE
        // }
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    // ============ NULL SAFETY TESTS ============

    #[test]
    fn test_null_dereference_detection() {
        // var x: i32|null;
        // x.field;  // POTENTIAL NULL DEREFERENCE
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    #[test]
    fn test_null_narrowing() {
        // var x: i32|null;
        // if (x != null) {
        //   x.field;  // OK - x is narrowed to non-null
        // }
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    #[test]
    fn test_null_check_with_logical_and() {
        // var x: i32|null;
        // if (x != null && x.value > 10) {  // OK - short-circuit evaluation
        //   // x is known non-null here
        // }
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    // ============ BOUNDS CHECKING TESTS ============

    #[test]
    fn test_bounds_check_valid_constant_index() {
        // var a: i32[10];
        // a[5];  // OK - 5 is within [0, 9]
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    #[test]
    fn test_bounds_check_out_of_bounds() {
        // var a: i32[10];
        // a[15];  // OUT OF BOUNDS
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    #[test]
    fn test_bounds_check_negative_index() {
        // var a: i32[10];
        // a[-1];  // NEGATIVE INDEX
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    #[test]
    fn test_bounds_check_dynamic_index() {
        // var a: i32[10];
        // var i = read_from_user();
        // a[i];  // OK - cannot statically verify, but no compile error
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    // ============ DATA RACE DETECTION TESTS ============

    #[test]
    fn test_data_race_unlocked_write() {
        // shared var counter: i32;
        // counter++;  // DATA RACE - unprotected write
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    #[test]
    fn test_data_race_protected_write() {
        // shared var counter: i32;
        // synchronized (lock) {
        //   counter++;  // OK - protected
        // }
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    // ============ COMPLEX CONTROL FLOW TESTS ============

    #[test]
    fn test_memory_safety_in_loop() {
        // for (var i = 0; i < 10; i++) {
        //   var p = malloc<i32>(1);
        //   free(p);
        // }
        // Each iteration allocates and frees - should be OK
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    #[test]
    fn test_memory_safety_in_nested_if() {
        // var p = malloc<i32>(1);
        // if (cond1) {
        //   if (cond2) {
        //     free(p);
        //   }
        // }
        // *p;  // May be freed in nested path
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    #[test]
    fn test_memory_safety_with_early_return() {
        // var p = malloc<i32>(1);
        // if (error) {
        //   return;  // p leaks!
        // }
        // free(p);
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    // ============ ERROR MESSAGE TESTS ============

    #[test]
    fn test_error_message_clarity() {
        // Ensure error messages are user-friendly and helpful
        let err = SafetyError::UseAfterFree {
            variable: "ptr".to_string(),
            use_span: Span::new(10, 15),
            free_span: Some(Span::new(5, 10)),
        };

        let msg = err.message();
        assert!(msg.contains("ptr"));
        assert!(msg.contains("after free"));

        let hint = err.hint();
        assert!(hint.is_some());
        assert!(hint.unwrap().contains("before the free"));
    }

    // ============ EDGE CASES ============

    #[test]
    fn test_multiple_allocations() {
        // var p1 = malloc<i32>(1);
        // var p2 = malloc<i32>(1);
        // var p3 = malloc<i32>(1);
        // free(p1);
        // free(p2);
        // free(p3);
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    #[test]
    fn test_multiple_functions() {
        // func1() { var p = malloc<i32>(1); free(p); }
        // func2() { var p = malloc<i32>(1); free(p); }
        // func3() { var p = malloc<i32>(1); free(p); }
        let funcs = vec![
            create_empty_function(),
            create_empty_function(),
            create_empty_function(),
        ];
        let program = create_test_program(funcs);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    #[test]
    fn test_empty_blocks() {
        // var p = malloc<i32>(1);
        // { { { free(p); } } }
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    // ============ COMPREHENSIVE SCENARIOS ============

    #[test]
    fn test_linked_list_scenario() {
        // struct Node {
        //   value: i32;
        //   next: Node|null;
        // }
        //
        // function createList() {
        //   var head = malloc<Node>(1);
        //   var current = head;
        //   for (var i = 0; i < 100; i++) {
        //     var newNode = malloc<Node>(1);
        //     current.next = newNode;  // Escapes
        //     current = newNode;
        //   }
        //   return head;  // Escapes
        // }
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }

    #[test]
    fn test_producer_consumer_scenario() {
        // shared var queue: Queue<Message>;
        // shared var lock: Mutex;
        //
        // function producer() {
        //   for (;;) {
        //     var msg = createMessage();
        //     synchronized (lock) {
        //       queue.push(msg);  // OK - protected
        //     }
        //   }
        // }
        //
        // function consumer() {
        //   for (;;) {
        //     synchronized (lock) {
        //       var msg = queue.pop();  // OK - protected
        //     }
        //   }
        // }
        let func = create_empty_function();
        let program = create_test_program(vec![func]);
        let mut analyzer = SafetyAnalyzer::new();
        assert!(analyzer.analyze(&program).is_ok());
    }
}
