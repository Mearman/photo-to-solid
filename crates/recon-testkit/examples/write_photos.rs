//! Writes the photographs of the small scene as PNG files into the folder given.

use recon_testkit::small_scene::{SIZE, cameras, photo};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let folder = std::env::args().nth(1).ok_or("a folder is needed")?;
    for (index, camera) in cameras().iter().enumerate() {
        let file = std::fs::File::create(format!("{folder}/view-{index}.png"))?;
        let mut encoder = png::Encoder::new(file, SIZE[0] as u32, SIZE[1] as u32);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.write_header()?.write_image_data(&photo(camera))?;
    }
    Ok(())
}
