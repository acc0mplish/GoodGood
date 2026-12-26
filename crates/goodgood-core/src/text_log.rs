//! Text logs written by Windows servicing and setup, read only.
//!
//! A log can be larger than memory should hold, so a file is indexed by line
//! and only the lines on screen are decoded.

pub mod files;
pub mod index;
pub mod line;
pub mod search;
