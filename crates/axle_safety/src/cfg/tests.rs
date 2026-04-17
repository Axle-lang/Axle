//! CFG unit tests.

#[cfg(test)]
mod tests {
    use super::super::{BasicBlock, BlockId, CfgBuilder, CFG};
    use axle_ast::{AxleType, Block, FunctionDecl, Span};

    fn create_simple_function() -> FunctionDecl {
        FunctionDecl {
            name: "test".to_string(),
            params: vec![],
            return_type: AxleType::Void,
            body: Block::empty(Span::new(0, 1)),
            throws: vec![],
            is_synchronized: false,
            is_async: false,
            is_native: false,
            generic_params: vec![],
        }
    }

    #[test]
    fn test_cfg_creation() {
        let func = create_simple_function();
        let cfg = CfgBuilder::build_from_function(&func);

        assert!(cfg.block(cfg.entry).is_some());
        assert!(cfg.block(cfg.exit).is_some());
    }

    #[test]
    fn test_block_id_equality() {
        let id1 = BlockId::new(0);
        let id2 = BlockId::new(0);
        let id3 = BlockId::new(1);

        assert_eq!(id1, id2);
        assert_ne!(id1, id3);
    }

    #[test]
    fn test_cfg_entry_exit() {
        let func = create_simple_function();
        let cfg = CfgBuilder::build_from_function(&func);

        // Entry should exist and have no predecessors
        let entry = cfg.block(cfg.entry).unwrap();
        assert!(entry.predecessors.is_empty());

        // Exit should exist and have no successors
        let exit = cfg.block(cfg.exit).unwrap();
        assert!(exit.successors.is_empty());
    }

    #[test]
    fn test_topological_order() {
        let func = create_simple_function();
        let cfg = CfgBuilder::build_from_function(&func);
        let order = cfg.topological_order();

        // Should contain at least entry and exit
        assert!(order.contains(&cfg.entry));
        assert!(order.contains(&cfg.exit));
    }
}
