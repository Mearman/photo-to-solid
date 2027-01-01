//! Photographs as a mobile shell shows them for marking. The application decodes them itself, so what the user marks is what the stages read (`A-025`).

use ingestion_calibration::decode::{CHANNELS, decode_into};
use ingestion_calibration::header::{Probe, probe};
use ingestion_calibration::masking::working_size;

/// The bytes before the pixels of a BMP file: its own header and the one of the image.
const HEADERS: u32 = 54;

/// A small copy of a photograph as a BMP file, which every platform shows without a decoder of photographs.
///
/// # Errors
/// Returns that the photograph cannot be read or has more than `pixels_max` pixels.
pub fn preview(file: &[u8], pixels_max: u64) -> Result<Vec<u8>, String> {
    let unreadable = || "the photograph cannot be read".to_owned();
    let Ok(Probe::Header(header)) = probe(file, true) else {
        return Err(unreadable());
    };
    if header.pixels() > pixels_max {
        return Err("the photograph has too many pixels".to_owned());
    }
    let length = usize::try_from(header.pixels()).map_err(|_| unreadable())? * CHANNELS;
    let mut pixels = vec![0; length];
    decode_into(file, &header, &mut pixels).map_err(|_| unreadable())?;
    let (width, height) = working_size(header.width, header.height);
    let source = |place: u32, copy: u32, whole: u32| {
        (u64::from(place) * u64::from(whole) / u64::from(copy)) as usize
    };
    Ok(bitmap([width, height], |x, y| {
        let row = source(y, height, header.height) * header.width as usize;
        let at = (row + source(x, width, header.width)) * CHANNELS;
        [pixels[at], pixels[at + 1], pixels[at + 2]]
    }))
}

/// A BMP file of an image with these colours.
pub(crate) fn bitmap(
    [width, height]: [u32; 2],
    colour: impl Fn(u32, u32) -> [u8; CHANNELS],
) -> Vec<u8> {
    // Each row fills whole words.
    let row = (width as usize * CHANNELS).next_multiple_of(4);
    let size = row as u32 * height;
    let mut out = Vec::with_capacity(HEADERS as usize + size as usize);
    out.extend(b"BM");
    for number in [HEADERS + size, 0, HEADERS, 40, width, height] {
        out.extend(number.to_le_bytes());
    }
    // One plane of 24 bits.
    out.extend([1, 0, 24, 0]);
    for number in [0, size, 0, 0, 0, 0] {
        out.extend(u32::to_le_bytes(number));
    }
    // The format starts with the lowest row, and with blue.
    for y in (0..height).rev() {
        let start = out.len();
        for x in 0..width {
            let [red, green, blue] = colour(x, y);
            out.extend([blue, green, red]);
        }
        out.resize(start + row, 0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preview_holds_the_pixels_of_the_photograph() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/marker");
        let file = std::fs::read(format!("{folder}/marker.png")).unwrap();
        let Ok(Probe::Header(header)) = probe(&file, true) else {
            panic!("the photograph has no header");
        };
        let mut pixels = vec![0; header.pixels() as usize * CHANNELS];
        decode_into(&file, &header, &mut pixels).unwrap();
        let shown = preview(&file, header.pixels()).unwrap();
        let number = |at: usize| u32::from_le_bytes(shown[at..at + 4].try_into().unwrap());
        let (width, height) = working_size(header.width, header.height);
        assert_eq!([number(18), number(22)], [width, height]);
        assert_eq!(number(2) as usize, shown.len());
        // The first pixel of the photograph is the first of the last row.
        let row = (width as usize * CHANNELS).next_multiple_of(4);
        let first = &shown[54 + (height as usize - 1) * row..][..3];
        assert_eq!([first[2], first[1], first[0]], pixels[..3]);
        assert!(preview(&file, header.pixels() - 1).is_err());
    }
}
