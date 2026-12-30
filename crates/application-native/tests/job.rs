//! One whole job through the program, whose stages run in helper processes of it.

use std::path::Path;
use std::process::Command;

/// A photograph of a dark square on a light ground, seen face on.
fn photograph(path: &Path) {
    let (width, height) = (640u32, 480u32);
    let pixels: Vec<u8> = (0..height)
        .flat_map(|row| (0..width).map(move |column| (row, column)))
        .map(|(row, column)| {
            let inside = (170..470).contains(&column) && (90..390).contains(&row);
            if inside { 40 } else { 220 }
        })
        .collect();
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&pixels)
        .unwrap();
}

#[test]
fn a_photograph_becomes_a_printable_file() {
    let folder = std::env::temp_dir().join(format!("application-native-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let photo = folder.join("square.png");
    photograph(&photo);
    let output = folder.join("square.3mf");
    let ran = Command::new(env!("CARGO_BIN_EXE_application-native"))
        .args([
            folder.join("data"),
            folder.join("libraries"),
            output.clone(),
            photo,
        ])
        .output()
        .unwrap();
    assert!(
        ran.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    assert!(std::fs::metadata(&output).unwrap().len() > 0);
    std::fs::remove_dir_all(&folder).unwrap();
}
