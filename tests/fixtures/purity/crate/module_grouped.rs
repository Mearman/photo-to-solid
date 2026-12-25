//! source: banned module std::fs & banned module std::os

use std::{collections::BTreeMap, fs, os::raw::c_int};

/// Uses each import.
pub fn uses(map: BTreeMap<u8, c_int>) -> bool {
    fs::exists("file").is_ok() && map.is_empty()
}
