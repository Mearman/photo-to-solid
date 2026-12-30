//! Reads the raw frames of ARKit and ARCore into the depth and pose of a prior (`A-038`).
//!
//! The bridges of the shells only copy a live frame into a [`RawFrame`]. Every conversion happens here, so that no shell holds geometry (`A-025`). Both interfaces give a camera that looks along its negative z axis with y up, and a pose from the camera to the world. The core's camera has y down and z forward, and its pose turns the world into the camera.

/// Which interface gave a frame, which decides the formats of its depth and pose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interface {
    /// Depth as little-endian `f32` metres, and the camera-to-world transform as 16 numbers, column by column.
    ArKit,
    /// Depth as little-endian `u16` millimetres, and the pose as a translation and a quaternion (x, y, z, w).
    ArCore,
}

/// A frame as a bridge copies it.
#[derive(Clone, Debug, PartialEq)]
pub struct RawFrame {
    /// The interface.
    pub interface: Interface,
    /// The model that the operating system names.
    pub sensor_model: String,
    /// The size of the depth image in readings.
    pub depth_size: [usize; 2],
    /// The size of the camera image in pixels, which the intrinsics refer to.
    pub image_size: [usize; 2],
    /// The focal lengths and principal point, `fx, fy, cx, cy`, in pixels of the camera image.
    pub intrinsics: [f64; 4],
    /// The readings, row by row without padding.
    pub depth: Vec<u8>,
    /// The pose in the interface's format.
    pub pose: Vec<f64>,
}

/// What the core reads from a frame.
#[derive(Clone, Debug, PartialEq)]
pub struct SensorView {
    /// The model that the operating system names.
    pub sensor_model: String,
    /// One reading in metres along the optical axis, row by row. Zero marks an unmeasured one.
    pub depth: Vec<f32>,
    /// The focal length of the depth image in pixels.
    pub depth_focal_px: f64,
    /// The rotation from the sensor's world to the camera, row by row.
    pub rotation: [[f64; 3]; 3],
    /// The translation from the sensor's world to the camera, in metres.
    pub translation: [f64; 3],
    /// The focal length of the camera image in pixels.
    pub image_focal_px: f64,
    /// The principal point of the camera image in pixels.
    pub principal_point: [f64; 2],
}

/// Reads a frame.
///
/// # Errors
/// Returns what is wrong with a frame whose depth or pose has another length than its format and size state, or whose intrinsics or pose are not finite.
pub fn read(frame: &RawFrame) -> Result<SensorView, String> {
    let [width, height] = frame.depth_size;
    let readings = width
        .checked_mul(height)
        .filter(|readings| *readings > 0)
        .ok_or("the depth image has no size")?;
    let (stated, numbers) = match frame.interface {
        Interface::ArKit => (4, 16),
        Interface::ArCore => (2, 7),
    };
    if Some(frame.depth.len()) != readings.checked_mul(stated) {
        return Err("the depth has another length than its size".to_owned());
    }
    if frame.pose.len() != numbers {
        return Err("the pose has another length than its interface gives".to_owned());
    }
    let [fx, fy, cx, cy] = frame.intrinsics;
    let finite = frame.intrinsics.iter().chain(&frame.pose);
    if !finite.copied().all(f64::is_finite) || fx <= 0.0 || fy <= 0.0 || frame.image_size[0] == 0 {
        return Err("the intrinsics or the pose are not usable".to_owned());
    }
    let depth = match frame.interface {
        Interface::ArKit => frame
            .depth
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| f32::from_le_bytes(*bytes))
            .map(|value| {
                if value.is_finite() && value > 0.0 {
                    value
                } else {
                    0.0
                }
            })
            .collect(),
        Interface::ArCore => frame
            .depth
            .as_chunks::<2>()
            .0
            .iter()
            .map(|bytes| f32::from(u16::from_le_bytes(*bytes)) / 1000.0)
            .collect(),
    };
    // The camera's axes in the world, which are the columns of the camera-to-world rotation, and its place.
    let (axes, place) = match frame.interface {
        Interface::ArKit => {
            let p = &frame.pose;
            (
                [[p[0], p[1], p[2]], [p[4], p[5], p[6]], [p[8], p[9], p[10]]],
                [p[12], p[13], p[14]],
            )
        }
        Interface::ArCore => {
            let p = &frame.pose;
            (axes_of([p[3], p[4], p[5], p[6]])?, [p[0], p[1], p[2]])
        }
    };
    let [right, up, back] = axes;
    let rotation = [right, up.map(|value| -value), back.map(|value| -value)];
    let translation =
        rotation.map(|row| -(row[0] * place[0] + row[1] * place[1] + row[2] * place[2]));
    let image_focal_px = f64::midpoint(fx, fy);
    Ok(SensorView {
        sensor_model: frame.sensor_model.clone(),
        depth,
        depth_focal_px: image_focal_px * width as f64 / frame.image_size[0] as f64,
        rotation,
        translation,
        image_focal_px,
        principal_point: [cx, cy],
    })
}

/// The camera's axes in the world for the rotation that a quaternion (x, y, z, w) gives.
fn axes_of([x, y, z, w]: [f64; 4]) -> Result<[[f64; 3]; 3], String> {
    let square = x * x + y * y + z * z + w * w;
    if square < f64::EPSILON {
        return Err("the pose holds no rotation".to_owned());
    }
    let s = 2.0 / square;
    Ok([
        [
            1.0 - s * (y * y + z * z),
            s * (x * y + z * w),
            s * (x * z - y * w),
        ],
        [
            s * (x * y - z * w),
            1.0 - s * (x * x + z * z),
            s * (y * z + x * w),
        ],
        [
            s * (x * z + y * w),
            s * (y * z - x * w),
            1.0 - s * (x * x + y * y),
        ],
    ])
}
