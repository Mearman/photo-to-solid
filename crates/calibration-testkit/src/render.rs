//! Renders printed targets through a pinhole camera, or one whose lens distorts.

use fiducial::{CELLS, Family, GreyImage};
use ingestion_calibration::geometry::{
    Camera, Matrix, Vector, dot, minus, plus, rotation, turn, turn_back,
};

/// The samples along each side of a pixel, whose mean is its brightness.
const SAMPLES: usize = 4;
/// The width of the white margin round a target, in cells.
const MARGIN: f64 = 2.0;

/// A target printed on a white sheet.
#[derive(Clone, Copy, Debug)]
pub struct Sheet {
    /// The family.
    pub family: Family,
    /// The identifier.
    pub identifier: u32,
    /// The top left corner of the upright marker.
    pub corner: Vector,
    /// The unit direction of its top edge, from left to right.
    pub across: Vector,
    /// The unit direction of its left edge, from top to bottom.
    pub down: Vector,
    /// The side of the black square.
    pub side: f64,
}

impl Sheet {
    /// A target in the plane of the first two axes, its middle at the origin.
    #[must_use]
    pub const fn flat(family: Family, identifier: u32, side: f64) -> Self {
        Self {
            family,
            identifier,
            corner: [-side / 2.0, -side / 2.0, 0.0],
            across: [1.0, 0.0, 0.0],
            down: [0.0, 1.0, 0.0],
            side,
        }
    }

    /// The corners in the order of a detection.
    #[must_use]
    pub fn corners(&self) -> [Vector; 4] {
        let right = plus(self.corner, self.side, self.across);
        [
            self.corner,
            right,
            plus(right, self.side, self.down),
            plus(self.corner, self.side, self.down),
        ]
    }
}

/// How a photograph is taken.
#[derive(Clone, Copy, Debug)]
pub struct Shot {
    /// The camera.
    pub camera: Camera,
    /// The width in pixels.
    pub width: usize,
    /// The height in pixels.
    pub height: usize,
    /// The brightness of black and of white cells.
    pub tones: [f64; 2],
    /// The first radial distortion of the lens, zero for a pinhole.
    pub distortion: f64,
    /// The standard deviation of the noise, in steps of brightness.
    pub noise: f64,
    /// The seed of the noise.
    pub seed: u64,
}

/// The black and white brightness that have `contrast` between them, with white at 230.
#[must_use]
pub fn tones(contrast: f64) -> [f64; 2] {
    const WHITE: f64 = 230.0;
    [WHITE * (1.0 - contrast) / (1.0 + contrast), WHITE]
}

/// A camera that looks at the origin from `distance`, turned by `degrees` about the vertical axis from a square view.
#[must_use]
pub fn looking(degrees: f64, distance: f64, focal: f64, centre: [f64; 2]) -> Camera {
    Camera {
        rotation: rotation([0.0, degrees.to_radians(), 0.0]),
        translation: [0.0, 0.0, distance],
        focal,
        centre,
    }
}

/// Numbers that look random and are the same on every machine.
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> f64 {
        // SplitMix64, by its published constants.
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.0;
        value = (value ^ value >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ value >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((value ^ value >> 31) >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// A normal number, near enough, as the sum of twelve even ones.
    fn normal(&mut self) -> f64 {
        (0..12).map(|_| self.next()).sum::<f64>() - 6.0
    }
}

struct Printed {
    cells: [[bool; CELLS]; CELLS],
    sheet: Sheet,
    normal: Vector,
}

impl Printed {
    /// The brightness of the sheet where a ray meets it, as a share between black and white, with the distance to it.
    fn meet(&self, place: Vector, ray: Vector) -> Option<(f64, f64)> {
        let along = dot(minus(self.sheet.corner, place), self.normal) / dot(ray, self.normal);
        if along.is_nan() || along <= 0.0 {
            return None;
        }
        let point = minus(plus(place, along, ray), self.sheet.corner);
        let cell = self.sheet.side / CELLS as f64;
        let [u, v] = [
            dot(point, self.sheet.across) / cell,
            dot(point, self.sheet.down) / cell,
        ];
        let last = CELLS as f64;
        if ![u, v]
            .iter()
            .all(|value| (-MARGIN..=last + MARGIN).contains(value))
        {
            return None;
        }
        let printed = [u, v].iter().all(|value| (0.0..last).contains(value));
        let white = !printed || self.cells[v as usize][u as usize];
        Some((along, f64::from(u8::from(white))))
    }
}

/// Undoes the distortion of a lens at a point one unit deep.
fn straightened([x, y]: [f64; 2], distortion: f64) -> [f64; 2] {
    let [mut u, mut v] = [x, y];
    for _ in 0..20 {
        let scale = 1.0 + distortion * (u * u + v * v);
        [u, v] = [x / scale, y / scale];
    }
    [u, v]
}

/// Where a shot shows a point, through its lens.
#[must_use]
pub fn shown(shot: &Shot, point: Vector) -> [f64; 2] {
    let [x, y, z] = shot.camera.local(point);
    let [u, v] = [x / z, y / z];
    let scale = 1.0 + shot.distortion * (u * u + v * v);
    [
        shot.camera.focal * u * scale + shot.camera.centre[0],
        shot.camera.focal * v * scale + shot.camera.centre[1],
    ]
}

/// Photographs the sheets before a grey wall. An unknown identifier renders as black.
#[must_use]
pub fn photograph(sheets: &[Sheet], shot: &Shot) -> GreyImage {
    let printed: Vec<_> = sheets
        .iter()
        .map(|sheet| Printed {
            cells: sheet.family.cells(sheet.identifier).unwrap_or_default(),
            sheet: *sheet,
            normal: ingestion_calibration::geometry::cross(sheet.across, sheet.down),
        })
        .collect();
    let camera = &shot.camera;
    let place = camera.place();
    let mut noise = Noise(shot.seed);
    let mut pixels = Vec::with_capacity(shot.width * shot.height);
    let [black, white] = shot.tones;
    let wall = f64::midpoint(black, white);
    for row in 0..shot.height {
        for column in 0..shot.width {
            let mut sum = 0.0;
            for sample in 0..SAMPLES * SAMPLES {
                let part = |index: usize| (index as f64 + 0.5) / SAMPLES as f64;
                let x = (column as f64 + part(sample % SAMPLES) - camera.centre[0]) / camera.focal;
                let y = (row as f64 + part(sample / SAMPLES) - camera.centre[1]) / camera.focal;
                let [x, y] = straightened([x, y], shot.distortion);
                let ray = turn_back(&camera.rotation, [x, y, 1.0]);
                let met = printed.iter().filter_map(|sheet| sheet.meet(place, ray));
                let nearest = met.min_by(|a, b| a.0.total_cmp(&b.0));
                sum += nearest.map_or(wall, |(_, share)| black + share * (white - black));
            }
            let value = sum / (SAMPLES * SAMPLES) as f64 + shot.noise * noise.normal();
            pixels.push(value.round().clamp(0.0, 255.0) as u8);
        }
    }
    GreyImage::new(shot.width, shot.height, pixels)
        .unwrap_or_else(|_| unreachable!("a pixel was pushed for every place"))
}

/// The rotation that turns the frame so that a target in the plane of its first two axes stands anywhere.
#[must_use]
pub fn turned(matrix: &Matrix, sheet: Sheet) -> Sheet {
    Sheet {
        corner: turn(matrix, sheet.corner),
        across: turn(matrix, sheet.across),
        down: turn(matrix, sheet.down),
        ..sheet
    }
}
