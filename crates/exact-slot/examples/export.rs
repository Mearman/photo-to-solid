//! `export LIBRARIES FILE` exports a part through the kernel in the slot, and prints what the export records of that kernel. A part that is not exported leaves no file, and the reason goes to the error output.

use std::path::Path;
use std::process::ExitCode;

use cad_testkit::checks::{limits, memory};
use cad_testkit::exact::{Order, export, filleted};

fn run(libraries: &str, file: &str) -> Result<String, String> {
    let kernel = exact_slot::kernel(Path::new(libraries), "example");
    let limits = limits(include_str!("../../../configs/limits.json"))?;
    let (memory, order) = (memory(), Order::default());
    let made = pollster::block_on(export(kernel, limits, &memory, &filleted(), &order))?;
    let made = made.map_err(|error| error.to_string())?;
    std::fs::write(file, made.file).map_err(|error| error.to_string())?;
    serde_json::to_string(&made.kernel).map_err(|error| error.to_string())
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [libraries, file] = arguments.as_slice() else {
        eprintln!("usage: export LIBRARIES FILE");
        return ExitCode::from(2);
    };
    match run(libraries, file) {
        Ok(kernel) => {
            println!("{kernel}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
