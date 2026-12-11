//! The program-wide inventories a tool reports: every indexed access and the
//! guard policy left on it, the bounds guards kept outside an access, and the
//! walk over emitted bodies they share.

pub mod emitted_bodies;
pub mod guard_sites;
pub mod indexed_accesses;
