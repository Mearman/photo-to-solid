//! The harness side: starts, kills, and freezes applications of this very program, and reads what they leave.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use artefact_store::storage::Key;
use runtime_testkit::rig::{AppId, Rig, RigFuture, Traits};
use runtime_testkit::scenario::Scenario;

use crate::app::{APP, Root, flip, notices, path_of};

const POLL: Duration = Duration::from_millis(5);
/// How long the harness waits for a line or an end that never comes. A loaded machine must stay below it, and a hung test must not stay above it.
const PATIENCE: Duration = Duration::from_secs(180);

/// A store with the applications on it, all in one folder.
pub struct NativeRig {
    pub root: Root,
    apps: RefCell<BTreeMap<u32, Child>>,
    next: Cell<u32>,
    /// The log as far as it is read, and the length in bytes.
    read: RefCell<(Vec<String>, u64)>,
}

fn shown(error: impl ToString) -> String {
    error.to_string()
}

/// Sends a signal by name to processes.
#[cfg(unix)]
fn signal(name: &str, processes: &[u32]) -> Result<(), String> {
    // An application on the iOS Simulator looks for programs in the folders of the simulated system, which has no `kill`.
    let program = if cfg!(target_os = "ios") {
        "/bin/kill"
    } else {
        "kill"
    };
    let mut command = Command::new(program);
    command
        .arg(format!("-{name}"))
        .args(processes.iter().map(ToString::to_string));
    // A process may end before the signal reaches it, which is no fault of the test.
    command
        .stderr(Stdio::null())
        .status()
        .map(drop)
        .map_err(shown)
}

impl NativeRig {
    pub fn new(folder: PathBuf) -> Result<Self, String> {
        let rig = Self {
            root: Root(folder),
            apps: RefCell::default(),
            next: Cell::new(0),
            read: RefCell::default(),
        };
        rig.empty()?;
        Ok(rig)
    }

    fn empty(&self) -> Result<(), String> {
        for (_, mut app) in std::mem::take(&mut *self.apps.borrow_mut()) {
            drop(app.kill());
            app.wait().map_err(shown)?;
        }
        // Helpers of a killed application end by themselves and may still write their last lines.
        let started = Instant::now();
        while self.root.0.exists() {
            if let Err(error) = fs::remove_dir_all(&self.root.0)
                && started.elapsed() > PATIENCE
            {
                return Err(shown(error));
            }
        }
        for folder in [self.root.destination(), self.root.control("")] {
            fs::create_dir_all(folder).map_err(shown)?;
        }
        fs::write(self.root.log(), "").map_err(shown)?;
        self.read.replace((Vec::new(), 0));
        Ok(())
    }

    /// Reads what the log has gained.
    pub fn lines(&self) -> Result<Vec<String>, String> {
        let mut read = self.read.borrow_mut();
        let mut file = fs::File::open(self.root.log()).map_err(shown)?;
        file.seek(SeekFrom::Start(read.1)).map_err(shown)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(shown)?;
        // A line whose end is not written yet is read the next time.
        let whole = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |end| end + 1);
        let text = String::from_utf8_lossy(&bytes[..whole]);
        read.0.extend(text.lines().map(ToOwned::to_owned));
        read.1 += whole as u64;
        Ok(read.0.clone())
    }

    fn has_ended(&self, app: AppId) -> Result<bool, String> {
        let mut apps = self.apps.borrow_mut();
        match apps.get_mut(&app.0) {
            Some(child) => Ok(child.try_wait().map_err(shown)?.is_some()),
            None => Ok(true),
        }
    }

    /// The live helper processes, by the log.
    pub fn helpers(&self) -> Result<Vec<u32>, String> {
        let mut live = Vec::new();
        for line in self.lines()? {
            if let Some((_, process)) = line.split_once(" started process ") {
                live.extend(process.parse::<u32>().ok());
            } else if let Some((_, process)) = line.split_once(" ended process ") {
                live.retain(|live| live.to_string() != process);
            }
        }
        Ok(live)
    }

    fn walk(
        &self,
        base: &Path,
        folder: &Path,
        found: &mut Vec<(String, u64)>,
    ) -> Result<(), String> {
        let Ok(entries) = fs::read_dir(folder) else {
            return Ok(());
        };
        for entry in entries {
            let entry = entry.map_err(shown)?;
            let path = entry.path();
            if path.is_dir() {
                self.walk(base, &path, found)?;
            } else if let Ok(metadata) = entry.metadata() {
                let name = path.strip_prefix(base).map_err(shown)?;
                let parts: Vec<_> = name.iter().map(|part| part.to_string_lossy()).collect();
                found.push((parts.join("/"), metadata.len()));
            }
        }
        Ok(())
    }

    fn start_now(&self, scenario: &Scenario) -> Result<AppId, String> {
        let number = self.next.get();
        self.next.set(number + 1);
        for flag in ["go", "healed"] {
            // The flag of an earlier application may not reach this one.
            drop(fs::remove_file(self.root.control(flag)));
        }
        let path = self.root.control(&format!("scenario-{number}"));
        fs::write(&path, serde_json::to_vec(scenario).map_err(shown)?).map_err(shown)?;
        let mut command = Command::new(std::env::current_exe().map_err(shown)?);
        command
            .arg(APP)
            .arg(&self.root.0)
            .arg(path)
            .arg(number.to_string());
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .map_err(shown)?;
        self.apps.borrow_mut().insert(number, child);
        Ok(AppId(number))
    }

    fn wait_now(&self, app: AppId, text: &str, from: usize) -> Result<usize, String> {
        let started = Instant::now();
        loop {
            let ended = self.has_ended(app)?;
            let log = self.lines()?;
            if let Some(index) = log.iter().skip(from).position(|line| line.contains(text)) {
                return Ok(from + index);
            }
            let tail = &log[log.len().saturating_sub(12)..];
            if ended {
                return Err(format!("the application ended without {text:?}: {tail:#?}"));
            }
            if started.elapsed() > PATIENCE {
                return Err(format!("no {text:?} came: {tail:#?}"));
            }
            std::thread::sleep(POLL);
        }
    }

    fn end_now(&self, app: AppId) -> Result<(), String> {
        let started = Instant::now();
        while !self.has_ended(app)? {
            if started.elapsed() > PATIENCE {
                let log = self.lines()?;
                return Err(format!(
                    "the application does not end: {:#?}",
                    &log[log.len().saturating_sub(12)..]
                ));
            }
            std::thread::sleep(POLL);
        }
        Ok(())
    }

    #[cfg(unix)]
    fn stop_for(&self, app: AppId, time: Duration) -> Result<(), String> {
        let mut processes = self.helpers()?;
        processes.extend(self.apps.borrow().get(&app.0).map(Child::id));
        signal("STOP", &processes)?;
        std::thread::sleep(time);
        signal("CONT", &processes)
    }

    /// A debugger that attaches stops every thread, and lets them go when it detaches.
    #[cfg(windows)]
    #[allow(unsafe_code)]
    fn stop_for(&self, app: AppId, time: Duration) -> Result<(), String> {
        use windows_sys::Win32::System::Diagnostics::Debug::{
            DebugActiveProcess, DebugActiveProcessStop, DebugSetProcessKillOnExit,
        };
        let mut processes = self.helpers()?;
        processes.extend(self.apps.borrow().get(&app.0).map(Child::id));
        for process in &processes {
            // SAFETY: both calls take plain numbers. The process is this test's own.
            if unsafe { DebugActiveProcess(*process) } == 0 {
                return Err(shown(std::io::Error::last_os_error()));
            }
        }
        // SAFETY: the call takes a plain number and concerns only this thread's debuggees.
        unsafe { DebugSetProcessKillOnExit(0) };
        std::thread::sleep(time);
        for process in processes {
            // SAFETY: the call takes a plain number, and this thread attached to the process above.
            unsafe { DebugActiveProcessStop(process) };
        }
        Ok(())
    }

    fn kill_process(process: u32) -> Result<(), String> {
        #[cfg(unix)]
        return signal("KILL", &[process]);
        #[cfg(windows)]
        return Command::new("taskkill")
            .args(["/F", "/PID", &process.to_string()])
            .stdout(Stdio::null())
            .status()
            .map(drop)
            .map_err(shown);
    }
}

/// Has the suite's script open another application over this one for a time, and waits until the system has hidden this one and shown it again. An application in the background may not show itself, so the script does both.
fn hide_for(milliseconds: u64) -> Result<(), String> {
    let folder = notices().ok_or("no application is there to be hidden")?;
    let (draft, request) = (folder.join("hide-draft"), folder.join("hide"));
    fs::write(&draft, milliseconds.div_ceil(1000).to_string()).map_err(shown)?;
    fs::rename(draft, request).map_err(shown)?;
    for hidden in [true, false] {
        let started = Instant::now();
        while folder.join("hidden").exists() != hidden {
            if started.elapsed() > PATIENCE {
                return Err(format!("the system gave no notice that hidden is {hidden}"));
            }
            std::thread::sleep(POLL);
        }
    }
    Ok(())
}

fn now<'a, T: 'a>(result: Result<T, String>) -> RigFuture<'a, T> {
    Box::pin(std::future::ready(result))
}

impl Rig for NativeRig {
    fn traits(&self) -> Traits {
        let threads = cfg!(target_os = "ios");
        Traits {
            browser: false,
            isolates: !threads,
            processes: !threads,
            flush: if cfg!(target_vendor = "apple") {
                "F_FULLFSYNC"
            } else if cfg!(windows) {
                "FlushFileBuffers"
            } else {
                "fsync"
            },
            publish: "rename",
            // Desktop hosts give no such notice (`A-112`).
            background: cfg!(any(target_os = "ios", target_os = "android")),
        }
    }

    fn fresh(&self) -> RigFuture<'_, ()> {
        now(self.empty())
    }

    fn start<'a>(&'a self, scenario: &'a Scenario) -> RigFuture<'a, AppId> {
        now(self.start_now(scenario))
    }

    fn log(&self) -> RigFuture<'_, Vec<String>> {
        now(self.lines())
    }

    fn wait<'a>(&'a self, app: AppId, text: &'a str, from: usize) -> RigFuture<'a, usize> {
        now(self.wait_now(app, text, from))
    }

    fn kill(&self, app: AppId) -> RigFuture<'_, ()> {
        let child = self.apps.borrow_mut().remove(&app.0);
        let killed = child.map_or(Ok(()), |mut child| {
            child
                .kill()
                .and_then(|()| child.wait())
                .map(drop)
                .map_err(shown)
        });
        now(killed)
    }

    fn kill_boundary(&self, _: AppId) -> RigFuture<'_, ()> {
        let newest = self.helpers().map(|helpers| helpers.last().copied());
        now(newest.and_then(|process| Self::kill_process(process.ok_or("no helper runs")?)))
    }

    fn freeze(&self, app: AppId, milliseconds: u64) -> RigFuture<'_, ()> {
        now(self.stop_for(app, Duration::from_millis(milliseconds)))
    }

    fn hide(&self, _: AppId, milliseconds: u64) -> RigFuture<'_, ()> {
        now(hide_for(milliseconds))
    }

    fn cancel(&self, app: AppId) -> RigFuture<'_, ()> {
        let flag = self.root.control(&format!("cancel-{}", app.0));
        now(fs::write(flag, "").map_err(shown))
    }

    fn release(&self) -> RigFuture<'_, ()> {
        now(fs::write(self.root.control("go"), "").map_err(shown))
    }

    fn ended(&self, app: AppId) -> RigFuture<'_, ()> {
        now(self.end_now(app))
    }

    fn stored(&self) -> RigFuture<'_, Vec<(String, u64)>> {
        let mut found = Vec::new();
        let walked = [self.root.durable(), self.root.cache()]
            .iter()
            .try_for_each(|base| self.walk(base, base, &mut found));
        now(walked.map(|()| found))
    }

    fn read<'a>(&'a self, key: &'a Key) -> RigFuture<'a, Option<Vec<u8>>> {
        let read = match fs::read(path_of(&self.root, key.as_str())) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            read => read.map(Some).map_err(shown),
        };
        now(read)
    }

    fn flip<'a>(&'a self, key: &'a Key) -> RigFuture<'a, ()> {
        now(flip(&path_of(&self.root, key.as_str()), None))
    }

    fn delete<'a>(&'a self, key: &'a Key) -> RigFuture<'a, ()> {
        now(fs::remove_file(path_of(&self.root, key.as_str())).map_err(shown))
    }

    fn delivered(&self) -> RigFuture<'_, Vec<(String, Vec<u8>)>> {
        let mut names = Vec::new();
        let base = self.root.destination();
        let walked = self.walk(&base, &base, &mut names);
        let files = walked.and_then(|()| {
            let read = |(name, _): (String, u64)| {
                let bytes = fs::read(base.join(&name)).map_err(shown)?;
                Ok((name, bytes))
            };
            names.into_iter().map(read).collect()
        });
        now(files)
    }

    fn flip_delivered<'a>(&'a self, name: &'a str) -> RigFuture<'a, ()> {
        now(flip(&self.root.destination().join(name), None))
    }

    fn clear_delivered(&self) -> RigFuture<'_, ()> {
        let base = self.root.destination();
        now(fs::remove_dir_all(&base)
            .and_then(|()| fs::create_dir_all(&base))
            .map_err(shown))
    }
}

impl Drop for NativeRig {
    fn drop(&mut self) {
        for child in self.apps.borrow_mut().values_mut() {
            drop(child.kill());
            drop(child.wait());
        }
        // The folder of a test that failed may still be in use, and the system clears its temporary folder. A developer can ask to keep it.
        if std::env::var_os("KEEP_TEST_FOLDERS").is_none() {
            drop(fs::remove_dir_all(&self.root.0));
        }
    }
}
