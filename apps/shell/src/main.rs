//! The smallest application of the iOS and Android shells: it loads the exact kernel that is packaged with it and says which one it is, so that a user who puts in a kernel of their own can see it (`A-016`).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Where the application's libraries lie: an iOS application keeps them in `Frameworks` beside its program, and Android unpacks them next to the program itself.
fn libraries(program: &Path) -> Option<PathBuf> {
    let folder = program.parent()?;
    let frameworks = folder.join("Frameworks");
    Some(if frameworks.is_dir() {
        frameworks
    } else {
        folder.to_path_buf()
    })
}

fn main() -> ExitCode {
    let Some(folder) = std::env::current_exe()
        .ok()
        .and_then(|program| libraries(&program))
    else {
        eprintln!("the application does not know where it lies");
        return ExitCode::FAILURE;
    };
    let kernel = exact_slot::kernel(&folder, "application");
    match pollster::block_on(kernel.open()) {
        Ok((identity, _)) => {
            println!(
                "exact kernel: {} {}",
                identity.record.kernel, identity.record.version
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
