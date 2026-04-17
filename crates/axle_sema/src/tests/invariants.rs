//! Structural invariants on the typed program.
//!
//! Exercises the Phase A invariant — after analyze(), every Expression
//! has `resolved_type` populated — and guards against span-collision
//! bugs (BUG-S1): two expressions sharing `span.start` must carry
//! distinct resolved_type values.

use super::analyze_code;

    // ============ RESOLVED_TYPE INVARIANT TESTS (BUG-S1 regression) ============
    //
    // These tests exercise the Phase A invariant: after analyze(), every
    // Expression has `resolved_type` populated. They also protect against
    // the span-collision class of bugs (BUG-S1): two expressions sharing
    // `span.start` (e.g. a Binary and its left operand) must carry distinct
    // resolved_type values because the annotation lives on the AST node itself.

    /// Recursively find the first expression in the program matching a predicate.
    fn find_expr<'a, F>(
        program: &'a axle_ast::Program,
        pred: &F,
    ) -> Option<&'a axle_ast::Expression>
    where
        F: Fn(&axle_ast::Expression) -> bool,
    {
        for decl in &program.declarations {
            if let axle_ast::DeclarationKind::Function(func) = &decl.kind {
                if let Some(e) = find_in_block(&func.body, pred) {
                    return Some(e);
                }
            }
        }
        None
    }

    fn find_in_block<'a, F>(
        block: &'a axle_ast::Block,
        pred: &F,
    ) -> Option<&'a axle_ast::Expression>
    where
        F: Fn(&axle_ast::Expression) -> bool,
    {
        for stmt in &block.statements {
            if let Some(e) = find_in_stmt(stmt, pred) {
                return Some(e);
            }
        }
        None
    }

    fn find_in_stmt<'a, F>(
        stmt: &'a axle_ast::Statement,
        pred: &F,
    ) -> Option<&'a axle_ast::Expression>
    where
        F: Fn(&axle_ast::Expression) -> bool,
    {
        use axle_ast::StatementKind;
        match &stmt.kind {
            StatementKind::VariableDecl(v) => {
                v.initializer.as_ref().and_then(|e| find_in_expr(e, pred))
            }
            StatementKind::Expression(e) => find_in_expr(e, pred),
            StatementKind::Return(Some(e)) => find_in_expr(e, pred),
            StatementKind::Block(b) => find_in_block(b, pred),
            StatementKind::If { condition, then_block, else_block, else_if } => {
                find_in_expr(condition, pred)
                    .or_else(|| find_in_block(then_block, pred))
                    .or_else(|| {
                        else_block.as_ref().and_then(|b| find_in_block(b, pred))
                    })
                    .or_else(|| {
                        else_if.as_ref().and_then(|s| find_in_stmt(s, pred))
                    })
            }
            _ => None,
        }
    }

    fn find_in_expr<'a, F>(
        expr: &'a axle_ast::Expression,
        pred: &F,
    ) -> Option<&'a axle_ast::Expression>
    where
        F: Fn(&axle_ast::Expression) -> bool,
    {
        if pred(expr) {
            return Some(expr);
        }
        use axle_ast::ExpressionKind;
        match &expr.kind {
            ExpressionKind::Binary { left, right, .. } => {
                find_in_expr(left, pred).or_else(|| find_in_expr(right, pred))
            }
            ExpressionKind::Unary { operand, .. } => find_in_expr(operand, pred),
            ExpressionKind::FieldAccess { object, .. } => find_in_expr(object, pred),
            ExpressionKind::IndexAccess { object, index } => {
                find_in_expr(object, pred).or_else(|| find_in_expr(index, pred))
            }
            ExpressionKind::FunctionCall { callee, args, .. } => {
                find_in_expr(callee, pred).or_else(|| {
                    args.iter().find_map(|a| find_in_expr(a, pred))
                })
            }
            _ => None,
        }
    }

    #[test]
    fn test_resolved_type_populated_on_literals() {
        let tp = analyze_code("fn main() : void { let x : i32 = 42; }").unwrap();
        let lit = find_expr(&tp.program, &|e| {
            matches!(e.kind, axle_ast::ExpressionKind::IntLiteral(_))
        })
        .expect("int literal not found");
        assert_eq!(lit.resolved_type, Some(axle_ast::AxleType::I32));
    }

    #[test]
    fn test_resolved_type_populated_on_binary() {
        let tp = analyze_code("fn main() : void { let x : i32 = 1 + 2; }").unwrap();
        let bin = find_expr(&tp.program, &|e| {
            matches!(e.kind, axle_ast::ExpressionKind::Binary { .. })
        })
        .expect("binary expression not found");
        assert_eq!(bin.resolved_type, Some(axle_ast::AxleType::I32));
    }

    /// BUG-S1 regression: a Binary and its left operand share `span.start`
    /// (the binary's span starts at the first byte of its left operand).
    /// With the legacy type_map (keyed on span.start), the binary's type
    /// could silently overwrite the operand's type — or vice versa.
    /// Now that every expression carries its own `resolved_type`, no such
    /// collision is possible.
    #[test]
    fn test_no_type_collision_on_same_span_start() {
        let tp = analyze_code(
            "fn main() : void { let x : i32 = 1 + 2; let y : string = \"a\" + \"b\"; }"
        )
        .unwrap();

        // Collect all binary expressions by walking the program.
        let mut binaries: Vec<&axle_ast::Expression> = Vec::new();
        for decl in &tp.program.declarations {
            if let axle_ast::DeclarationKind::Function(f) = &decl.kind {
                for stmt in &f.body.statements {
                    if let axle_ast::StatementKind::VariableDecl(v) = &stmt.kind {
                        if let Some(init) = &v.initializer {
                            binaries.push(init);
                        }
                    }
                }
            }
        }
        assert_eq!(binaries.len(), 2, "expected two variable initializers");

        // The i32 binary carries I32, the string binary carries String.
        let i32_bin = &binaries[0];
        let str_bin = &binaries[1];
        assert_eq!(i32_bin.resolved_type, Some(axle_ast::AxleType::I32));
        assert_eq!(str_bin.resolved_type, Some(axle_ast::AxleType::String));

        // And their left operands carry their own primitive types,
        // distinct from the enclosing binary.
        if let axle_ast::ExpressionKind::Binary { left, .. } = &i32_bin.kind {
            assert_eq!(left.resolved_type, Some(axle_ast::AxleType::I32));
        } else {
            panic!("expected Binary for i32 init");
        }
        if let axle_ast::ExpressionKind::Binary { left, .. } = &str_bin.kind {
            assert_eq!(left.resolved_type, Some(axle_ast::AxleType::String));
        } else {
            panic!("expected Binary for string init");
        }
    }

    #[test]
    fn test_call_graph_populated_for_function_call() {
        let tp = analyze_code(
            "fn greet(name : string) : void { println(name); } \
             fn main() : void { greet(\"world\"); }"
        ).unwrap();

        // Find the greet() call NodeId by walking the AST.
        let call = find_expr(&tp.program, &|e| {
            matches!(&e.kind, axle_ast::ExpressionKind::FunctionCall { callee, .. }
                if matches!(&callee.kind, axle_ast::ExpressionKind::Identifier(n) if n == "greet"))
        })
        .expect("greet() call not found");

        match tp.call_graph.get(call.id) {
            Some(crate::ir::ResolvedCallTarget::Free { name }) => assert_eq!(name, "greet"),
            other => panic!("expected Free(greet), got {:?}", other),
        }
    }

    /// E1 regression: the outer function's return-type must be restored
    /// after a nested function has been analysed. Before E1, the flat
    /// `current_function_return_type: Option<AxleType>` was overwritten
    /// by the nested function and left `None` for the outer body.
    #[test]
    fn test_nested_function_preserves_outer_return_type() {
        // Outer returns i32, inner returns void; the outer `return 1;` must
        // still validate as i32 even though inner was analysed in between.
        let result = analyze_code(
            "fn outer() : i32 { \
               fn inner() : void { } \
               inner(); \
               return 1; \
             }"
        );
        assert!(result.is_ok(), "expected ok, got {:?}", result);
    }

    /// G2: using an `own<T>` parameter twice must produce a semantic error
    /// (ownership consumed more than once).
    #[test]
    fn test_owned_param_used_twice_rejected() {
        let result = analyze_code(
            "fn take(x : own<i32>) : void { let a : i32 = x; let b : i32 = x; }"
        );
        assert!(result.is_err(), "expected an ownership error, got {:?}", result);
        let errs = result.unwrap_err();
        assert!(
            errs.iter().any(|e| e.message.contains("own<") || e.message.contains("ownership")),
            "expected an ownership-related error in {:?}",
            errs
        );
    }

    /// T9: `mut<T>` parameter never mutated → diagnostic.
    #[test]
    fn test_mut_param_never_mutated_rejected() {
        let result = analyze_code(
            "fn f(x : mut<i32>) : void { let a : i32 = x; }"
        );
        assert!(result.is_err(), "expected mut<> warning, got {:?}", result);
        let errs = result.unwrap_err();
        assert!(
            errs.iter().any(|e| e.message.contains("never mutated")),
            "expected 'never mutated' diagnostic in {:?}",
            errs
        );
    }

    /// T9: `mut<T>` parameter assigned to in the body is accepted.
    #[test]
    fn test_mut_param_mutated_ok() {
        let result = analyze_code(
            "fn f(x : mut<i32>) : void { x = 42; }"
        );
        assert!(result.is_ok(), "expected ok, got {:?}", result);
    }

    /// T5: non-void function with an if/else where only one branch
    /// returns must be rejected (missing return on the other path).
    #[test]
    fn test_if_only_one_branch_returns_rejected() {
        let result = analyze_code(
            "fn f(x : boolean) : i32 { if (x) { return 1; } }"
        );
        assert!(result.is_err(), "expected missing-return error, got {:?}", result);
        let errs = result.unwrap_err();
        assert!(
            errs.iter().any(|e| e.message.contains("missing a return")),
            "expected missing-return diagnostic in {:?}",
            errs
        );
    }

    /// T5: if/else where both branches return is accepted.
    #[test]
    fn test_if_else_both_branches_return_ok() {
        let result = analyze_code(
            "fn f(x : boolean) : i32 { if (x) { return 1; } else { return 2; } }"
        );
        assert!(result.is_ok(), "expected ok, got {:?}", result);
    }

    /// T2: duplicate parameter names raise exactly one diagnostic,
    /// regardless of how many passes the analyzer runs.
    #[test]
    fn test_duplicate_param_names_emit_one_error() {
        let result = analyze_code("fn f(x : i32, x : i32) : void { }");
        assert!(result.is_err());
        let errs = result.unwrap_err();
        let dup_errors: Vec<_> = errs
            .iter()
            .filter(|e| e.message.contains("Duplicate parameter name"))
            .collect();
        assert_eq!(
            dup_errors.len(),
            1,
            "expected exactly one duplicate-param error, got {:?}",
            errs
        );
    }

    /// G3: every `new T(...)` expression has a Storage entry after sema.
    /// Current MVP policy assigns Heap to all allocations; future escape
    /// analysis will refine this to Stack/Arena where safe.
    #[test]
    fn test_storage_strategy_populated_for_new_expressions() {
        let tp = analyze_code(
            "class Point { x : i32, y : i32 } \
             fn main() : void { let p = new Point(); }"
        )
        .unwrap();

        let new_expr = find_expr(&tp.program, &|e| {
            matches!(e.kind, axle_ast::ExpressionKind::New { .. })
        })
        .expect("new expression not found");

        assert_eq!(
            tp.ownership_map.storage(new_expr.id),
            Some(crate::ir::Storage::Heap),
            "expected Heap for `new Point()`"
        );
    }

    /// G2: using an `own<T>` parameter exactly once is fine.
    #[test]
    fn test_owned_param_used_once_ok() {
        let result = analyze_code(
            "fn take(x : own<i32>) : void { let a : i32 = x; }"
        );
        assert!(result.is_ok(), "expected ok, got {:?}", result);
    }

    #[test]
    fn test_field_resolution_populated_for_field_access() {
        let tp = analyze_code(
            "struct Point { x : i32, y : i32 } \
             fn main() : void { let p : Point = Point { x: 1, y: 2 }; let v : i32 = p.x; }"
        ).unwrap();

        let access = find_expr(&tp.program, &|e| {
            matches!(&e.kind, axle_ast::ExpressionKind::FieldAccess { field, .. } if field == "x")
        })
        .expect("field access p.x not found");

        let r = tp
            .field_resolution
            .get(access.id)
            .expect("field_resolution entry missing for p.x");
        assert_eq!(r.owner_name, "Point");
        assert_eq!(r.field_index, 0);
        assert_eq!(r.field_type, axle_ast::AxleType::I32);
        assert!(r.inherited_from.is_none());
    }

    #[test]
    fn test_resolved_type_populated_on_identifier() {
        let tp = analyze_code(
            "fn main() : void { let a : i32 = 7; let b : i32 = a; }"
        )
        .unwrap();
        // Find the Identifier "a" in the second variable initializer.
        let id = find_expr(&tp.program, &|e| {
            matches!(&e.kind, axle_ast::ExpressionKind::Identifier(n) if n == "a")
        })
        .expect("identifier 'a' not found");
        assert_eq!(id.resolved_type, Some(axle_ast::AxleType::I32));
    }
