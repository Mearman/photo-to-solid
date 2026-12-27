//! Runs OCCT as the control of the candidates for the exact-kernel slot, and judges the files of the others with it.
//!
//! `judge LIBRARIES FIXTURE FOLDER` prints a line of JSON for each case of the fixture and each kernel that `FOLDER` has a file of, `<kernel>/<case>.step`: whether it passes, and otherwise why not. It writes the files of the control, `occt`, itself.

#[cfg(target_family = "wasm")]
fn main() {}

#[cfg(not(target_family = "wasm"))]
fn main() -> std::process::ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [libraries, fixture, folder] = arguments.as_slice() else {
        eprintln!("usage: judge LIBRARIES FIXTURE FOLDER");
        return std::process::ExitCode::from(2);
    };
    match native::run(libraries, fixture, folder.as_ref()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_family = "wasm"))]
mod native {
    use std::path::Path;
    use std::rc::Rc;

    use cad_ir::exact::ExactKernel;
    use cad_testkit::checks::limits;
    use cad_testkit::exact::{Case, case, judged_file};
    use occt_adapter::Occt;
    use pollster::block_on;

    const CONTROL: &str = "occt";

    pub fn run(libraries: &str, fixture: &str, folder: &Path) -> Result<(), String> {
        let shown = |error: std::io::Error| error.to_string();
        let limits = limits(include_str!("../../../configs/limits.json"))?;
        let cases = std::fs::read_to_string(fixture).map_err(shown)?;
        let cases: Vec<Case> = serde_json::from_str(&cases).map_err(|error| error.to_string())?;
        let occt = || Rc::new(Occt::new(libraries, "control")) as Rc<dyn ExactKernel>;
        std::fs::create_dir_all(folder.join(CONTROL)).map_err(shown)?;
        let mut kernels = Vec::new();
        for entry in std::fs::read_dir(folder).map_err(shown)? {
            let entry = entry.map_err(shown)?;
            if entry.path().is_dir() {
                kernels.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        kernels.sort();
        for one in &cases {
            let made = block_on(case(occt(), limits, one));
            if let Ok(made) = &made {
                let file = folder.join(CONTROL).join(format!("{}.step", one.name));
                std::fs::write(file, &made.file).map_err(shown)?;
            }
            told(CONTROL, &one.name, made.map(drop).err());
            for kernel in kernels.iter().filter(|kernel| *kernel != CONTROL) {
                let file = folder.join(kernel).join(format!("{}.step", one.name));
                if file.is_file() {
                    let file = std::fs::read(file).map_err(shown)?;
                    let judged = block_on(judged_file(occt(), limits, one, &file))?;
                    told(kernel, &one.name, judged.err());
                }
            }
        }
        Ok(())
    }

    fn told(kernel: &str, case: &str, wrong: Option<String>) {
        let line = serde_json::json!({
            "kernel": kernel,
            "case": case,
            "passed": wrong.is_none(),
            "reason": wrong,
        });
        println!("{line}");
    }
}
