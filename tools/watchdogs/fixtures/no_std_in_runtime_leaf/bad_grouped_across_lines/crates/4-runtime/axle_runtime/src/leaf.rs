//! A seam that reaches `std` through the grouped import rustfmt writes on its
//! own once the line runs past the width.

use std::{
    fs::File,
    ptr,
};

pub fn open(p: &str) -> Option<File> {
    let _ = ptr::null::<u8>();
    File::open(p).ok()
}
