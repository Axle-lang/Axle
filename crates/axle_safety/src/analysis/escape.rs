//! Escape analysis: determine if pointers escape their function's scope.
//!
//! Determines for each allocation whether the pointer:
//! - Local: stays within the function
//! - MayEscape: might escape (conservative estimate)
//! - Escaped: definitely escapes

use super::expr_walker;
use crate::cfg::CFG;
use axle_ast::FunctionDecl;
use axle_ast::visitor::StatementVisitor;
use std::collections::HashMap;

/// Escape state of a pointer allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeState {
    /// Pointer never leaves this function's scope
    Local,

    /// Pointer might escape (conservative)
    MayEscape,

    /// Pointer definitely escapes
    Escaped,
}

impl std::fmt::Display for EscapeState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EscapeState::Local => write!(f, "Local"),
            EscapeState::MayEscape => write!(f, "MayEscape"),
            EscapeState::Escaped => write!(f, "Escaped"),
        }
    }
}

/// Results of escape analysis: map from variable name to escape state.
pub struct EscapeAnalysis {
    states: HashMap<String, EscapeState>,
}

impl EscapeAnalysis {
    /// Get the escape state of a variable, or Local if not found.
    pub fn get(&self, var_name: &str) -> EscapeState {
        self.states
            .get(var_name)
            .copied()
            .unwrap_or(EscapeState::Local)
    }

    /// Check if a variable escapes.
    pub fn escapes(&self, var_name: &str) -> bool {
        self.get(var_name) != EscapeState::Local
    }

    #[cfg(test)]
    fn with_states(states: HashMap<String, EscapeState>) -> Self {
        Self { states }
    }
}

/// Analyze a function for pointer escape.
pub fn analyze(_cfg: &CFG, func: &FunctionDecl) -> EscapeAnalysis {
    let mut analyzer = EscapeAnalyzer::new(func);
    analyzer.analyze();
    EscapeAnalysis {
        states: analyzer.states,
    }
}

struct EscapeAnalyzer<'a> {
    states: HashMap<String, EscapeState>,
    func: &'a FunctionDecl,
}

impl<'a> EscapeAnalyzer<'a> {
    fn new(func: &'a FunctionDecl) -> Self {
        Self {
            states: HashMap::new(),
            func,
        }
    }

    fn analyze(&mut self) {
        for param in &self.func.params {
            if self.is_pointer(&param.param_type) {
                self.states.insert(param.name.clone(), EscapeState::Local);
            }
        }
        for stmt in &self.func.body.statements {
            axle_ast::visitor::walk_stmt_tree(self, stmt);
        }
    }

    fn is_pointer_type(&self, var: &axle_ast::declaration::VariableDecl) -> bool {
        // Check if declared type is a pointer
        matches!(var.var_type.as_ref(), Some(t) if self.is_pointer(t))
    }

    fn is_pointer(&self, ty: &axle_ast::types::AxleType) -> bool {
        matches!(ty, axle_ast::types::AxleType::Pointer(_))
    }

    fn is_pointer_variable(&self, var_name: &str) -> bool {
        // If we've seen this variable and it's marked as a pointer state
        self.states.contains_key(var_name)
    }

    fn init_causes_escape(&self, expr: &axle_ast::Expression, _var_name: &str) -> bool {
        use axle_ast::ExpressionKind;

        match &expr.kind {
            // Assignment to another variable may cause escape
            ExpressionKind::Assignment { target, .. } => {
                // If target is a field or global, it escapes
                matches!(
                    &target.kind,
                    ExpressionKind::FieldAccess { .. } | ExpressionKind::Dereference(_)
                )
            }

            // Passed to function (conservative)
            ExpressionKind::FunctionCall { .. } => true,

            _ => false,
        }
    }
}

impl<'a> StatementVisitor for EscapeAnalyzer<'a> {
    fn visit_variable_decl(&mut self, var: &axle_ast::declaration::VariableDecl) {
        if let Some(init) = &var.initializer {
            if self.is_pointer_type(var) {
                if self.init_causes_escape(init, &var.name) {
                    self.states.insert(var.name.clone(), EscapeState::Escaped);
                } else {
                    self.states.insert(var.name.clone(), EscapeState::Local);
                }
            }
        }
    }

    fn visit_return_some(&mut self, expr: &axle_ast::Expression) {
        let vars = expr_walker::extract_variable_refs(expr);
        for var in vars {
            if self.is_pointer_variable(&var) {
                self.states.insert(var, EscapeState::Escaped);
            }
        }
    }

    fn visit_block(&mut self, block: &axle_ast::Block) {
        for stmt in &block.statements {
            axle_ast::visitor::walk_stmt_tree(self, stmt);
        }
    }

    fn visit_if(&mut self, _condition: &axle_ast::Expression, then_block: &axle_ast::Block, else_block: &Option<axle_ast::Block>, else_if: &Option<Box<axle_ast::Statement>>) {
        for stmt in &then_block.statements {
            axle_ast::visitor::walk_stmt_tree(self, stmt);
        }
        if let Some(else_b) = else_block {
            for stmt in &else_b.statements {
                axle_ast::visitor::walk_stmt_tree(self, stmt);
            }
        }
        if let Some(else_if_stmt) = else_if {
            axle_ast::visitor::walk_stmt_tree(self, else_if_stmt);
        }
    }

    fn visit_while(&mut self, _condition: &axle_ast::Expression, body: &axle_ast::Block) {
        for stmt in &body.statements {
            axle_ast::visitor::walk_stmt_tree(self, stmt);
        }
    }

    fn visit_for_loop(&mut self, _init: &Option<Box<axle_ast::Statement>>, _condition: &Option<axle_ast::Expression>, _update: &Option<axle_ast::Expression>, body: &axle_ast::Block) {
        for stmt in &body.statements {
            axle_ast::visitor::walk_stmt_tree(self, stmt);
        }
    }

    fn visit_for_of(&mut self, _pattern: &axle_ast::pattern::ForPattern, _iterable: &axle_ast::Expression, body: &axle_ast::Block) {
        for stmt in &body.statements {
            axle_ast::visitor::walk_stmt_tree(self, stmt);
        }
    }

    fn visit_for_in(&mut self, _pattern: &axle_ast::pattern::ForPattern, _iterable: &axle_ast::Expression, body: &axle_ast::Block) {
        for stmt in &body.statements {
            axle_ast::visitor::walk_stmt_tree(self, stmt);
        }
    }

    fn visit_try_catch(&mut self, try_block: &axle_ast::Block, catches: &[axle_ast::statement::CatchClause]) {
        for stmt in &try_block.statements {
            axle_ast::visitor::walk_stmt_tree(self, stmt);
        }
        for catch in catches {
            for stmt in &catch.body.statements {
                axle_ast::visitor::walk_stmt_tree(self, stmt);
            }
        }
    }

    fn visit_expression_stmt(&mut self, expr: &axle_ast::Expression) {
        if let axle_ast::ExpressionKind::FunctionCall { args, .. } = &expr.kind {
            for arg in args {
                let vars = expr_walker::extract_variable_refs(arg);
                for var in vars {
                    if self.is_pointer_variable(&var) {
                        self.states.insert(var, EscapeState::MayEscape);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_escape_state_display() {
        assert_eq!(EscapeState::Local.to_string(), "Local");
        assert_eq!(EscapeState::MayEscape.to_string(), "MayEscape");
        assert_eq!(EscapeState::Escaped.to_string(), "Escaped");
    }

    #[test]
    fn test_escape_analysis_get() {
        let mut states = HashMap::new();
        states.insert("p".to_string(), EscapeState::Escaped);

        let analysis = EscapeAnalysis { states };

        assert_eq!(analysis.get("p"), EscapeState::Escaped);
        assert_eq!(analysis.get("q"), EscapeState::Local); // Not found -> Local
    }

    #[test]
    fn test_escape_analysis_escapes() {
        let mut states = HashMap::new();
        states.insert("p".to_string(), EscapeState::Escaped);
        states.insert("q".to_string(), EscapeState::Local);

        let analysis = EscapeAnalysis { states };

        assert!(analysis.escapes("p"));
        assert!(!analysis.escapes("q"));
        assert!(!analysis.escapes("unknown")); // Not found -> doesn't escape
    }
}
