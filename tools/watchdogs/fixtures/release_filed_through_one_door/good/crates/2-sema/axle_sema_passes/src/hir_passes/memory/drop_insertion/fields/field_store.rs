//! The value a field store displaces, offered to a reader whose block owes the release.

impl Walker<'_> {
    fn offer_to_readers(&mut self, readers: Vec<FieldReader>) {
        for reader in readers {
            if self
                .releases
                .claim(Backed::Local(reader.local), ReleasePlan::ByType)
                .is_granted()
            {
                self.register_cleanup_in(reader.local, reader.scope);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test may seed the ledger directly — the gate scans production only.
    fn seed(w: &mut Walker<'_>, l: LocalId) {
        w.releases.originate(Backed::Local(l), Origin::Acquired);
        w.releases.claim(Backed::Local(l), ReleasePlan::ByType);
    }
}
