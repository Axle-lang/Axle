//! The locals of one body that share an ownership property: the clean move-in
//! temporaries, the parameters named once, the ones reached only by indexing, and
//! the ones released somewhere other than their scope exit.

pub mod clean_move_ins;
pub mod index_only;
pub mod released_elsewhere;
pub mod sole_use_params;
