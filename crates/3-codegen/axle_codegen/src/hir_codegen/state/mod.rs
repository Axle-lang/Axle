//! Where a binding's value lives, and what a whole module shares: [`slot`]
//! classifies a local or parameter into the storage everything addresses it by,
//! [`spill`] gives an addressless value an address, and [`shared_state`] names
//! the module-scope globals one binary shares.

pub(crate) mod shared_state;
pub(crate) mod slot;
pub(crate) mod spill;
