use axle_ast::declaration::*;
use axle_ast::expression::*;
use axle_ast::pattern::*;
use axle_ast::program::*;
use axle_ast::statement::*;
use axle_ast::types::*;
use axle_ast::visitor::walk_pattern;
use axle_ast::visitor::*;

// ============================================================================
// Visitor Pattern Tests
// ============================================================================

#[test]
fn test_pattern_binding() {
    let pattern = Pattern::Binding("x".to_string());
    assert!(matches!(pattern, Pattern::Binding(_)));
}

#[test]
fn test_pattern_variant() {
    let pattern = Pattern::Variant {
        name: "Some".to_string(),
        bindings: vec!["value".to_string()],
    };
    assert!(matches!(pattern, Pattern::Variant { .. }));
}

#[test]
fn test_for_pattern_identifier() {
    let pattern = ForPattern::Identifier("item".to_string());
    assert!(matches!(pattern, ForPattern::Identifier(ref s) if s == "item"));
}

#[test]
fn test_for_pattern_destructure() {
    let pattern = ForPattern::Destructure(vec!["x".to_string(), "y".to_string()]);
    assert!(matches!(pattern, ForPattern::Destructure(ref v) if v.len() == 2));
}

#[test]
fn test_visitor_walk_pattern() {
    struct TestVisitor {
        visited: bool,
    }

    impl AstVisitor for TestVisitor {
        fn visit_program(&mut self, _: &Program) {}
        fn visit_declaration(&mut self, _: &Declaration) {}
        fn visit_function(&mut self, _: &FunctionDecl) {}
        fn visit_class(&mut self, _: &ClassDecl) {}
        fn visit_struct(&mut self, _: &StructDecl) {}
        fn visit_statement(&mut self, _: &Statement) {}
        fn visit_expression(&mut self, _: &Expression) {}
        fn visit_type(&mut self, _: &AxleType) {}
        fn visit_block(&mut self, _: &Block) {}
        fn visit_pattern(&mut self, _pattern: &Pattern) {
            self.visited = true;
        }
    }

    let pattern = Pattern::Binding("test".to_string());
    let mut visitor = TestVisitor { visited: false };
    walk_pattern(&mut visitor, &pattern);
    assert!(visitor.visited);
}
