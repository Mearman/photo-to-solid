//! Decodes one image into rows of red, green, and blue bytes.

use std::fmt;
use std::io::Cursor;

use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use core_contracts::names::{MemoryKind, StageKind};
use core_contracts::schema::Diagnostic;
use core_contracts::stage::{StageContext, StageError, read_all};
use orchestrator::worker::ImageDecoder;
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use crate::header::{Encoding, Header, Probe, probe};

/// The bytes of one decoded pixel.
pub const CHANNELS: usize = 3;
/// What a decoder may need besides the image itself, for tables and rows.
const OVERHEAD: u64 = 1 << 20;
/// How many rows are handed to the store at once.
const PIECE: usize = 1 << 20;

/// The memory in bytes that decoding an image holds at once: the encoded file, the pixels, and the decoder's own copy of the image where its encoding needs one.
#[must_use]
pub fn estimate(header: &Header, encoded: u64, chunk: u64) -> u64 {
    let pixels = header.pixels();
    let own = match (header.encoding, header.holds_whole) {
        // Three coefficients of two bytes for each pixel.
        (Encoding::Jpeg, true) => 6 * pixels,
        // Four bytes for each pixel, and as many for the backward references.
        (Encoding::WebP, true) => 8 * pixels,
        // One brightness and half a colour byte for each pixel, and an alpha of its own.
        (Encoding::WebP, false) => 3 * pixels,
        // Four bytes for each pixel of an interlaced file, whose passes cross the whole image.
        (Encoding::Png, true) => 4 * pixels,
        // Rows alone.
        (Encoding::Jpeg | Encoding::Png, false) => 0,
    };
    let decoded = CHANNELS as u64 * pixels;
    // The store gathers a chunk of the pixels, and holds it a second time while it is written.
    OVERHEAD + encoded + decoded + own + 2 * decoded.min(chunk)
}

/// An image whose header was sound and whose pixels are not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Corrupt(String);

impl fmt::Display for Corrupt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the image is corrupt: {}", self.0)
    }
}

impl std::error::Error for Corrupt {}

fn corrupt(error: &impl fmt::Display) -> Corrupt {
    Corrupt(error.to_string())
}

/// Lays a pixel with an alpha over white, as a viewer with a white page shows it.
fn over_white(channel: u8, alpha: u8) -> u8 {
    let [channel, alpha] = [channel, alpha].map(u32::from);
    ((channel * alpha + 255 * (255 - alpha) + 127) / 255) as u8
}

/// Turns the rows of a decoder that gives `channels` bytes for each pixel into red, green, and blue.
fn convert(from: &[u8], channels: usize, into: &mut [u8]) {
    for (pixel, out) in from
        .chunks_exact(channels)
        .zip(into.as_chunks_mut::<CHANNELS>().0)
    {
        match *pixel {
            [grey] => out.fill(grey),
            [grey, alpha] => out.fill(over_white(grey, alpha)),
            [red, green, blue] => out.copy_from_slice(&[red, green, blue]),
            [red, green, blue, alpha] => {
                out.copy_from_slice(&[red, green, blue].map(|channel| over_white(channel, alpha)))
            }
            _ => {}
        }
    }
}

fn jpeg(bytes: &[u8], header: &Header, out: &mut [u8]) -> Result<(), Corrupt> {
    let options = DecoderOptions::default()
        .set_max_width(header.width as usize)
        .set_max_height(header.height as usize)
        // Without this, the missing part of a file that is cut off comes out grey and nobody is told.
        .set_strict_mode(true)
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder.decode_headers().map_err(|error| corrupt(&error))?;
    if decoder.output_buffer_size() != Some(out.len()) {
        return Err(Corrupt(
            "its size is not the one that its header states".to_owned(),
        ));
    }
    decoder.decode_into(out).map_err(|error| corrupt(&error))
}

fn png(bytes: &[u8], header: &Header, out: &mut [u8]) -> Result<(), Corrupt> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_ignore_text_chunk(true);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|error| corrupt(&error))?;
    if reader.info().is_animated() {
        return Err(Corrupt(
            "it is an animation: save one of its frames".to_owned(),
        ));
    }
    let (kind, _) = reader.output_color_type();
    let channels = kind.samples();
    let interlaced = reader.info().interlaced;
    if interlaced {
        // Its passes cross the whole image, so it cannot be converted row by row.
        let size = channels * header.pixels() as usize;
        let mut whole = vec![0; size];
        reader
            .next_frame(&mut whole)
            .map_err(|error| corrupt(&error))?;
        convert(&whole, channels, out);
    } else {
        for row in out.chunks_exact_mut(CHANNELS * header.width as usize) {
            let decoded = reader.next_row().map_err(|error| corrupt(&error))?;
            let decoded = decoded.ok_or_else(|| Corrupt("it ends too early".to_owned()))?;
            convert(decoded.data(), channels, row);
        }
    }
    reader.finish().map_err(|error| corrupt(&error))
}

fn webp(bytes: &[u8], header: &Header, out: &mut [u8]) -> Result<(), Corrupt> {
    let mut decoder =
        image_webp::WebPDecoder::new(Cursor::new(bytes)).map_err(|error| corrupt(&error))?;
    if decoder.dimensions() != (header.width, header.height) {
        return Err(Corrupt(
            "its size is not the one that its header states".to_owned(),
        ));
    }
    if !decoder.has_alpha() {
        return decoder.read_image(out).map_err(|error| corrupt(&error));
    }
    let mut whole = vec![0; 4 * header.pixels() as usize];
    decoder
        .read_image(&mut whole)
        .map_err(|error| corrupt(&error))?;
    convert(&whole, 4, out);
    Ok(())
}

/// Decodes an image into `out`, which has [`CHANNELS`] bytes for each of the header's pixels.
///
/// # Errors
/// Returns [`Corrupt`] if the pixels cannot be decoded in full.
pub fn decode_into(bytes: &[u8], header: &Header, out: &mut [u8]) -> Result<(), Corrupt> {
    match header.encoding {
        Encoding::Jpeg => jpeg(bytes, header, out),
        Encoding::Png => png(bytes, header, out),
        Encoding::WebP => webp(bytes, header, out),
    }
}

/// The image decoder of the application. Its payload is [`CHANNELS`] bytes for each pixel, row by row from the top left as the file stores them: a note in the metadata that a viewer should turn the image does not turn it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Decoder;

fn diagnosed(image: ContentAddress, reason: String) -> StageError {
    StageError::Diagnosed(Diagnostic {
        stage: StageKind::Ingestion,
        reason,
        subject: Some(image.to_string()),
    })
}

impl ImageDecoder for Decoder {
    fn decode<'a>(
        &'a self,
        context: &'a dyn StageContext,
        image: ContentAddress,
    ) -> LocalFuture<'a, Result<ContentAddress, StageError>> {
        Box::pin(async move {
            let size = context.size(image).await?;
            let start = context.read_chunk(image, 0).await?;
            let start = start.ok_or_else(|| diagnosed(image, "the image is empty".to_owned()))?;
            // The stage has read the header already. One that goes on after the first chunk is read again below, with the whole file.
            let early = probe(&start, start.len() as u64 == size)
                .map_err(|refusal| diagnosed(image, refusal.to_string()))?;
            // The estimate has room for the file once.
            drop(start);
            let whole;
            let header = match early {
                Probe::Header(header) => {
                    // Asked for in one piece, so that a refusal names all that the image needs and nothing is held while the host decides.
                    let needed = estimate(&header, size, context.chunk_size());
                    drop(context.allocate(MemoryKind::Heap, needed)?);
                    whole = read_all(context, image).await?;
                    header
                }
                Probe::Incomplete => {
                    drop(context.allocate(MemoryKind::Heap, size)?);
                    whole = read_all(context, image).await?;
                    match probe(&whole, true) {
                        Ok(Probe::Header(header)) => {
                            let needed = estimate(&header, size, context.chunk_size());
                            drop(context.allocate(MemoryKind::Heap, needed)?);
                            header
                        }
                        Ok(Probe::Incomplete) => {
                            return Err(diagnosed(
                                image,
                                "the image ends before its header does".to_owned(),
                            ));
                        }
                        Err(refusal) => return Err(diagnosed(image, refusal.to_string())),
                    }
                }
            };
            let mut pixels =
                context.allocate(MemoryKind::Heap, CHANNELS as u64 * header.pixels())?;
            let Some(out) = pixels.bytes() else {
                return Err(StageError::AllocationFailed {
                    requested: CHANNELS as u64 * header.pixels(),
                });
            };
            decode_into(&whole, &header, out)
                .map_err(|error| diagnosed(image, error.to_string()))?;
            drop(whole);
            let mut writer = context.create().await?;
            for piece in out.chunks(PIECE) {
                writer.append(piece).await?;
            }
            writer.finish().await
        })
    }
}
