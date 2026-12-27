//! Reconstructs the small scene on the CPU, and writes its cameras and points as text and numbers to the folder given.

use std::io::Write;

use recon_testkit::registering::on_cpu;
use recon_testkit::{Counter, small_scene};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let folder = std::env::args().nth(1).ok_or("a folder is needed")?;
    let built = small_scene::build(&on_cpu, &Counter::new())?;
    let mut poses = std::fs::File::create(format!("{folder}/own.poses"))?;
    for camera in &built.registration.cameras {
        match camera {
            Some(camera) => writeln!(poses, "{:?} {:?}", camera.rotation, camera.translation)?,
            None => writeln!(poses, "none")?,
        }
    }
    let cloud = built
        .cloud
        .iter()
        .flat_map(|fused| fused.point)
        .flat_map(|part| (part as f32).to_le_bytes());
    std::fs::write(
        format!("{folder}/own.dense.bin"),
        cloud.collect::<Vec<u8>>(),
    )?;
    println!(
        "{} views, {} points",
        built.registration.placed(),
        built.cloud.len()
    );
    Ok(())
}
