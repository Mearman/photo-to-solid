//! Finds printed targets in decoded photographs.

use core_contracts::artefact::ContentAddress;
use core_contracts::schema::{ImagePoint, SignalReading};
use fiducial::{Detection, GreyImage, WrongSize};

use crate::decode::CHANNELS;

/// The brightness of decoded pixels, by the weights of ITU-R BT.601 in 256ths.
///
/// # Errors
/// Returns [`WrongSize`] if there are not [`CHANNELS`] bytes for each pixel.
pub fn grey(pixels: &[u8], width: u32, height: u32) -> Result<GreyImage, WrongSize> {
    let (whole, rest) = pixels.as_chunks::<CHANNELS>();
    if !rest.is_empty() {
        return Err(WrongSize);
    }
    let brightness = |[red, green, blue]: &[u8; CHANNELS]| {
        ((77 * u32::from(*red) + 150 * u32::from(*green) + 29 * u32::from(*blue) + 128) >> 8) as u8
    };
    GreyImage::new(
        width as usize,
        height as usize,
        whole.iter().map(brightness).collect(),
    )
}

/// Finds every target in a decoded photograph.
///
/// # Errors
/// As for [`grey`].
pub fn detect(pixels: &[u8], width: u32, height: u32) -> Result<Vec<Detection>, WrongSize> {
    Ok(fiducial::detect(&grey(pixels, width, height)?))
}

/// The signal of a detected target whose side the user declared.
#[must_use]
pub fn reading(
    image: ContentAddress,
    detection: &Detection,
    side_millimetres: f64,
) -> SignalReading {
    SignalReading::Target {
        family: detection.family.name().to_owned(),
        identifier: detection.identifier,
        side_millimetres,
        corners: detection
            .corners
            .map(|position| ImagePoint { image, position }),
        contrast: detection.contrast,
        bow_px: detection.bow,
    }
}
