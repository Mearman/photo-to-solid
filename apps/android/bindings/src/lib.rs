//! The bindings of the Android shell. Every function hands on to the application, and none does more (`A-025`).

#[diplomat::bridge]
pub mod ffi {
    use application_native::{Interface, Mobile, RawFrame};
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
        /// Opens the application on its folders, that of `slots.json` and `anchor.json` among them, with the packaged program that runs its heavy stages.
        pub fn open(
            data: &str,
            libraries: &str,
            weights: &str,
            program: &str,
        ) -> Result<Box<Application>, Box<Failure>> {
            Mobile::open(data, libraries, Some(weights), Some(program))
                .map(|mobile| Box::new(Application(mobile)))
                .map_err(|reason| Box::new(Failure(reason)))
        }

        /// Keeps the free memory that `ActivityManager` gives, which the system tells no native code.
        pub fn tell_free_memory(&self, bytes: u64) {
            self.0.tell_free_memory(bytes);
        }

        /// Writes the neural components that this device can hold, in JSON.
        pub fn components(&self, write: &mut DiplomatWrite) -> Result<(), Box<Failure>> {
            let offered = self.0.components();
            let offered = offered.map_err(|reason| Box::new(Failure(reason)))?;
            let _ = write.write_str(&offered);
            Ok(())
        }

        /// Fetches the weights of a component, because the user asked for it.
        pub fn download(&self, id: &str) -> Result<(), Box<Failure>> {
            self.0
                .download(id)
                .map_err(|reason| Box::new(Failure(reason)))
        }

        /// Fetches one weight whose download failed, because the user asked for it.
        pub fn retry(&self, weight: &str) -> Result<(), Box<Failure>> {
            self.0
                .retry(weight)
                .map_err(|reason| Box::new(Failure(reason)))
        }

        /// Takes a photograph for the next job.
        pub fn add_photo(&self, name: &str, file: &[u8]) {
            self.0.add_photo(name, file);
        }

        /// Adds what ARCore gave with the last photograph: the sizes of the depth and camera images, and the rest unchanged (`A-038`).
        #[allow(clippy::too_many_arguments)]
        pub fn add_sensor_frame(
            &self,
            sensor_model: &str,
            depth_width: usize,
            depth_height: usize,
            image_width: usize,
            image_height: usize,
            intrinsics: &[f64],
            depth: &[u8],
            pose: &[f64],
        ) -> Result<(), Box<Failure>> {
            let failed = |reason: String| Box::new(Failure(reason));
            let intrinsics = intrinsics.try_into();
            self.0
                .add_sensor_frame(RawFrame {
                    interface: Interface::ArCore,
                    sensor_model: sensor_model.to_owned(),
                    depth_size: [depth_width, depth_height],
                    image_size: [image_width, image_height],
                    intrinsics: intrinsics.map_err(|_| {
                        failed("the frame has other than four intrinsics".to_owned())
                    })?,
                    depth: depth.to_vec(),
                    pose: pose.to_vec(),
                })
                .map_err(failed)
        }

        /// Writes what the stages read of the last photograph's frame, in JSON.
        pub fn sensor_view(&self, write: &mut DiplomatWrite) -> Result<(), Box<Failure>> {
            let view = self.0.sensor_view();
            let view = view.map_err(|reason| Box::new(Failure(reason)))?;
            let _ = write.write_str(&view);
            Ok(())
        }

        /// Writes a small copy of a photograph for the user to mark.
        pub fn preview(&self, number: usize, file: &str) -> Result<(), Box<Failure>> {
            self.0
                .preview(number, file)
                .map_err(|reason| Box::new(Failure(reason)))
        }

        /// Forgets the photographs.
        pub fn clear(&self) {
            self.0.clear();
        }

        /// Runs a job with the choices in JSON, and writes its status in JSON.
        pub fn submit(&self, choices: &str, write: &mut DiplomatWrite) -> Result<(), Box<Failure>> {
            let status = self.0.submit(choices);
            let status = status.map_err(|reason| Box::new(Failure(reason)))?;
            let _ = write.write_str(&status);
            Ok(())
        }

        /// Asks the running job to stop, from another thread than the one that waits for it.
        pub fn cancel(&self) {
            self.0.cancel();
        }

        /// Writes a picture of the solid to a file.
        pub fn draw_object(&self, view: usize, file: &str) -> Result<(), Box<Failure>> {
            self.0
                .object(view, file)
                .map_err(|reason| Box::new(Failure(reason)))
        }

        /// Sets the scale by a length between two places of a picture, and writes the job's status in JSON.
        pub fn measure(
            &self,
            view: usize,
            places: &[f64],
            millimetres: f64,
            write: &mut DiplomatWrite,
        ) -> Result<(), Box<Failure>> {
            let status = self.0.measure(view, places, millimetres);
            let status = status.map_err(|reason| Box::new(Failure(reason)))?;
            let _ = write.write_str(&status);
            Ok(())
        }

        /// Does what the user chose about a job that has stopped, and writes its status in JSON.
        pub fn take(&self, action: &str, write: &mut DiplomatWrite) -> Result<(), Box<Failure>> {
            let status = self.0.take(action);
            let status = status.map_err(|reason| Box::new(Failure(reason)))?;
            let _ = write.write_str(&status);
            Ok(())
        }

        /// Writes the status in JSON of the job that an earlier run left, or `null`.
        pub fn standing(&self, write: &mut DiplomatWrite) -> Result<(), Box<Failure>> {
            let status = self.0.standing();
            let status = status.map_err(|reason| Box::new(Failure(reason)))?;
            let _ = write.write_str(&status);
            Ok(())
        }

        /// Writes the file that one of the job's ways gives.
        pub fn save(&self, action: &str, file: &str) -> Result<(), Box<Failure>> {
            self.0
                .save(action, file)
                .map_err(|reason| Box::new(Failure(reason)))
        }

        /// Takes a job that another device saved in a file, and writes its status in JSON.
        pub fn bring(&self, file: &str, write: &mut DiplomatWrite) -> Result<(), Box<Failure>> {
            let status = self.0.bring(file);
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
