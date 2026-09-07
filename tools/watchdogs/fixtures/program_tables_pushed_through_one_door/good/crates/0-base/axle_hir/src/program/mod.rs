//! The door itself: the one place a program id table is pushed onto, where
//! the id is the table length.

impl HirProgram {
    pub fn push_function(&mut self, mut f: HirFunction) -> FunctionId {
        let id = FunctionId::new(self.functions.len() as u32);
        f.id = id;
        self.functions.push(f);
        id
    }
}
