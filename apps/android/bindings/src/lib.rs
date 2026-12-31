//! The bindings of the Android shell. Every function hands on to the application, and none does more (`A-025`).

#[diplomat::bridge]
pub mod ffi {
    use application_native::Mobile;
    use diplomat_runtime::DiplomatWrite;
    use std::fmt::Write as _;

    /// The application as Kotlin holds it.
    #[diplomat::opaque]
    pub struct Application(pub Mobile);

    /// Why a call failed.
    #[diplomat::opaque]
    #[diplomat::attr(auto, error)]
    pub struct Failure(pub String);

    impl Failure {
        /// The reason, for the user.
        pub fn reason(&self, write: &mut DiplomatWrite) {
            // A writer of diplomat takes every text.
            let _ = write.write_str(&self.0);
        }
    }

    impl Application {
        /// Opens the application on its folders, with the packaged program that runs its heavy stages.
        pub fn open(
            data: &str,
            libraries: &str,
            program: &str,
        ) -> Result<Box<Application>, Box<Failure>> {
            Mobile::open(data, libraries, Some(program))
                .map(|mobile| Box::new(Application(mobile)))
                .map_err(|reason| Box::new(Failure(reason)))
        }

        /// Takes a photograph for the next job.
        pub fn add_photo(&self, name: &str, file: &[u8]) {
            self.0.add_photo(name, file);
        }

        /// Runs a job and writes its state and, on a second line, why it went no further.
        pub fn submit(
            &self,
            mode: &str,
            format: &str,
            depth: f64,
            marker_side: f64,
            marker_level: bool,
            write: &mut DiplomatWrite,
        ) -> Result<(), Box<Failure>> {
            let status = self
                .0
                .submit(mode, format, depth, marker_side, marker_level);
            let status = status.map_err(|reason| Box::new(Failure(reason)))?;
            let _ = write.write_str(&status);
            Ok(())
        }

        /// Writes the finished export.
        pub fn export_to(&self, file: &str) -> Result<(), Box<Failure>> {
            self.0
                .export_to(file)
                .map_err(|reason| Box::new(Failure(reason)))
        }
    }
}
