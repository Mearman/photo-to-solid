//! What upstream gave for the small scene, and how a result is compared with it.

use std::collections::BTreeMap;

use measured_recon::camera::Camera;
use measured_recon::linear::{
    Matrix, Vector, add, angle, apply, dot, multiply, nearest_rotation, norm, scale, subtract,
    transpose,
};
use measured_recon::ply::Shape;
use serde::Deserialize;

use crate::scene::percentile;
use crate::{Checked, ensure};

/// The tolerances of the parity manifest that apply here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tolerances {
    /// The largest turn between two poses in degrees.
    pub rotation: f64,
    /// The largest distance between two cameras as a share of the diagonal.
    pub translation: f64,
    /// The largest 95th percentile of the distances between two surfaces as a share of the diagonal.
    pub surface: f64,
}

impl Tolerances {
    /// Reads them from the text of `configs/parity_tolerances.json`.
    ///
    /// # Errors
    /// Names the one that is missing.
    pub fn read(text: &str) -> Checked<Self> {
        let all: serde_json::Value =
            serde_json::from_str(text).map_err(|error| error.to_string())?;
        let number = |artefact: &str, name: &str| {
            let value = all[artefact]["values"][name]["value"].as_f64();
            value.ok_or_else(|| format!("the manifest has no {artefact} {name}"))
        };
        Ok(Self {
            rotation: number("camera_poses", "rotation_max")?,
            translation: number("camera_poses", "translation_max")?,
            surface: number("fields_and_meshes", "surface_deviation_p95_max")?,
        })
    }
}

#[derive(Deserialize)]
struct Posed {
    name: String,
    rotation: Matrix,
    translation: Vector,
    focal: f64,
    centre: [f64; 2],
}

#[derive(Deserialize)]
struct Record {
    upstream: String,
    photos: BTreeMap<String, String>,
    views: Vec<Posed>,
}

/// The files of a run.
pub struct Files {
    /// The poses and digests.
    pub reference: Vec<u8>,
    /// The fused cloud.
    pub cloud: Vec<u8>,
    /// A mesh.
    pub mesh: Vec<u8>,
}

/// A run of upstream.
#[derive(Clone, Debug, PartialEq)]
pub struct Reference {
    /// The commit that ran.
    pub upstream: String,
    /// The digest of each photo by name.
    pub photos: BTreeMap<String, String>,
    /// The cameras in the order of the photos' names.
    pub cameras: Vec<Option<Camera>>,
    /// The fused cloud.
    pub cloud: Shape,
    /// The mesh.
    pub mesh: Shape,
}

impl Files {
    /// Reads a run.
    ///
    /// # Errors
    /// Returns why a file cannot be read.
    pub fn parse(&self) -> Checked<Reference> {
        let record: Record =
            serde_json::from_slice(&self.reference).map_err(|error| error.to_string())?;
        let camera = |name: &String| {
            let own = record.views.iter().find(|view| view.name == *name)?;
            // Upstream counts from the centre of the first pixel.
            Some(Camera {
                rotation: own.rotation,
                translation: own.translation,
                focal: own.focal,
                centre: own.centre.map(|part| part + 0.5),
            })
        };
        Ok(Reference {
            cameras: record.photos.keys().map(camera).collect(),
            upstream: record.upstream,
            photos: record.photos,
            cloud: read_ply(&self.cloud)?,
            mesh: read_ply(&self.mesh)?,
        })
    }
}

/// Reads a binary PLY file with FP32 places. It shares no code with the writer.
///
/// # Errors
/// Returns what it does not understand.
pub fn read_ply(file: &[u8]) -> Checked<Shape> {
    let mark = b"end_header\n";
    let end = file
        .windows(mark.len())
        .position(|part| part == mark)
        .ok_or("the file has no header")?
        + mark.len();
    let head = std::str::from_utf8(&file[..end]).map_err(|error| error.to_string())?;
    ensure(
        head.starts_with("ply\nformat binary_little_endian 1.0\n"),
        || "it is another format".to_owned(),
    )?;
    let (mut points, mut faces, mut fields) = (0usize, 0usize, Vec::new());
    for line in head.lines() {
        let words: Vec<&str> = line.split(' ').collect();
        match words.as_slice() {
            ["element", "vertex", count] => {
                points = count.parse().map_err(|_| "no count of points")?
            }
            ["element", "face", count] => faces = count.parse().map_err(|_| "no count of faces")?,
            ["property", kind @ ("float" | "uchar"), name] => {
                fields.push(((*kind).to_owned(), (*name).to_owned()))
            }
            ["ply" | "end_header" | "format" | "comment", ..]
            | ["property", "list", "uchar", "int", "vertex_indices"] => {}
            _ => return Err(format!("the header has the line {line}")),
        }
    }
    let mut rest = &file[end..];
    let mut take = |count: usize| -> Checked<&[u8]> {
        let (own, after) = rest
            .split_at_checked(count)
            .ok_or("the file ends too early")?;
        rest = after;
        Ok(own)
    };
    let mut shape = Shape::default();
    for _ in 0..points {
        let mut numbers = BTreeMap::new();
        for (kind, name) in &fields {
            let value = if kind == "float" {
                let bytes = take(4)?;
                f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
            } else {
                f32::from(take(1)?[0])
            };
            numbers.insert(name.as_str(), value);
        }
        let three = |names: [&str; 3]| -> Option<[f32; 3]> {
            Some([
                *numbers.get(names[0])?,
                *numbers.get(names[1])?,
                *numbers.get(names[2])?,
            ])
        };
        shape
            .points
            .push(three(["x", "y", "z"]).ok_or("a point has no place")?);
        shape.normals.extend(three(["nx", "ny", "nz"]));
        shape
            .colours
            .extend(three(["red", "green", "blue"]).map(|colour| colour.map(|part| part as u8)));
    }
    for _ in 0..faces {
        let bytes = take(13)?;
        ensure(bytes[0] == 3, || "a face is no triangle".to_owned())?;
        shape.triangles.push(std::array::from_fn(|corner| {
            let at = 1 + 4 * corner;
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        }));
    }
    ensure(rest.is_empty(), || {
        "the file goes on after its last face".to_owned()
    })?;
    Ok(shape)
}

/// Points in cells, for finding the nearest one.
struct Near {
    side: f64,
    cells: BTreeMap<[i64; 3], Vec<Vector>>,
}

impl Near {
    fn new(points: &[Vector], side: f64) -> Self {
        let mut cells: BTreeMap<[i64; 3], Vec<Vector>> = BTreeMap::new();
        for point in points {
            cells
                .entry(point.map(|part| (part / side).floor() as i64))
                .or_default()
                .push(*point);
        }
        Self { side, cells }
    }

    /// The distance to the nearest point, or infinity beyond the side of a cell.
    fn distance(&self, point: &Vector) -> f64 {
        let own = point.map(|part| (part / self.side).floor() as i64);
        let around = (0..27i64).filter_map(|at| {
            self.cells.get(&[
                own[0] + at / 9 - 1,
                own[1] + at / 3 % 3 - 1,
                own[2] + at % 3 - 1,
            ])
        });
        around
            .flatten()
            .map(|other| norm(&subtract(other, point)))
            .fold(f64::INFINITY, f64::min)
    }
}

/// A result in its own frame.
pub struct Outcome {
    /// The cameras.
    pub cameras: Vec<Option<Camera>>,
    /// The points of the surface.
    pub points: Vec<Vector>,
}

/// The turn, scale, and shift that take the first camera of each pair to the second.
pub fn pose_similarity(pairs: &[(Camera, Camera)]) -> (Matrix, f64, Vector) {
    let mut sum = [[0.0; 3]; 3];
    for (own, other) in pairs {
        let turn = multiply(&transpose(&other.rotation), &own.rotation);
        for (row, own) in sum.iter_mut().zip(turn) {
            *row = add(row, &own);
        }
    }
    let turn = nearest_rotation(&sum);
    let middle = |places: &[Vector]| {
        let sum = places.iter().fold([0.0; 3], |sum, place| add(&sum, place));
        scale(&sum, 1.0 / places.len() as f64)
    };
    let from: Vec<Vector> = pairs.iter().map(|(own, _)| own.position()).collect();
    let to: Vec<Vector> = pairs.iter().map(|(_, other)| other.position()).collect();
    let (a, b) = (middle(&from), middle(&to));
    let (mut along, mut size) = (0.0, 0.0);
    for (from, to) in from.iter().zip(&to) {
        let from = subtract(from, &a);
        along += dot(&apply(&turn, &from), &subtract(to, &b));
        size += dot(&from, &from);
    }
    let factor = along / size;
    let shift = subtract(&b, &scale(&apply(&turn, &a), factor));
    (turn, factor, shift)
}

/// Compares the poses and the surface of a result with a reference, after one similarity for all of it. Its turn is the one that best maps the directions of the cameras, since cameras on an arc hardly fix the turn about the arc's chord by their places. Its scale and shift follow from the places. The surfaces are compared in both directions, so that a missing part counts.
///
/// # Errors
/// Returns the first difference beyond its tolerance.
pub fn compare(own: &Outcome, reference: &Reference, tolerances: &Tolerances) -> Checked {
    let points: Vec<Vector> = reference
        .cloud
        .points
        .iter()
        .map(|point| point.map(f64::from))
        .collect();
    let bounds = points.iter().fold(
        ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]),
        |(low, high), point| {
            (
                std::array::from_fn(|k| f64::min(low[k], point[k])),
                std::array::from_fn(|k| f64::max(high[k], point[k])),
            )
        },
    );
    let diagonal = norm(&subtract(&bounds.1, &bounds.0));
    ensure(own.cameras.len() == reference.cameras.len(), || {
        "the views differ in number".to_owned()
    })?;
    let mut pairs = Vec::new();
    for (own, other) in own.cameras.iter().zip(&reference.cameras) {
        ensure(own.is_some() == other.is_some(), || {
            "other views were placed".to_owned()
        })?;
        pairs.extend(own.zip(*other));
    }
    let (turn, factor, shift) = pose_similarity(&pairs);
    let moved = |point: &Vector| add(&scale(&apply(&turn, point), factor), &shift);
    let (mut turned, mut off) = (0.0f64, 0.0f64);
    for (own, other) in &pairs {
        let rotation = multiply(&own.rotation, &transpose(&turn));
        let apart = multiply(&rotation, &transpose(&other.rotation));
        // Half the skew part has the sine of the turn as its length, and half the trace less one its cosine.
        let sine = [
            apart[2][1] - apart[1][2],
            apart[0][2] - apart[2][0],
            apart[1][0] - apart[0][1],
        ];
        let cosine = apart[0][0] + apart[1][1] + apart[2][2] - 1.0;
        turned = turned.max(angle(&[cosine, 0.0, 0.0], &[cosine, norm(&sine), 0.0]).to_degrees());
        off = off.max(norm(&subtract(&moved(&own.position()), &other.position())) / diagonal);
    }
    let placed: Vec<Vector> = own.points.iter().map(moved).collect();
    // What lies farther away than this is beyond the tolerance, however far it is.
    let side = 2.0 * tolerances.surface * diagonal;
    let deviation = |points: &[Vector], other: &[Vector]| {
        let near = Near::new(other, side);
        percentile(
            points
                .iter()
                .map(|point| near.distance(point) / diagonal)
                .collect(),
        )
    };
    let (there, back) = (deviation(&placed, &points), deviation(&points, &placed));
    println!(
        "rotation {turned:.4} degrees, translation {off:.5}, surface {there:.5} there and {back:.5} back, on {} and {} points",
        placed.len(),
        points.len()
    );
    ensure(turned <= tolerances.rotation, || {
        format!("a camera is turned by {turned} degrees")
    })?;
    ensure(off <= tolerances.translation, || {
        format!("a camera is {off} of the diagonal off")
    })?;
    ensure(
        there <= tolerances.surface && back <= tolerances.surface,
        || format!("the surfaces are {there} and {back} of the diagonal apart"),
    )
}

/// Compares two runs of upstream.
///
/// # Errors
/// Returns the first difference beyond its tolerance, and any in the digests.
pub fn same(stored: &Reference, fresh: &Reference, tolerances: &Tolerances) -> Checked {
    ensure(stored.upstream == fresh.upstream, || {
        "another commit ran".to_owned()
    })?;
    ensure(
        !stored.photos.is_empty() && stored.photos == fresh.photos,
        || "the photos have other digests".to_owned(),
    )?;
    let points = fresh
        .cloud
        .points
        .iter()
        .map(|point| point.map(f64::from))
        .collect();
    compare(
        &Outcome {
            cameras: fresh.cameras.clone(),
            points,
        },
        stored,
        tolerances,
    )?;
    ensure(
        stored.mesh.triangles == fresh.mesh.triangles
            && stored.mesh.points.len() == fresh.mesh.points.len(),
        || "the meshes differ".to_owned(),
    )
}
