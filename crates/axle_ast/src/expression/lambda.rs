//! Lambda parameters and body — used by `ExpressionKind::Lambda`.

use super::Expression;
use crate::statement::Block;
use crate::types::AxleType;

#[derive(Debug, Clone)]
pub struct LambdaParam {
    pub name: String,
    pub param_type: Option<AxleType>,
}

#[derive(Debug, Clone)]
pub enum LambdaBody {
    Expression(Box<Expression>),
    Block(Block),
}
