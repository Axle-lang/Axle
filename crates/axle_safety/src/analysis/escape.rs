//! Escape analysis: determine if pointers escape their function's scope.
//!
//! Determines for each allocation whether the pointer:
//! - Local: stays within the function
//! - MayEscape: might escape (conservative estimate)
//! - Escaped: definitely escapes

use crate::cfg::CFG;
use axle_ast::FunctionDecl;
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
#[allow(dead_code)]
pub struct EscapeAnalysis {
    pub states: HashMap<String, EscapeState>,
}

impl EscapeAnalysis {
    /// Get the escape state of a variable, or Local if not found.
    #[allow(dead_code)]
    pub fn get(&self, var_name: &str) -> EscapeState {
        self.states
            .get(var_name)
            .copied()
            .unwrap_or(EscapeState::Local)
    }

    /// Check if a variable escapes.
    #[allow(dead_code)]
    pub fn escapes(&self, var_name: &str) -> bool {
        self.get(var_name) != EscapeState::Local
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

struct EscapeAnalyzer {
    states: HashMap<String, EscapeState>,
    func: std::ptr::NonNull<FunctionDecl>,
}

impl EscapeAnalyzer {
    fn new(func: &FunctionDecl) -> Self {
        Self {
            states: HashMap::new(),
            func: std::ptr::NonNull::from(func),
        }
    }

    fn analyze(&mut self) {
        // SAFETY: func pointer is valid for the lifetime of this analyzer
        let func = unsafe { self.func.as_ref() };

        // Find all pointer variables and their initializers
        self.analyze_block(&func.body);
    }

    fn analyze_block(&mut self, block: &axle_ast::Block) {
        for stmt in &block.statements {
            self.analyze_statement(stmt);
        }
    }

    fn analyze_statement(&mut self, stmt: &axle_ast::Statement) {
        use axle_ast::{ExpressionKind, StatementKind};

        match &stmt.kind {
            StatementKind::VariableDecl(var) => {
                // Initialize pointer variables as Local
                if let Some(init) = &var.initializer {
                    if self.is_pointer_type(&var) {
                        // Check if initializer causes escape
                        if self.init_causes_escape(init, &var.name) {
                            self.states.insert(var.name.clone(), EscapeState::Escaped);
                        } else {
                            self.states.insert(var.name.clone(), EscapeState::Local);
                        }
                    }
                }
            }

            StatementKind::Return(Some(expr)) => {
                // Find any variable references that are returned
                let vars = self.extract_variable_refs(expr);
                for var in vars {
                    if self.is_pointer_variable(&var) {
                        self.states.insert(var, EscapeState::Escaped);
                    }
                }
            }

            StatementKind::Block(block) => {
                self.analyze_block(block);
            }

            StatementKind::If {
                then_block,
                else_block,
                else_if,
                ..
            } => {
                self.analyze_block(then_block);
                if let Some(else_b) = else_block {
                    self.analyze_block(else_b);
                }
                if let Some(else_if_stmt) = else_if {
                    self.analyze_statement(else_if_stmt);
                }
            }

            StatementKind::While { body, .. }
            | StatementKind::ForLoop { body, .. }
            | StatementKind::ForOf { body, .. }
            | StatementKind::ForIn { body, .. } => {
                self.analyze_block(body);
            }

            StatementKind::TryCatch { try_block, .. } => {
                self.analyze_block(try_block);
            }

            StatementKind::Expression(expr) => {
                // Check for escape in function calls
                if let ExpressionKind::FunctionCall { args, .. } = &expr.kind {
                    for arg in args {
                        let vars = self.extract_variable_refs(arg);
                        for var in vars {
                            if self.is_pointer_variable(&var) {
                                // Conservative: function calls cause escape
                                self.states.insert(var, EscapeState::MayEscape);
                            }
                        }
                    }
                }
            }

            _ => {}
        }
    }

    fn is_pointer_type(&self, var: &axle_ast::declaration::VariableDecl) -> bool {
        // Check if declared type is a pointer
        matches!(var.var_type.as_ref(), Some(t) if self.is_pointer(&t))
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

    fn extract_variable_refs(&self, expr: &axle_ast::Expression) -> Vec<String> {
        use axle_ast::ExpressionKind;

        match &expr.kind {
            ExpressionKind::Identifier(name) => vec![name.clone()],

            ExpressionKind::Binary { left, right, .. } => {
                let mut vars = self.extract_variable_refs(left);
                vars.extend(self.extract_variable_refs(right));
                vars
            }

            ExpressionKind::Unary { operand, .. } => self.extract_variable_refs(operand),

            ExpressionKind::FunctionCall { callee, args, .. } => {
                let mut vars = self.extract_variable_refs(callee);
                for arg in args {
                    vars.extend(self.extract_variable_refs(arg));
                }
                vars
            }

            ExpressionKind::FieldAccess { object, .. } => self.extract_variable_refs(object),

            ExpressionKind::IndexAccess { object, index } => {
                let mut vars = self.extract_variable_refs(object);
                vars.extend(self.extract_variable_refs(index));
                vars
            }

            ExpressionKind::Dereference(operand) => self.extract_variable_refs(operand),

            ExpressionKind::AddressOf(operand) => self.extract_variable_refs(operand),

            ExpressionKind::Ternary {
                condition,
                then_expr,
                else_expr,
            } => {
                let mut vars = self.extract_variable_refs(condition);
                vars.extend(self.extract_variable_refs(then_expr));
                vars.extend(self.extract_variable_refs(else_expr));
                vars
            }

            ExpressionKind::Assignment { target, value } => {
                let mut vars = self.extract_variable_refs(target);
                vars.extend(self.extract_variable_refs(value));
                vars
            }

            ExpressionKind::ArrayInit(exprs) => {
                let mut vars = Vec::new();
                for e in exprs {
                    vars.extend(self.extract_variable_refs(e));
                }
                vars
            }

            ExpressionKind::StructInit { fields, .. } => {
                let mut vars = Vec::new();
                for field in fields {
                    vars.extend(self.extract_variable_refs(&field.value));
                }
                vars
            }

            _ => Vec::new(),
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
