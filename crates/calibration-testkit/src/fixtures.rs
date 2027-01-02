//! The calibration fixtures: what `tests/fixtures/calibration/manifest.json` states, and the signal that follows from each entry.

use std::collections::BTreeMap;
use std::path::Path;

use core_contracts::artefact::ContentAddress;
use core_contracts::names::ElementType;
use core_contracts::schema::{
    ArrayRef, DepthPrior, ImagePoint, MeasurementEndpoints, PickView, SignalDecision,
};
use fiducial::{Detection, Family, GreyImage, detect, distance};
use ingestion_calibration::conditions::{Condition, JudgedType};
use ingestion_calibration::decode::{CHANNELS, decode_into};
use ingestion_calibration::focal::Corners;
use ingestion_calibration::geometry::{
    Camera, Shape, Vector, dot, length, minus, plus, triangulate, turn,
};
use ingestion_calibration::header::{Probe, probe};
use ingestion_calibration::priors::{Coverage, DepthView, depth};
use ingestion_calibration::signals::{Rules, Scene, TargetView, measurement, target, target_frame};
use ingestion_calibration::support::{QualifiedSensors, RangeBound, SensorAccuracy};
use ingestion_calibration::targets::grey;
use serde::{Deserialize, Serialize};

use crate::render::{Sheet, Shot, looking, photograph, shown, tones};

/// The millimetres in one unit of every rendered fixture's frame. No signal is told.
pub const TRUE_SCALE: f64 = 37.3;
/// The side of the printed target of the rendered fixtures as a share of the object's size.
const TARGET_SHARE: f64 = 0.4;
/// The identifier of the rendered targets.
const IDENTIFIER: u32 = 23;
/// The sizes of the object along its three axes, as shares of its size.
const PROPORTIONS: Vector = [1.0, 0.6, 0.4];
/// The sensor that the synthetic record qualifies.
pub const SENSOR: &str = "synthetic-depth-sensor";

/// Where a fixture comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Origin {
    /// Made by [`crate::render`].
    Rendered,
    /// An openly licensed photograph of `tests/fixtures/PHOTOS.json`.
    Photograph,
}

/// The two targets of a photograph, whose sides are the same.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Photo {
    /// A point inside the target that calibrates.
    pub reference: [f64; 2],
    /// A point inside each target whose side is judged.
    pub judged: Vec<[f64; 2]>,
    /// The focal length in pixels.
    pub focal_length_px: f64,
    /// The principal point, which a cut-out does not have in its middle.
    pub principal_point: [f64; 2],
}

/// One fixture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fixture {
    /// The name.
    pub name: String,
    /// The type of signal.
    pub signal: JudgedType,
    /// The family of a printed target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    /// Where it comes from.
    pub origin: Origin,
    /// The longest side of the object in millimetres.
    pub object_size_mm: f64,
    /// Whether nobody knows the size of a photographed target, so that the size above only sets the unit of the comparison.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nominal_size: bool,
    /// The number of points or readings that make up the signal.
    pub sample_count: u32,
    /// The capture conditions.
    #[serde(default)]
    pub conditions: BTreeMap<Condition, f64>,
    /// The range of the depth readings in millimetres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range_mm: Option<f64>,
    /// The share of its range by which every depth reading is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth_error: Option<f64>,
    /// The stored photographs or renders, by name in `tests/fixtures/calibration/images/`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    /// The targets of a photograph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo: Option<Photo>,
}

/// The manifest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Every fixture.
    pub fixtures: Vec<Fixture>,
}

/// The address that stands for the photograph with this number.
#[must_use]
pub const fn image(number: u8) -> ContentAddress {
    ContentAddress::from_digest([number; 32])
}

/// A box of the fixture's size, as the reference geometry, in units of the frame.
#[must_use]
pub fn reference(size_mm: f64) -> Shape {
    let half = PROPORTIONS.map(|share| share * size_mm / TRUE_SCALE / 2.0);
    let vertices = (0..8).map(|index: u8| {
        [0, 1, 2].map(|axis: usize| {
            if index >> axis & 1 == 1 {
                half[axis]
            } else {
                -half[axis]
            }
        })
    });
    let faces = [
        [0, 2, 6, 4],
        [1, 5, 7, 3],
        [0, 4, 5, 1],
        [2, 3, 7, 6],
        [0, 1, 3, 2],
        [4, 6, 7, 5],
    ];
    Shape {
        vertices: vertices.collect(),
        triangles: faces
            .iter()
            .flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]])
            .collect(),
    }
}

/// The distance at which `span` gives `wanted`, for a span that falls with the distance.
fn at_span(wanted: f64, near: f64, span: impl Fn(f64) -> f64) -> f64 {
    let [mut low, mut high] = [near, near * 1e5];
    for _ in 0..200 {
        let middle = (low * high).sqrt();
        if span(middle) > wanted {
            low = middle
        } else {
            high = middle
        }
    }
    (low * high).sqrt()
}

fn shortest(corners: &Corners) -> f64 {
    (0..4)
        .map(|index| distance(corners[index], corners[(index + 1) % 4]))
        .fold(f64::INFINITY, f64::min)
}

impl Fixture {
    fn condition(&self, condition: Condition) -> f64 {
        self.conditions.get(&condition).copied().unwrap_or(f64::NAN)
    }

    fn units(&self) -> f64 {
        self.object_size_mm / TRUE_SCALE
    }

    /// The family of the target.
    #[must_use]
    pub fn target_family(&self) -> Option<Family> {
        Family::named(self.family.as_deref()?)
    }

    /// The target of a rendered fixture and the shots that show it. It stands in the frame's plane of the first two axes, and the second photograph is taken from farther round.
    #[must_use]
    pub fn shots(&self) -> Option<(Sheet, Vec<Shot>)> {
        let sheet = Sheet::flat(
            self.target_family()?,
            IDENTIFIER,
            TARGET_SHARE * self.units(),
        );
        let tilt = self.condition(Condition::TiltDegrees);
        let apart = self.condition(Condition::ViewAngleDegrees);
        let span = self.condition(Condition::SpanPx);
        let shots = [tilt, tilt - apart]
            .into_iter()
            .enumerate()
            .map(|(index, degrees)| {
                // Large enough for a steep view of the same target, whose upright edges stay long, with its white margin.
                let side = (span / tilt.max(45.0).to_radians().cos() * 2.4).ceil() as usize;
                let centre = [side as f64 / 2.0; 2];
                let focal = 1.5 * side as f64;
                let corners = |distance: f64| {
                    sheet
                        .corners()
                        .map(|corner| looking(degrees, distance, focal, centre).project(corner))
                };
                let away = at_span(span, sheet.side, |distance| shortest(&corners(distance)));
                Shot {
                    camera: looking(degrees, away, focal, centre),
                    width: side,
                    height: side,
                    tones: tones(self.condition(Condition::Contrast)),
                    distortion: 0.0,
                    noise: 2.0,
                    seed: index as u64 + 1,
                }
            });
        Some((sheet, shots.collect()))
    }

    /// The true corners of the target in each shot, against which a detector is measured.
    #[must_use]
    pub fn true_corners(&self) -> Vec<Corners> {
        let shots = self.shots();
        shots.map_or_else(Vec::new, |(sheet, shots)| {
            shots
                .iter()
                .map(|shot| sheet.corners().map(|corner| shown(shot, corner)))
                .collect()
        })
    }

    /// Renders the images of the fixture.
    #[must_use]
    pub fn render(&self) -> Vec<GreyImage> {
        let shots = self.shots();
        shots.map_or_else(Vec::new, |(sheet, shots)| {
            shots
                .iter()
                .map(|shot| photograph(&[sheet], shot))
                .collect()
        })
    }

    /// Judges the fixture's signal. `images` are its photographs or renders, and `mark_error` moves each endpoint by that many pixels in the direction that changes the length most.
    ///
    /// # Errors
    /// Returns why the signal has no decision, such as a target that is not detected.
    pub fn judge(
        &self,
        rules: Rules<'_>,
        images: &[GreyImage],
        mark_error: f64,
    ) -> Result<Judged, String> {
        match (self.origin, self.signal) {
            (Origin::Photograph, _) => self.judge_photo(rules, images),
            (_, JudgedType::MarkedMeasurement) => Ok(self.judge_marked(rules, mark_error)),
            (_, JudgedType::PickedMeasurement) => Ok(self.judge_picked(rules, mark_error)),
            (_, JudgedType::PrintedTarget) => self.judge_target(rules, images),
            (_, JudgedType::DepthPrior) => Ok(self.judge_depth(rules)),
        }
    }

    /// The error of a dimension of the reference geometry that no signal uses, the second axis of the box.
    fn judged(&self, decision: SignalDecision) -> Judged {
        let error = match decision {
            SignalDecision::Accepted {
                millimetres_per_unit,
            } => {
                let known = PROPORTIONS[1] * self.object_size_mm;
                let extent = reference(self.object_size_mm).extent([0.0, 1.0, 0.0]);
                extent.map(|units| (units * millimetres_per_unit / known - 1.0).abs())
            }
            _ => None,
        };
        Judged { decision, error }
    }

    /// The longest side of the object, on the edge of its face that looks at the camera.
    fn edge(&self) -> [Vector; 2] {
        let half = PROPORTIONS.map(|share| share * self.units() / 2.0);
        [[-half[0], 0.0, -half[2]], [half[0], 0.0, -half[2]]]
    }

    fn judge_marked(&self, rules: Rules<'_>, mark_error: f64) -> Judged {
        let apart = self.condition(Condition::ViewAngleDegrees);
        let span = self.condition(Condition::SpanPx);
        // Marks lie anywhere in a photo, whose middle and size do not matter.
        let (focal, centre) = (4000.0, [2000.0; 2]);
        let ends = self.edge();
        let cameras = |away: f64| {
            [apart / 2.0, -apart / 2.0].map(|degrees| {
                // Both look at the middle of the measured edge, at which their angle is the stated one.
                let mut camera = looking(degrees, away, focal, centre);
                let middle = plus(ends[0], 0.5, minus(ends[1], ends[0]));
                camera.translation = minus(camera.translation, turn(&camera.rotation, middle));
                camera
            })
        };
        let shortest = |away: f64| {
            cameras(away)
                .iter()
                .map(|camera| distance(camera.project(ends[0]), camera.project(ends[1])))
                .fold(f64::INFINITY, f64::min)
        };
        let away = at_span(span, self.units(), shortest);
        let cameras = cameras(away);
        let marks = ends.map(|end| cameras.map(|camera| camera.project(end)));
        let measured = |marks: &[[[f64; 2]; 2]; 2]| {
            let ends = marks.map(|own| {
                triangulate(&[(cameras[0], own[0]), (cameras[1], own[1])]).map(|(point, _)| point)
            });
            match ends {
                [Some(a), Some(b)] => length(minus(b, a)),
                _ => f64::NAN,
            }
        };
        let mut slopes = [[[0.0; 2]; 2]; 2];
        for (end, slopes) in slopes.iter_mut().enumerate() {
            for (view, slope) in slopes.iter_mut().enumerate() {
                for (axis, slope) in slope.iter_mut().enumerate() {
                    let [mut above, mut below] = [marks, marks];
                    above[end][view][axis] += 1e-2;
                    below[end][view][axis] -= 1e-2;
                    *slope = measured(&above) - measured(&below);
                }
                let size = slope[0].hypot(slope[1]);
                *slope = slope.map(|value| value / size);
            }
        }
        let mut scene = self.scene();
        scene.cameras = cameras
            .iter()
            .enumerate()
            .map(|(index, camera)| (image(index as u8), *camera))
            .collect();
        let judged = [1.0, -1.0].map(|sense| {
            let point = |end: usize, view: usize| ImagePoint {
                image: image(view as u8),
                position: [0, 1].map(|axis| {
                    marks[end][view][axis] + sense * mark_error * slopes[end][view][axis]
                }),
            };
            let endpoints =
                MeasurementEndpoints::PosedViews([0, 1].map(|end| [point(end, 0), point(end, 1)]));
            self.judged(measurement(rules, &scene, self.object_size_mm, &endpoints))
        });
        worst(judged)
    }

    fn judge_picked(&self, rules: Rules<'_>, mark_error: f64) -> Judged {
        let ends = self.edge();
        let focal = 4000.0;
        let camera = |away: f64| {
            looking(
                self.condition(Condition::TiltDegrees),
                away,
                focal,
                [0.0; 2],
            )
        };
        let span =
            |away: f64| distance(camera(away).project(ends[0]), camera(away).project(ends[1]));
        let camera = camera(at_span(
            self.condition(Condition::SpanPx),
            self.units(),
            span,
        ));
        let shown = ends.map(|end| camera.project(end));
        let size = distance(shown[0], shown[1]);
        let along = [0, 1].map(|axis| (shown[1][axis] - shown[0][axis]) / size);
        let normal = [0.0, 0.0, 1.0];
        let judged = [1.0, -1.0].map(|sense| {
            // A pick is the place where the ray through the pointer meets the object's surface, here the face that looks at the camera.
            let points = [(shown[0], -1.0), (shown[1], 1.0)].map(|(at, end)| {
                let ray = camera
                    .ray([0, 1].map(|axis| at[axis] + end * sense * mark_error * along[axis]));
                let place = camera.place();
                plus(
                    place,
                    dot(minus(ends[0], place), normal) / dot(ray, normal),
                    ray,
                )
            });
            let view = PickView {
                rotation: camera.rotation,
                translation: camera.translation,
                focal_length_px: focal,
            };
            self.judged(measurement(
                rules,
                &self.scene(),
                self.object_size_mm,
                &MeasurementEndpoints::Object { points, view },
            ))
        });
        worst(judged)
    }

    fn scene(&self) -> Scene {
        Scene {
            object: Some(reference(self.object_size_mm)),
            ..Scene::default()
        }
    }

    fn judge_target(&self, rules: Rules<'_>, images: &[GreyImage]) -> Result<Judged, String> {
        let (_, shots) = self.shots().ok_or("the fixture has no target")?;
        let mut scene = self.scene();
        let mut views = Vec::new();
        for (index, (shot, photograph)) in shots.iter().zip(images).enumerate() {
            let found = detect(photograph).into_iter().find(|found| {
                Some(found.family) == self.target_family() && found.identifier == IDENTIFIER
            });
            let found = found.ok_or_else(|| format!("no target is found in photo {index}"))?;
            scene.cameras.insert(image(index as u8), shot.camera);
            views.push(TargetView {
                image: image(index as u8),
                corners: found.corners,
                contrast: found.contrast,
            });
        }
        let side = TARGET_SHARE * self.object_size_mm;
        Ok(self.judged(target(
            rules,
            &scene,
            self.family.as_deref().unwrap_or_default(),
            side,
            &views,
        )))
    }

    /// The depth view of a fixture whose camera looks at the object squarely, with that camera.
    #[must_use]
    pub fn depth_view(&self) -> (DepthView, Camera) {
        const SIZE: [usize; 2] = [96, 128];
        let object = reference(self.object_size_mm);
        let range = self.range_mm.unwrap_or(f64::NAN) / TRUE_SCALE;
        let [height, width] = SIZE;
        // The object fills half the width.
        let focal = 0.5 * width as f64 * range / self.units();
        let away = range + PROPORTIONS[2] * self.units() / 2.0;
        let camera = looking(0.0, away, focal, [width as f64 / 2.0, height as f64 / 2.0]);
        let share = 1.0 + self.depth_error.unwrap_or(0.0);
        let met: Vec<_> = (0..height * width)
            .map(|index| {
                object.meet(
                    camera.place(),
                    camera.ray([(index % width) as f64 + 0.5, (index / width) as f64 + 0.5]),
                )
            })
            .collect();
        // Everything behind the object is a wall at three times its range.
        let readings = met
            .iter()
            .map(|units| (units.unwrap_or(3.0 * range) * TRUE_SCALE * share / 1000.0) as f32);
        let view = DepthView {
            prior: DepthPrior {
                image: image(0),
                sensor_model: SENSOR.to_owned(),
                depth: ArrayRef {
                    address: image(9),
                    element: ElementType::F32,
                    shape: vec![height as u64, width as u64],
                },
                focal_length_px: focal,
                pose: None,
            },
            readings: readings.collect(),
            mask: Coverage {
                width,
                height,
                inside: met.iter().map(Option::is_some).collect(),
            },
        };
        (view, camera)
    }

    /// The accuracy that a qualification run on dimensions up to a little more than the object's would give a sensor with the fixture's error.
    #[must_use]
    pub fn accuracy(&self, from: f64, to: f64) -> SensorAccuracy {
        let dimension_max = 1.05 * PROPORTIONS[0].hypot(PROPORTIONS[1]) * self.object_size_mm;
        SensorAccuracy {
            sensor_model: SENSOR.to_owned(),
            surfaces: ["matt", "glossy", "dark"].map(str::to_owned).to_vec(),
            ranges: vec![RangeBound {
                from,
                to,
                bound: self.depth_error.unwrap_or(0.0).abs() * dimension_max,
                dimension_max,
            }],
        }
    }

    fn judge_depth(&self, rules: Rules<'_>) -> Judged {
        let (view, camera) = self.depth_view();
        self.judged(depth(
            rules.settings,
            rules.sensors,
            &view,
            Some(&camera),
            Some(&reference(self.object_size_mm)),
        ))
    }

    fn judge_photo(&self, rules: Rules<'_>, images: &[GreyImage]) -> Result<Judged, String> {
        let (Some(photo), [photograph]) = (&self.photo, images) else {
            return Err("the fixture has no photograph".to_owned());
        };
        let found = detect(photograph);
        let at = |point: [f64; 2]| {
            let inside = |found: &&Detection| {
                (0..4).all(|index| {
                    side_of(found.corners[index], found.corners[(index + 1) % 4], point) > 0.0
                })
            };
            found
                .iter()
                .find(inside)
                .ok_or_else(|| format!("no target is found at {point:?}"))
        };
        let reference = at(photo.reference)?;
        let view = TargetView {
            image: image(0),
            corners: reference.corners,
            contrast: reference.contrast,
        };
        // The size decides the principal point, which a cut-out has elsewhere.
        let sizes = BTreeMap::from([(image(0), photo.principal_point.map(|place| 2.0 * place))]);
        let focal = BTreeMap::from([(image(0), photo.focal_length_px)]);
        let side = self.object_size_mm;
        let cameras = match target_frame(
            rules,
            &sizes,
            &focal,
            reference.family.name(),
            side,
            &[view],
        ) {
            Ok(cameras) => cameras,
            Err(reason) => {
                return Ok(Judged {
                    decision: SignalDecision::Refused { reason },
                    error: None,
                });
            }
        };
        let camera = cameras
            .get(&image(0))
            .ok_or("the photograph has no camera")?;
        let mut most = 0.0_f64;
        for point in &photo.judged {
            // The target lies in the plane of the first two axes.
            let corners = at(*point)?.corners.map(|corner| {
                let ray = camera.ray(corner);
                plus(camera.place(), -camera.place()[2] / ray[2], ray)
            });
            let sides = (0..4).map(|index| length(minus(corners[(index + 1) % 4], corners[index])));
            most = most.max((sides.sum::<f64>() / 4.0 / side - 1.0).abs());
        }
        Ok(Judged {
            decision: SignalDecision::Accepted {
                millimetres_per_unit: 1.0,
            },
            error: Some(most),
        })
    }
}

/// Positive where `point` lies on the inner side of an edge of a clockwise outline.
fn side_of(from: [f64; 2], to: [f64; 2], point: [f64; 2]) -> f64 {
    (to[0] - from[0]) * (point[1] - from[1]) - (to[1] - from[1]) * (point[0] - from[0])
}

/// The result with the larger error, or a refusal if there is one.
fn worst([a, b]: [Judged; 2]) -> Judged {
    match (a.error, b.error) {
        (Some(first), Some(second)) if first < second => b,
        (Some(_), None) => b,
        _ => a,
    }
}

/// What became of a fixture's signal.
#[derive(Clone, Debug, PartialEq)]
pub struct Judged {
    /// The decision.
    pub decision: SignalDecision,
    /// The relative error of the known dimension under the accepted scale.
    pub error: Option<f64>,
}

/// Sensors qualified by the accuracy that the fixture's own run would give, over ranges `from` to `to`.
#[must_use]
pub fn sensors(fixture: &Fixture, from: f64, to: f64) -> QualifiedSensors {
    QualifiedSensors::of(vec![fixture.accuracy(from, to)])
}

/// Reads the images of a fixture from `images/` below `folder`.
///
/// # Errors
/// Returns why one cannot be read.
pub fn load(folder: &Path, fixture: &Fixture) -> Result<Vec<GreyImage>, String> {
    fixture
        .images
        .iter()
        .map(|name| load_grey(&folder.join("images").join(name)))
        .collect()
}

/// Reads one stored image and turns it into brightness, as the application does.
///
/// # Errors
/// Returns why it cannot be read.
pub fn load_grey(path: &Path) -> Result<GreyImage, String> {
    let shown = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    let bytes = std::fs::read(path).map_err(|error| shown(&error))?;
    let header = match probe(&bytes, true) {
        Ok(Probe::Header(header)) => header,
        Ok(Probe::Incomplete) => return Err(shown(&"no header")),
        Err(refusal) => return Err(shown(&refusal)),
    };
    let mut pixels = vec![0; CHANNELS * header.width as usize * header.height as usize];
    decode_into(&bytes, &header, &mut pixels).map_err(|error| shown(&error))?;
    grey(&pixels, header.width, header.height).map_err(|error| shown(&error))
}

/// Stores an image as a grey PNG file.
///
/// # Errors
/// Returns why it cannot be written.
pub fn save_grey(path: &Path, image: &GreyImage) -> Result<(), String> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, image.width() as u32, image.height() as u32);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::High);
    let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
    writer
        .write_image_data(image.pixels())
        .map_err(|error| error.to_string())?;
    writer.finish().map_err(|error| error.to_string())?;
    std::fs::write(path, bytes).map_err(|error| format!("{}: {error}", path.display()))
}
