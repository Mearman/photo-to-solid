//! Reads the focal length and the distance to the subject from an image's Exif metadata (`A-046`).
//!
//! Neither sets a scale. The focal length serves pose recovery, and both decide only how the image is marked.

use crate::header::{Encoding, Header};

/// What the metadata gives.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LensMetadata {
    /// The focal length in pixels.
    pub focal_length_px: Option<f64>,
    /// The distance to the subject in metres.
    pub subject_distance_m: Option<f64>,
}

/// The diagonal of the film frame in millimetres to which a focal length "in 35 mm film" refers.
const FILM_DIAGONAL: f64 = 43.266_615_305_567_87;

const EXIF_FOLDER: u16 = 0x8769;
const SUBJECT_DISTANCE: u16 = 0x9206;
const FOCAL_LENGTH: u16 = 0x920A;
const PLANE_X_RESOLUTION: u16 = 0xA20E;
const PLANE_RESOLUTION_UNIT: u16 = 0xA210;
const PIXEL_X_DIMENSION: u16 = 0xA002;
const FOCAL_LENGTH_35MM: u16 = 0xA405;

/// A TIFF structure, in which Exif stores its fields.
struct Tiff<'a> {
    bytes: &'a [u8],
    little: bool,
}

impl<'a> Tiff<'a> {
    fn open(bytes: &'a [u8]) -> Option<Self> {
        let little = match bytes.get(..4)? {
            b"II*\0" => true,
            b"MM\0*" => false,
            _ => return None,
        };
        Some(Self { bytes, little })
    }

    fn short(&self, at: usize) -> Option<u16> {
        let bytes = self.bytes.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if self.little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    }

    fn long(&self, at: usize) -> Option<u32> {
        let bytes = self.bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }

    /// The numeric value of the entry with `tag` in the folder at `folder`.
    fn value(&self, folder: usize, tag: u16) -> Option<f64> {
        let entries = usize::from(self.short(folder)?);
        let mut places = (0..entries).map(|index| folder + 2 + 12 * index);
        let entry = places.find(|at| self.short(*at) == Some(tag))?;
        let value = entry + 8;
        match self.short(entry + 2)? {
            3 => self.short(value).map(f64::from),
            4 => self.long(value).map(f64::from),
            5 => {
                let at = self.long(value)? as usize;
                let [over, under] = [self.long(at)?, self.long(at.checked_add(4)?)?];
                (under != 0).then(|| f64::from(over) / f64::from(under))
            }
            _ => None,
        }
    }
}

/// Finds the Exif block of an image.
fn exif(bytes: &[u8], encoding: Encoding) -> Option<&[u8]> {
    let word = |at: usize, big: bool| {
        let bytes = bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if big {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        } as usize)
    };
    match encoding {
        Encoding::Jpeg => {
            let mut at = 2;
            while let [0xFF, marker, high, low] = *bytes.get(at..at + 4)? {
                if marker == 0xDA {
                    return None;
                }
                let end = at + 2 + usize::from(u16::from_be_bytes([high, low]));
                let body = bytes.get(at + 4..end);
                if marker == 0xE1
                    && let Some(found) = body.and_then(|body| body.strip_prefix(b"Exif\0\0"))
                {
                    return Some(found);
                }
                at = end;
            }
            None
        }
        Encoding::Png => {
            let mut at = 8;
            loop {
                let length = word(at, true)?;
                let body = at + 8;
                let end = body.checked_add(length)?;
                if bytes.get(at + 4..body)? == b"eXIf" {
                    return bytes.get(body..end);
                }
                at = end.checked_add(4)?;
            }
        }
        Encoding::WebP => {
            let mut at = 12;
            loop {
                let length = word(at + 4, false)?;
                let body = at + 8;
                let end = body.checked_add(length)?;
                if bytes.get(at..at + 4)? == b"EXIF" {
                    let found = bytes.get(body..end)?;
                    // Some writers keep the prefix that only JPEG needs.
                    return Some(found.strip_prefix(b"Exif\0\0").unwrap_or(found));
                }
                at = end.checked_add(length % 2)?;
            }
        }
    }
}

/// Reads the lens metadata of an image. A field that is missing, zero, or unusable is left out.
#[must_use]
pub fn read(bytes: &[u8], header: &Header) -> LensMetadata {
    let Some(tiff) = exif(bytes, header.encoding).and_then(Tiff::open) else {
        return LensMetadata::default();
    };
    let field = |tag: u16| {
        let folder = tiff.value(tiff.long(4)? as usize, EXIF_FOLDER)?;
        tiff.value(folder as usize, tag)
            .filter(|value| value.is_finite() && *value > 0.0)
    };
    // The resolution is that of the image as the camera wrote it. One that was made smaller, or turned, since then no longer has that width, and only the film equivalent holds for it.
    let original = field(PIXEL_X_DIMENSION).is_none_or(|width| width == f64::from(header.width));
    let by_plane = || {
        let millimetres = match field(PLANE_RESOLUTION_UNIT)? as u32 {
            2 => 25.4,
            3 => 10.0,
            4 => 1.0,
            _ => return None,
        };
        Some(field(FOCAL_LENGTH)? * field(PLANE_X_RESOLUTION)? / millimetres)
    };
    let by_film = || {
        Some(
            field(FOCAL_LENGTH_35MM)? * f64::from(header.width).hypot(f64::from(header.height))
                / FILM_DIAGONAL,
        )
    };
    // An infinite distance is stored as the greatest numerator, and says nothing.
    let distance = field(SUBJECT_DISTANCE).filter(|distance| *distance < f64::from(u32::MAX));
    LensMetadata {
        focal_length_px: original.then(by_plane).flatten().or_else(by_film),
        subject_distance_m: distance,
    }
}
