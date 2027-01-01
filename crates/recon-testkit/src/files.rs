//! Photographs as files, with what a camera writes into them.

/// The focal length in pixels that a file states for this one in 35 mm film.
#[must_use]
pub fn focal(film: u16, [width, height]: [usize; 2]) -> f64 {
    f64::from(film) * (width as f64).hypot(height as f64) / 43.266_615_305_567_87
}

/// A PNG file of a photograph in three colours, with its focal length in 35 mm film where one is given.
///
/// # Errors
/// Returns why the pixels do not make a file of that size.
pub fn png(
    pixels: &[u8],
    [width, height]: [usize; 2],
    film: Option<u16>,
) -> Result<Vec<u8>, png::EncodingError> {
    let mut file = Vec::new();
    let mut info = png::Info::with_size(width as u32, height as u32);
    info.color_type = png::ColorType::Rgb;
    info.bit_depth = png::BitDepth::Eight;
    if let Some(film) = film {
        // A TIFF header, one directory that points to the lens directory, and in that one the focal length in 35 mm film.
        let mut tiff = b"II\x2a\0\x08\0\0\0".to_vec();
        let entry = |tag: u16, kind: u16, value: u32| {
            [
                tag.to_le_bytes().as_slice(),
                &kind.to_le_bytes(),
                &1_u32.to_le_bytes(),
                &value.to_le_bytes(),
            ]
            .concat()
        };
        tiff.extend([1, 0]);
        tiff.extend(entry(0x8769, 4, 26));
        tiff.extend([0; 4]);
        tiff.extend([1, 0]);
        tiff.extend(entry(0xA405, 3, u32::from(film)));
        tiff.extend([0; 4]);
        info.exif_metadata = Some(tiff.into());
    }
    let encoder = png::Encoder::with_info(&mut file, info)?;
    let mut writer = encoder.write_header()?;
    writer.write_image_data(pixels)?;
    writer.finish()?;
    Ok(file)
}

/// Makes something of each item, as many at a time as the machine has processors, and gives the results in the order of the items.
///
/// # Errors
/// Returns the reason of the first item, in their order, for which `make` fails.
pub fn abreast<Item: Sync, Made: Send>(
    items: &[Item],
    make: impl Fn(&Item) -> Result<Made, String> + Sync,
) -> Result<Vec<Made>, String> {
    let workers = std::thread::available_parallelism().map_or(1, usize::from);
    let make = &make;
    let mut made: Vec<(usize, Result<Made, String>)> = std::thread::scope(|scope| {
        let started: Vec<_> = (0..workers)
            .map(|worker| {
                let own = items.iter().enumerate().skip(worker).step_by(workers);
                scope.spawn(move || own.map(|(at, item)| (at, make(item))).collect::<Vec<_>>())
            })
            .collect();
        started
            .into_iter()
            .flat_map(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    made.sort_by_key(|(at, _)| *at);
    made.into_iter().map(|(_, made)| made).collect()
}
