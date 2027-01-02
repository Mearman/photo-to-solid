//! Reads what an image's header states, before anything is allocated for its pixels (`A-022`).

use std::fmt;

/// An accepted encoding (`A-163`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Encoding {
    /// JPEG.
    Jpeg,
    /// PNG.
    Png,
    /// WebP.
    WebP,
}

impl Encoding {
    /// Every accepted encoding.
    pub const ALL: [Self; 3] = [Self::Jpeg, Self::Png, Self::WebP];
}

/// What a header states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// The encoding.
    pub encoding: Encoding,
    /// The width in pixels, never zero.
    pub width: u32,
    /// The height in pixels, never zero.
    pub height: u32,
    /// Whether decoding holds the whole image in a second form, as those of a progressive JPEG, an interlaced PNG, and a lossless WebP do.
    pub holds_whole: bool,
}

impl Header {
    /// The number of pixels.
    #[must_use]
    pub const fn pixels(&self) -> u64 {
        self.width as u64 * self.height as u64
    }
}

/// Why an image is refused by its header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The bytes are of no known encoding.
    Unrecognised,
    /// The encoding is known, and not accepted.
    Unsupported(&'static str),
    /// The header is damaged, or states no usable size.
    Unreadable(&'static str),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const CONVERT: &str = "convert the file to JPEG, PNG, or WebP";
        match self {
            Self::Unrecognised => write!(f, "this is no image that can be read: {CONVERT}"),
            Self::Unsupported(name) => write!(f, "{name} images are not supported: {CONVERT}"),
            Self::Unreadable(reason) => write!(f, "the image cannot be read: {reason}"),
        }
    }
}

/// What the first bytes of a file show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Probe {
    /// The header.
    Header(Header),
    /// The header goes on after these bytes.
    Incomplete,
}

const CUT_OFF: Refusal = Refusal::Unreadable("it ends before its header does");

fn number<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn big16(bytes: &[u8], at: usize) -> Option<u32> {
    number(bytes, at).map(|value| u32::from(u16::from_be_bytes(value)))
}

fn little16(bytes: &[u8], at: usize) -> Option<u32> {
    number(bytes, at).map(|value| u32::from(u16::from_le_bytes(value)))
}

fn little24(bytes: &[u8], at: usize) -> Option<u32> {
    let [a, b, c] = number(bytes, at)?;
    Some(u32::from_le_bytes([a, b, c, 0]))
}

fn sized(encoding: Encoding, width: u32, height: u32, holds_whole: bool) -> Result<Probe, Refusal> {
    if width == 0 || height == 0 {
        return Err(Refusal::Unreadable("its header states no size"));
    }
    Ok(Probe::Header(Header {
        encoding,
        width,
        height,
        holds_whole,
    }))
}

/// Reads the header at the start of a file, of which `bytes` are the first. `whole` states that there are no more.
///
/// # Errors
/// Returns why the image is refused.
pub fn probe(bytes: &[u8], whole: bool) -> Result<Probe, Refusal> {
    let found = if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        jpeg(bytes)?
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(bytes)?
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12).is_none_or(|kind| kind == b"WEBP") {
        webp(bytes)?
    } else {
        // The longest signature below ends at the twelfth byte.
        if bytes.len() < 12 && !whole {
            return Ok(Probe::Incomplete);
        }
        return Err(foreign(bytes));
    };
    if found == Probe::Incomplete && whole {
        return Err(CUT_OFF);
    }
    Ok(found)
}

/// Names an encoding that is not accepted, so that the user knows what to convert.
fn foreign(bytes: &[u8]) -> Refusal {
    let brand = (bytes.get(4..8) == Some(b"ftyp"))
        .then(|| bytes.get(8..12))
        .flatten();
    match brand {
        Some(b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"mif1" | b"msf1") => {
            return Refusal::Unsupported("HEIC");
        }
        Some(b"avif" | b"avis") => return Refusal::Unsupported("AVIF"),
        _ => {}
    }
    let known: [(&[u8], &str); 6] = [
        (b"GIF8", "GIF"),
        (b"BM", "BMP"),
        (b"II*\0", "TIFF"),
        (b"MM\0*", "TIFF"),
        (b"\0\0\0\x0cJXL ", "JPEG XL"),
        (&[0xFF, 0x0A], "JPEG XL"),
    ];
    let mut known = known.into_iter();
    known
        .find(|(start, _)| bytes.starts_with(start))
        .map_or(Refusal::Unrecognised, |(_, name)| {
            Refusal::Unsupported(name)
        })
}

/// ITU-T T.81, B.1.1 and B.2.2: segments follow one another until the frame header.
fn jpeg(bytes: &[u8]) -> Result<Probe, Refusal> {
    let mut at = 2;
    loop {
        let (Some(0xFF), Some(marker)) = (bytes.get(at), bytes.get(at + 1)) else {
            return match bytes.get(at) {
                None | Some(0xFF) => Ok(Probe::Incomplete),
                Some(_) => Err(Refusal::Unreadable("its segments are damaged")),
            };
        };
        match marker {
            // A marker may be preceded by any number of fill bytes.
            0xFF => at += 1,
            0x01 | 0xD0..=0xD8 => at += 2,
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                let (Some(height), Some(width)) = (big16(bytes, at + 5), big16(bytes, at + 7))
                else {
                    return Ok(Probe::Incomplete);
                };
                if !matches!(marker, 0xC0..=0xC2) {
                    return Err(Refusal::Unsupported("lossless and arithmetic-coded JPEG"));
                }
                return sized(Encoding::Jpeg, width, height, *marker == 0xC2);
            }
            0xD9 | 0xDA => return Err(Refusal::Unreadable("it has no frame header")),
            _ => {
                let Some(length) = big16(bytes, at + 2) else {
                    return Ok(Probe::Incomplete);
                };
                if length < 2 {
                    return Err(Refusal::Unreadable("its segments are damaged"));
                }
                at += 2 + length as usize;
            }
        }
    }
}

/// PNG, third edition, 11.2.1: the image header is the first chunk.
fn png(bytes: &[u8]) -> Result<Probe, Refusal> {
    let Some(kind) = bytes.get(12..16) else {
        return Ok(Probe::Incomplete);
    };
    if kind != b"IHDR" {
        return Err(Refusal::Unreadable("its first chunk is no header"));
    }
    let (Some(width), Some(height), Some(interlace)) =
        (number(bytes, 16), number(bytes, 20), bytes.get(28))
    else {
        return Ok(Probe::Incomplete);
    };
    sized(
        Encoding::Png,
        u32::from_be_bytes(width),
        u32::from_be_bytes(height),
        *interlace != 0,
    )
}

/// RFC 9649, 2.5 to 2.7: a simple file has one frame header, and an extended one a canvas before it.
fn webp(bytes: &[u8]) -> Result<Probe, Refusal> {
    let mut canvas = None;
    let mut at = 12;
    loop {
        let (Some(kind), Some(length)) = (bytes.get(at..at + 4), number(bytes, at + 4)) else {
            return Ok(Probe::Incomplete);
        };
        let body = at + 8;
        let frame = match kind {
            b"VP8X" => {
                let (Some(flags), Some(width), Some(height)) = (
                    bytes.get(body),
                    little24(bytes, body + 4),
                    little24(bytes, body + 7),
                ) else {
                    return Ok(Probe::Incomplete);
                };
                if flags & 0b10 != 0 {
                    return Err(Refusal::Unsupported("animated WebP"));
                }
                canvas = Some((width + 1, height + 1));
                None
            }
            b"VP8 " => {
                let (Some(start), Some(width), Some(height)) = (
                    bytes.get(body + 3..body + 6),
                    little16(bytes, body + 6),
                    little16(bytes, body + 8),
                ) else {
                    return Ok(Probe::Incomplete);
                };
                if start != [0x9D, 0x01, 0x2A] {
                    return Err(Refusal::Unreadable("its frame header is damaged"));
                }
                Some((width & 0x3FFF, height & 0x3FFF, false))
            }
            b"VP8L" => {
                let (Some(signature), Some(bits)) = (bytes.get(body), number(bytes, body + 1))
                else {
                    return Ok(Probe::Incomplete);
                };
                if *signature != 0x2F {
                    return Err(Refusal::Unreadable("its frame header is damaged"));
                }
                let bits = u32::from_le_bytes(bits);
                Some(((bits & 0x3FFF) + 1, (bits >> 14 & 0x3FFF) + 1, true))
            }
            _ => None,
        };
        if let Some((width, height, lossless)) = frame {
            if canvas.is_some_and(|canvas| canvas != (width, height)) {
                return Err(Refusal::Unreadable(
                    "its canvas and its frame differ in size",
                ));
            }
            return sized(Encoding::WebP, width, height, lossless);
        }
        // Chunks are padded to an even length.
        let length = u32::from_le_bytes(length) as usize;
        at = body.saturating_add(length).saturating_add(length % 2);
    }
}
