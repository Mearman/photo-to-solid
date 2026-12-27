//! Compares a fresh run of upstream with the stored one: `compare_references STORED FRESH`.

use recon_testkit::reference::{Files, Tolerances, same};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut folders = std::env::args().skip(1);
    let (stored, fresh) = (
        folders.next().ok_or("two folders are needed")?,
        folders.next().ok_or("two folders are needed")?,
    );
    let read = |folder: &str| -> Result<Files, Box<dyn std::error::Error>> {
        let file = |name: &str| std::fs::read(format!("{folder}/{name}"));
        Ok(Files {
            reference: file("reference.json")?,
            cloud: file("cloud.ply")?,
            mesh: file("mesh.ply")?,
        })
    };
    let tolerances = Tolerances::read(&std::fs::read_to_string("configs/parity_tolerances.json")?)?;
    same(
        &read(&stored)?.parse()?,
        &read(&fresh)?.parse()?,
        &tolerances,
    )?;
    Ok(())
}
