//! Writes the photographs of the small scene as portable greymaps into the folder given.

use std::io::Write;

use recon_testkit::small_scene::{SIZE, cameras, photo};

fn main() -> std::io::Result<()> {
    let folder = std::env::args().nth(1).unwrap_or_else(|| ".".to_owned());
    for (index, camera) in cameras().iter().enumerate() {
        let mut file = std::fs::File::create(format!("{folder}/view-{index:02}.pgm"))?;
        write!(file, "P5\n{} {}\n255\n", SIZE[0], SIZE[1])?;
        file.write_all(&photo(camera))?;
    }
    Ok(())
}
