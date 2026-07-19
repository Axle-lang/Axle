//! Type alias declarations: `type Alias = ExistingType;`.

use crate::types::AxleType;

#[derive(Debug, Clone)]
pub struct TypeAliasDecl {
    pub name: String,
    pub target: AxleType,
}
