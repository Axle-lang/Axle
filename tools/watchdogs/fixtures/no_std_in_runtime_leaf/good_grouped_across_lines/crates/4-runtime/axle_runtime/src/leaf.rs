//! `mem` and `ptr` are core's, spelled through `std`. Splitting the group
//! across lines does not make them an OS entry point.

use std::{
    mem,
    ptr,
};

pub fn zeroed_ptr() -> *const u8 {
    let _ = mem::size_of::<u8>();
    ptr::null()
}
