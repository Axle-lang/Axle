//! What a body's vector values are: the lanes a statement computes on, and
//! the literal lane lists that are one gather, over a buffer or over raw
//! addresses read by the functions that are raw readers.

pub mod carried_float_mode;
pub mod float_values;
pub mod gather_lanes;
pub mod literal_list;
pub mod raw_gather;
pub mod raw_reader;
pub mod vector_lanes;
