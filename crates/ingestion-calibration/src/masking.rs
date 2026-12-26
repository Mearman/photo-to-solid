//! Runs any segmenter on a scaled copy of an image, and brings its mask back to the image's own size.

use core_contracts::artefact::{ArtefactRef, ContentAddress};
use core_contracts::component::{Segmenter, SegmenterImage};
use core_contracts::names::ElementType;
use core_contracts::schema::{ArrayRef, Click, Mask, RawInput};
use core_contracts::stage::{StageContext, StageError, read_artefact, write_artefact};

use crate::decode::CHANNELS;

/// The longest side in pixels of the copy that a segmenter gets. A mask's edge matters to a pixel or two of the photograph, and the copy bounds the memory of every segmenter alike.
pub const WORKING_SIDE: u32 = 1024;

/// The size of the copy of an image.
#[must_use]
pub fn working_size(width: u32, height: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= WORKING_SIDE {
        return (width, height);
    }
    let shrink =
        |side: u32| (u64::from(side) * u64::from(WORKING_SIDE) / u64::from(longest)).max(1) as u32;
    (shrink(width), shrink(height))
}

/// Reads a stored payload from front to back, chunk by chunk.
pub(crate) struct Rows<'a> {
    context: &'a dyn StageContext,
    address: ContentAddress,
    next: u64,
    held: Vec<u8>,
    from: usize,
}

impl<'a> Rows<'a> {
    pub(crate) const fn new(context: &'a dyn StageContext, address: ContentAddress) -> Self {
        Self {
            context,
            address,
            next: 0,
            held: Vec::new(),
            from: 0,
        }
    }

    /// The next `length` bytes.
    pub(crate) async fn take(&mut self, length: usize) -> Result<&[u8], StageError> {
        while self.held.len() - self.from < length {
            let chunk = self.context.read_chunk(self.address, self.next).await?;
            let chunk = chunk
                .ok_or_else(|| StageError::Artefact(format!("{} ends too early", self.address)))?;
            self.held.drain(..self.from);
            self.from = 0;
            self.held.extend_from_slice(&chunk);
            self.next += 1;
        }
        let row = &self.held[self.from..self.from + length];
        self.from += length;
        Ok(row)
    }
}

/// The pixels of the source that one pixel of the copy covers along one axis.
fn covered(place: u32, copy: u32, source: u32) -> std::ops::Range<usize> {
    let edge = |place: u32| (u64::from(place) * u64::from(source) / u64::from(copy)) as usize;
    edge(place)..edge(place + 1).max(edge(place) + 1)
}

/// Writes the copy of the decoded image at `pixels`, each pixel the mean of those that it covers.
async fn shrink(
    context: &dyn StageContext,
    pixels: ContentAddress,
    raw: &RawInput,
) -> Result<ArrayRef, StageError> {
    let (width, height) = working_size(raw.width, raw.height);
    let shape = vec![u64::from(height), u64::from(width), CHANNELS as u64];
    let array = |address| ArrayRef {
        address,
        element: ElementType::U8,
        shape,
    };
    if (width, height) == (raw.width, raw.height) {
        return Ok(array(pixels));
    }
    let mut rows = Rows::new(context, pixels);
    let mut writer = context.create().await?;
    for row in 0..height {
        let mut sums = vec![0_u64; width as usize * CHANNELS];
        let lines = covered(row, height, raw.height).len() as u64;
        for _ in 0..lines {
            let line = rows.take(raw.width as usize * CHANNELS).await?;
            for (column, sums) in (0..width).zip(sums.as_chunks_mut::<CHANNELS>().0) {
                let columns = covered(column, width, raw.width);
                let count = columns.len() as u64;
                for (channel, sum) in sums.iter_mut().enumerate() {
                    let values = columns
                        .clone()
                        .map(|at| u64::from(line[at * CHANNELS + channel]));
                    // The columns of a row may differ in number by one, so each row's mean is taken in 256ths.
                    *sum += values.sum::<u64>() * 256 / count;
                }
            }
        }
        let line: Vec<u8> = sums
            .iter()
            .map(|sum| ((sum / lines + 128) / 256).min(255) as u8)
            .collect();
        writer.append(&line).await?;
    }
    Ok(array(writer.finish().await?))
}

/// Writes `mask`, which has the size of the copy, at the size of the image.
async fn enlarge(
    context: &dyn StageContext,
    mask: Mask,
    raw: &RawInput,
) -> Result<Mask, StageError> {
    let (width, height) = working_size(raw.width, raw.height);
    let expected = [u64::from(height), u64::from(width)];
    if mask.image != raw.image
        || mask.coverage.element != ElementType::U8
        || mask.coverage.shape != expected
    {
        return Err(StageError::Artefact(
            "the segmenter gave a mask of another image or size".to_owned(),
        ));
    }
    if (width, height) == (raw.width, raw.height) {
        return Ok(mask);
    }
    let mut rows = Rows::new(context, mask.coverage.address);
    let mut writer = context.create().await?;
    for row in 0..height {
        let line = rows.take(width as usize).await?;
        let mut whole = Vec::with_capacity(raw.width as usize);
        for column in 0..width {
            let covered = covered(column, width, raw.width).len();
            whole.extend(std::iter::repeat_n(line[column as usize], covered));
        }
        for _ in covered(row, height, raw.height) {
            writer.append(&whole).await?;
        }
    }
    let coverage = ArrayRef {
        address: writer.finish().await?,
        element: ElementType::U8,
        shape: vec![u64::from(raw.height), u64::from(raw.width)],
    };
    Ok(Mask {
        image: raw.image,
        coverage,
    })
}

/// Masks one image whose decoded pixels are at `pixels`. The segmenter gets those of `clicks` that lie on this image, moved to their places on the copy.
///
/// # Errors
/// Returns the segmenter's error, the store's refusal, or [`StageError::Artefact`] for a click outside its image or a mask that is not of the copy.
pub async fn mask(
    context: &dyn StageContext,
    segmenter: &dyn Segmenter,
    image: ArtefactRef<RawInput>,
    raw: &RawInput,
    pixels: ContentAddress,
    clicks: &[Click],
) -> Result<ArtefactRef<Mask>, StageError> {
    let copy = shrink(context, pixels, raw).await?;
    let (width, height) = working_size(raw.width, raw.height);
    let scale = [
        f64::from(width) / f64::from(raw.width),
        f64::from(height) / f64::from(raw.height),
    ];
    let mut own = Vec::new();
    for click in clicks.iter().filter(|click| click.point.image == raw.image) {
        let [x, y] = click.point.position;
        let inside =
            (0.0..=f64::from(raw.width)).contains(&x) && (0.0..=f64::from(raw.height)).contains(&y);
        if !inside {
            return Err(StageError::Artefact(format!(
                "a click at ({x}, {y}) is outside {}",
                raw.display_name
            )));
        }
        let mut click = click.clone();
        // Pixel centres lie at halves in both, so one factor moves every point.
        click.point.position = [x * scale[0], y * scale[1]];
        own.push(click);
    }
    let image = SegmenterImage {
        image,
        pixels: copy,
    };
    let given = segmenter.segment(context, &image, &own).await?;
    let given = read_artefact(context, given).await?;
    let whole = enlarge(context, given, raw).await?;
    write_artefact(context, &whole).await
}
