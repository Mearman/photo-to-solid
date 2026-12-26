//! The C interface of the vendored library.

#![allow(unsafe_code)]

use std::ffi::{CStr, c_char, c_int};

use crate::{Join, Operation, Paths, Refusal, check};

// Polygons travel as one array: its length, the number of polygons, and for each of them its number of points, a zero, and the points.
unsafe extern "C" {
    fn Version() -> *const c_char;
    fn DisposeArray64(array: *mut *mut i64);
    fn BooleanOp64(
        operation: u8,
        fill: u8,
        subjects: *const i64,
        open: *const i64,
        clips: *const i64,
        solution: *mut *mut i64,
        solution_open: *mut *mut i64,
        keep_collinear: bool,
        reverse: bool,
    ) -> c_int;
    fn InflatePaths64(
        paths: *const i64,
        by: f64,
        join: u8,
        end: u8,
        miter_limit: f64,
        arc_tolerance: f64,
        reverse: bool,
    ) -> *mut i64;
}

/// The fill rule by which overlapping polygons join.
const NON_ZERO: u8 = 1;

fn packed(paths: &Paths) -> Result<Vec<i64>, Refusal> {
    check(paths)?;
    let mut array = vec![0, paths.len() as i64];
    for path in paths {
        array.extend([path.len() as i64, 0]);
        array.extend(path.iter().flatten());
    }
    array[0] = array.len() as i64;
    Ok(array)
}

/// An array of the library.
struct OwnedArray(*mut i64);

impl Drop for OwnedArray {
    fn drop(&mut self) {
        // SAFETY: the pointer is null or came from the library, which gave it to this value alone.
        unsafe { DisposeArray64(&raw mut self.0) }
    }
}

impl OwnedArray {
    fn paths(&self) -> Result<Paths, Refusal> {
        if self.0.is_null() {
            return Ok(Paths::new());
        }
        let wrong = || Refusal("it gave back an array that it does not describe".to_owned());
        // SAFETY: an array begins with its length, and holds that many numbers.
        let array = unsafe {
            let length = usize::try_from(*self.0).map_err(|_| wrong())?;
            std::slice::from_raw_parts(self.0, length)
        };
        let count = array.get(1).copied().ok_or_else(wrong)?;
        let (mut paths, mut at) = (Paths::new(), 2);
        for _ in 0..count {
            let points = array
                .get(at)
                .and_then(|points| usize::try_from(*points).ok());
            let end = points.and_then(|points| points.checked_mul(2)?.checked_add(at + 2));
            let end = end.ok_or_else(wrong)?;
            let path = array.get(at + 2..end).ok_or_else(wrong)?;
            paths.push(path.as_chunks::<2>().0.to_vec());
            at = end;
        }
        Ok(paths)
    }
}

/// The library.
#[derive(Clone, Copy, Debug, Default)]
pub struct Clipper;

impl Clipper {
    /// The release that is linked.
    #[must_use]
    pub fn version(&self) -> String {
        // SAFETY: the library returns a text that lives as long as the program.
        let version = unsafe { CStr::from_ptr(Version()) };
        version.to_string_lossy().into_owned()
    }

    /// Combines two sets of polygons.
    ///
    /// # Errors
    /// Returns [`Refusal`] if the library gives an error, or a coordinate is too large for it.
    pub fn combine(
        &self,
        operation: Operation,
        subjects: &Paths,
        clips: &Paths,
    ) -> Result<Paths, Refusal> {
        let (subjects, clips) = (packed(subjects)?, packed(clips)?);
        let none = [2_i64, 0];
        let operation = match operation {
            Operation::Intersection => 1,
            Operation::Union => 2,
            Operation::Difference => 3,
        };
        let mut solution = OwnedArray(std::ptr::null_mut());
        let mut open = OwnedArray(std::ptr::null_mut());
        // SAFETY: each input is an array of the length that it states, and the library sets both outputs to arrays of its own or leaves them null.
        let status = unsafe {
            BooleanOp64(
                operation,
                NON_ZERO,
                subjects.as_ptr(),
                none.as_ptr(),
                clips.as_ptr(),
                &raw mut solution.0,
                &raw mut open.0,
                false,
                false,
            )
        };
        if status != 0 {
            return Err(Refusal(format!("its error {status}")));
        }
        solution.paths()
    }

    /// Moves the boundary of polygons outwards by `by`, or inwards if it is negative.
    ///
    /// # Errors
    /// As for [`Clipper::combine`].
    pub fn offset(&self, paths: &Paths, by: f64, join: Join) -> Result<Paths, Refusal> {
        let paths = packed(paths)?;
        let (kind, miter_limit, arc_tolerance) = match join {
            Join::Round(tolerance) => (2, 2.0, tolerance),
            Join::Miter(limit) => (3, limit, 0.0),
        };
        // SAFETY: the input is an array of the length that it states, and the output is an array of the library or null.
        let solution = unsafe {
            InflatePaths64(
                paths.as_ptr(),
                by,
                kind,
                0,
                miter_limit,
                arc_tolerance,
                false,
            )
        };
        OwnedArray(solution).paths()
    }
}
