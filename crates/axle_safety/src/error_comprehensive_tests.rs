//! Comprehensive tests for all SafetyError types and variants.

#[cfg(test)]
mod tests {
    use crate::error::{AccessType, SafetyError};
    use axle_ast::span::Span;

    // ============ USE-AFTER-FREE ERROR TESTS ============

    #[test]
    fn test_error_use_after_free_message() {
        let err = SafetyError::UseAfterFree {
            variable: "ptr".to_string(),
            use_span: Span::new(10, 15),
            free_span: Some(Span::new(5, 10)),
        };

        let msg = err.message();
        assert!(msg.contains("ptr"));
        assert!(msg.contains("after free"));
    }

    #[test]
    fn test_error_use_after_free_hint() {
        let err = SafetyError::UseAfterFree {
            variable: "ptr".to_string(),
            use_span: Span::new(10, 15),
            free_span: Some(Span::new(5, 10)),
        };

        let hint = err.hint().unwrap();
        assert!(hint.contains("free"));
        assert!(hint.contains("ptr"));
    }

    #[test]
    fn test_error_use_after_free_span() {
        let err = SafetyError::UseAfterFree {
            variable: "ptr".to_string(),
            use_span: Span::new(10, 15),
            free_span: Some(Span::new(5, 10)),
        };

        let span = err.span();
        assert_eq!(span, Span::new(10, 15)); // Should be use_span, not free_span
    }

    // ============ CONDITIONAL USE-AFTER-FREE ERROR TESTS ============

    #[test]
    fn test_error_conditional_use_after_free_message() {
        let err = SafetyError::ConditionalUseAfterFree {
            variable: "buffer".to_string(),
            use_span: Span::new(20, 25),
            free_span: Span::new(15, 20),
        };

        let msg = err.message();
        assert!(msg.contains("buffer"));
        assert!(msg.contains("may have been freed"));
    }

    #[test]
    fn test_error_conditional_use_after_free_hint() {
        let err = SafetyError::ConditionalUseAfterFree {
            variable: "buffer".to_string(),
            use_span: Span::new(20, 25),
            free_span: Span::new(15, 20),
        };

        let hint = err.hint().unwrap();
        assert!(hint.contains("buffer"));
        assert!(hint.contains("freed"));
    }

    // ============ DOUBLE-FREE ERROR TESTS ============

    #[test]
    fn test_error_double_free_message() {
        let err = SafetyError::DoubleFree {
            variable: "data".to_string(),
            first_free_span: Span::new(5, 10),
            second_free_span: Span::new(15, 20),
        };

        let msg = err.message();
        assert!(msg.contains("data"));
        assert!(msg.contains("freed twice"));
    }

    #[test]
    fn test_error_double_free_hint() {
        let err = SafetyError::DoubleFree {
            variable: "data".to_string(),
            first_free_span: Span::new(5, 10),
            second_free_span: Span::new(15, 20),
        };

        let hint = err.hint().unwrap();
        assert!(hint.contains("free"));
        assert!(hint.contains("Remove"));
    }

    #[test]
    fn test_error_double_free_span_is_second_free() {
        let err = SafetyError::DoubleFree {
            variable: "data".to_string(),
            first_free_span: Span::new(5, 10),
            second_free_span: Span::new(15, 20),
        };

        let span = err.span();
        assert_eq!(span, Span::new(15, 20)); // Should be second_free_span
    }

    // ============ CONDITIONAL DOUBLE-FREE ERROR TESTS ============

    #[test]
    fn test_error_conditional_double_free_message() {
        let err = SafetyError::ConditionalDoubleFree {
            variable: "node".to_string(),
            first_free_span: Span::new(5, 10),
            second_free_span: Span::new(15, 20),
        };

        let msg = err.message();
        assert!(msg.contains("node"));
        assert!(msg.contains("may be freed twice"));
    }

    #[test]
    fn test_error_conditional_double_free_hint() {
        let err = SafetyError::ConditionalDoubleFree {
            variable: "node".to_string(),
            first_free_span: Span::new(5, 10),
            second_free_span: Span::new(15, 20),
        };

        let hint = err.hint().unwrap();
        assert!(hint.contains("freed only once"));
    }

    // ============ NULL DEREFERENCE ERROR TESTS ============

    #[test]
    fn test_error_null_dereference_message() {
        let err = SafetyError::NullDereference {
            variable: "obj".to_string(),
            span: Span::new(30, 35),
        };

        let msg = err.message();
        assert!(msg.contains("obj"));
        assert!(msg.contains("Null dereference"));
    }

    #[test]
    fn test_error_null_dereference_hint() {
        let err = SafetyError::NullDereference {
            variable: "obj".to_string(),
            span: Span::new(30, 35),
        };

        let hint = err.hint().unwrap();
        assert!(hint.contains("null"));
        assert!(hint.contains("obj"));
    }

    #[test]
    fn test_error_null_dereference_span() {
        let err = SafetyError::NullDereference {
            variable: "obj".to_string(),
            span: Span::new(30, 35),
        };

        let span = err.span();
        assert_eq!(span, Span::new(30, 35));
    }

    // ============ CONDITIONAL NULL DEREFERENCE ERROR TESTS ============

    #[test]
    fn test_error_conditional_null_dereference_message() {
        let err = SafetyError::ConditionalNullDereference {
            variable: "ref".to_string(),
            span: Span::new(40, 45),
        };

        let msg = err.message();
        assert!(msg.contains("ref"));
        assert!(msg.contains("may be null"));
    }

    #[test]
    fn test_error_conditional_null_dereference_hint() {
        let err = SafetyError::ConditionalNullDereference {
            variable: "ref".to_string(),
            span: Span::new(40, 45),
        };

        let hint = err.hint().unwrap();
        assert!(hint.contains("null check"));
    }

    // ============ OUT OF BOUNDS ERROR TESTS ============

    #[test]
    fn test_error_out_of_bounds_message() {
        let err = SafetyError::OutOfBounds {
            index: 15,
            size: 10,
            span: Span::new(50, 55),
        };

        let msg = err.message();
        assert!(msg.contains("15"));
        assert!(msg.contains("10"));
        assert!(msg.contains("out of bounds"));
    }

    #[test]
    fn test_error_out_of_bounds_negative_index() {
        let err = SafetyError::OutOfBounds {
            index: -5,
            size: 10,
            span: Span::new(50, 55),
        };

        let msg = err.message();
        assert!(msg.contains("-5"));
    }

    #[test]
    fn test_error_out_of_bounds_hint() {
        let err = SafetyError::OutOfBounds {
            index: 10,
            size: 5,
            span: Span::new(50, 55),
        };

        let hint = err.hint().unwrap();
        assert!(hint.contains("bounds"));
    }

    // ============ NEGATIVE INDEX ERROR TESTS ============

    #[test]
    fn test_error_negative_index_message() {
        let err = SafetyError::NegativeIndex {
            index: -1,
            span: Span::new(60, 65),
        };

        let msg = err.message();
        assert!(msg.contains("-1"));
        assert!(msg.contains("Negative"));
    }

    #[test]
    fn test_error_negative_index_hint() {
        let err = SafetyError::NegativeIndex {
            index: -10,
            span: Span::new(60, 65),
        };

        let hint = err.hint().unwrap();
        assert!(hint.contains("non-negative"));
    }

    #[test]
    fn test_error_negative_index_span() {
        let err = SafetyError::NegativeIndex {
            index: -5,
            span: Span::new(60, 65),
        };

        let span = err.span();
        assert_eq!(span, Span::new(60, 65));
    }

    // ============ DATA RACE ERROR TESTS ============

    #[test]
    fn test_error_data_race_write_message() {
        let err = SafetyError::DataRace {
            variable: "counter".to_string(),
            span: Span::new(70, 75),
            access_type: AccessType::Write,
        };

        let msg = err.message();
        assert!(msg.contains("counter"));
        assert!(msg.contains("writing"));
        assert!(msg.contains("lock"));
    }

    #[test]
    fn test_error_data_race_read_message() {
        let err = SafetyError::DataRace {
            variable: "counter".to_string(),
            span: Span::new(70, 75),
            access_type: AccessType::Read,
        };

        let msg = err.message();
        assert!(msg.contains("counter"));
        assert!(msg.contains("reading"));
    }

    #[test]
    fn test_error_data_race_hint() {
        let err = SafetyError::DataRace {
            variable: "shared_var".to_string(),
            span: Span::new(70, 75),
            access_type: AccessType::Write,
        };

        let hint = err.hint().unwrap();
        assert!(hint.contains("synchronized"));
        assert!(hint.contains("shared_var"));
    }

    #[test]
    fn test_error_data_race_span() {
        let err = SafetyError::DataRace {
            variable: "x".to_string(),
            span: Span::new(70, 75),
            access_type: AccessType::Write,
        };

        let span = err.span();
        assert_eq!(span, Span::new(70, 75));
    }

    // ============ INVALID MEMORY MODEL ERROR TESTS ============

    #[test]
    fn test_error_invalid_memory_model_message() {
        let err = SafetyError::InvalidMemoryModel {
            message: "Pointer arithmetic not allowed in safe code".to_string(),
            span: Span::new(80, 85),
        };

        let msg = err.message();
        assert!(msg.contains("Pointer arithmetic"));
    }

    #[test]
    fn test_error_invalid_memory_model_no_hint() {
        let err = SafetyError::InvalidMemoryModel {
            message: "Custom error".to_string(),
            span: Span::new(80, 85),
        };

        let hint = err.hint();
        assert!(hint.is_none());
    }

    #[test]
    fn test_error_invalid_memory_model_span() {
        let err = SafetyError::InvalidMemoryModel {
            message: "Test".to_string(),
            span: Span::new(80, 85),
        };

        let span = err.span();
        assert_eq!(span, Span::new(80, 85));
    }

    // ============ ACCESS TYPE TESTS ============

    #[test]
    fn test_access_type_read_display() {
        assert_eq!(AccessType::Read.to_string(), "reading");
    }

    #[test]
    fn test_access_type_write_display() {
        assert_eq!(AccessType::Write.to_string(), "writing");
    }

    #[test]
    fn test_access_type_equality() {
        assert_eq!(AccessType::Read, AccessType::Read);
        assert_eq!(AccessType::Write, AccessType::Write);
        assert_ne!(AccessType::Read, AccessType::Write);
    }

    #[test]
    fn test_access_type_copy_semantics() {
        let read = AccessType::Read;
        let read_copy = read;
        assert_eq!(read, read_copy);
    }

    // ============ ERROR CLONING TESTS ============

    #[test]
    fn test_error_clone_use_after_free() {
        let err1 = SafetyError::UseAfterFree {
            variable: "p".to_string(),
            use_span: Span::new(10, 15),
            free_span: Some(Span::new(5, 10)),
        };

        let err2 = err1.clone();
        assert_eq!(err1.message(), err2.message());
        assert_eq!(err1.span(), err2.span());
    }

    #[test]
    fn test_error_clone_data_race() {
        let err1 = SafetyError::DataRace {
            variable: "x".to_string(),
            span: Span::new(70, 75),
            access_type: AccessType::Write,
        };

        let err2 = err1.clone();
        assert_eq!(err1.message(), err2.message());
    }

    // ============ ERROR DEBUGGING TESTS ============

    #[test]
    fn test_error_debug_format() {
        let err = SafetyError::NullDereference {
            variable: "obj".to_string(),
            span: Span::new(30, 35),
        };

        let debug_str = format!("{:?}", err);
        assert!(debug_str.contains("NullDereference"));
        assert!(debug_str.contains("obj"));
    }

    #[test]
    fn test_error_multiple_types_different_messages() {
        let uaf = SafetyError::UseAfterFree {
            variable: "p".to_string(),
            use_span: Span::new(10, 15),
            free_span: None,
        };

        let df = SafetyError::DoubleFree {
            variable: "p".to_string(),
            first_free_span: Span::new(5, 10),
            second_free_span: Span::new(15, 20),
        };

        let null_deref = SafetyError::NullDereference {
            variable: "p".to_string(),
            span: Span::new(20, 25),
        };

        // All should have different messages
        let uaf_msg = uaf.message();
        let df_msg = df.message();
        let nd_msg = null_deref.message();

        assert_ne!(uaf_msg, df_msg);
        assert_ne!(uaf_msg, nd_msg);
        assert_ne!(df_msg, nd_msg);
    }

    // ============ EDGE CASES ============

    #[test]
    fn test_error_with_empty_variable_name() {
        let err = SafetyError::UseAfterFree {
            variable: "".to_string(),
            use_span: Span::new(10, 15),
            free_span: None,
        };

        // Should still work
        let msg = err.message();
        assert!(!msg.is_empty());
    }

    #[test]
    fn test_error_with_long_variable_name() {
        let long_name = "very_long_variable_name_with_lots_of_underscores_and_stuff";
        let err = SafetyError::UseAfterFree {
            variable: long_name.to_string(),
            use_span: Span::new(10, 15),
            free_span: None,
        };

        let msg = err.message();
        assert!(msg.contains(long_name));
    }

    #[test]
    fn test_error_with_special_characters_in_message() {
        let err = SafetyError::InvalidMemoryModel {
            message: "Cannot use pointer->field in safe mode!".to_string(),
            span: Span::new(80, 85),
        };

        let msg = err.message();
        assert!(msg.contains("->"));
        assert!(msg.contains("!"));
    }

    #[test]
    fn test_error_with_zero_span() {
        let err = SafetyError::NullDereference {
            variable: "x".to_string(),
            span: Span::new(0, 0),
        };

        let span = err.span();
        assert_eq!(span.start, 0);
        assert_eq!(span.end, 0);
    }

    #[test]
    fn test_error_with_large_span() {
        let err = SafetyError::OutOfBounds {
            index: 100,
            size: 10,
            span: Span::new(1000000, 2000000),
        };

        let span = err.span();
        assert_eq!(span.start, 1000000);
        assert_eq!(span.end, 2000000);
    }
}
