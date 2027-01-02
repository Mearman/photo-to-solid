//! The Rust form of a stage is where geometry belongs.

/// The groups of features that pairs join.
pub fn join_tracks(pairs: &[[usize; 2]], size: usize) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..size).collect();
    for [one, two] in pairs {
        parent[*one] = *two;
    }
    vec![parent]
}
