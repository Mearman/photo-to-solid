//! What the test applications of both mobile systems do alike: they start the test program, pass on the system's notices, and leave what the program printed in `output`, and then the code with which it ended in `done`.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

static FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// Passes on that the system has hidden the application or shows it again. The file `hidden` stands for as long as it is hidden, and `app.rs` watches it.
pub fn notice(hidden: bool) {
    if let Some(folder) = FOLDER.get() {
        let flag = folder.join("hidden");
        // The system also says that it shows an application which it never hid.
        drop(if hidden {
            fs::write(flag, "")
        } else {
            fs::remove_file(flag)
        });
    }
}

/// Runs the tests, and returns the code with which their program ended.
fn tests(program: &Path, folder: &Path) -> std::io::Result<String> {
    let output = File::create(folder.join("output"))?;
    let status = Command::new(program)
        .env("PHOTO_TO_SOLID_NOTICES", folder)
        .env("TMPDIR", folder)
        .stderr(output.try_clone()?)
        .stdout(output)
        .status()?;
    Ok(status
        .code()
        .map_or_else(|| status.to_string(), |code| code.to_string()))
}

/// Runs the test program on a thread of its own, since the system ends an application whose first thread does not serve it.
pub fn run(program: PathBuf, folder: PathBuf) {
    // The system makes one application for each process, so the folder is set once.
    drop(FOLDER.set(folder.clone()));
    std::thread::spawn(move || {
        let ended = tests(&program, &folder);
        let said = ended.unwrap_or_else(|error| format!("{}: {error}", program.display()));
        let draft = folder.join("done-draft");
        drop(fs::write(&draft, said).and_then(|()| fs::rename(draft, folder.join("done"))));
    });
}
