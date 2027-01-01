//! The bindings of the iOS shell. Every function hands on to the application, and none does more (`A-025`).

use application_native::{Interface, Mobile, RawFrame};

#[swift_bridge::bridge]
mod ffi {
    extern "Rust" {
        type Application;

        #[swift_bridge(associated_to = Application)]
        fn open(data: String, libraries: String, weights: String) -> Result<Application, String>;
        fn components(self: &Application) -> Result<String, String>;
        fn download(self: &Application, id: String) -> Result<String, String>;
        fn retry(self: &Application, weight: String) -> Result<String, String>;
        fn add_photo(self: &Application, name: String, file: Vec<u8>);
        fn add_sensor_frame(
            self: &Application,
            sensor_model: String,
            depth_width: usize,
            depth_height: usize,
            image_width: usize,
            image_height: usize,
            intrinsics: Vec<f64>,
            depth: Vec<u8>,
            pose: Vec<f64>,
        ) -> Result<String, String>;
        fn sensor_view(self: &Application) -> Result<String, String>;
        fn preview(self: &Application, number: usize, file: String) -> Result<String, String>;
        fn clear(self: &Application);
        fn submit(self: &Application, choices: String) -> Result<String, String>;
        fn cancel(self: &Application);
        fn object(self: &Application, view: usize, file: String) -> Result<String, String>;
        fn measure(
            self: &Application,
            view: usize,
            places: Vec<f64>,
            millimetres: f64,
        ) -> Result<String, String>;
        fn take(self: &Application, action: String) -> Result<String, String>;
        fn standing(self: &Application) -> Result<String, String>;
        fn save(self: &Application, action: String, file: String) -> Result<String, String>;
        fn bring(self: &Application, file: String) -> Result<String, String>;
        fn export_to(self: &Application, file: String) -> Result<String, String>;
    }
}

/// The application as Swift holds it.
pub struct Application(Mobile);

impl Application {
    fn open(data: String, libraries: String, weights: String) -> Result<Self, String> {
        Mobile::open(&data, &libraries, Some(&weights), None).map(Self)
    }

    fn components(&self) -> Result<String, String> {
        self.0.components()
    }

    /// Gives the component whose weights are stored.
    fn download(&self, id: String) -> Result<String, String> {
        self.0.download(&id).map(|()| id)
    }

    /// Gives the weight that is stored.
    fn retry(&self, weight: String) -> Result<String, String> {
        self.0.retry(&weight).map(|()| weight)
    }

    fn add_photo(&self, name: String, file: Vec<u8>) {
        self.0.add_photo(&name, &file);
    }

    /// Adds what ARKit gave with the last photograph, unchanged, and gives the model of the sensor (`A-038`).
    #[allow(clippy::too_many_arguments)]
    fn add_sensor_frame(
        &self,
        sensor_model: String,
        depth_width: usize,
        depth_height: usize,
        image_width: usize,
        image_height: usize,
        intrinsics: Vec<f64>,
        depth: Vec<u8>,
        pose: Vec<f64>,
    ) -> Result<String, String> {
        let wrong = |_| "the frame has other than four intrinsics".to_owned();
        let frame = RawFrame {
            interface: Interface::ArKit,
            sensor_model: sensor_model.clone(),
            depth_size: [depth_width, depth_height],
            image_size: [image_width, image_height],
            intrinsics: intrinsics.try_into().map_err(wrong)?,
            depth,
            pose,
        };
        self.0.add_sensor_frame(frame).map(|()| sensor_model)
    }

    fn sensor_view(&self) -> Result<String, String> {
        self.0.sensor_view()
    }

    /// Gives the file that was written.
    fn preview(&self, number: usize, file: String) -> Result<String, String> {
        self.0.preview(number, &file).map(|()| file)
    }

    fn clear(&self) {
        self.0.clear();
    }

    fn submit(&self, choices: String) -> Result<String, String> {
        self.0.submit(&choices)
    }

    fn cancel(&self) {
        self.0.cancel();
    }

    /// Gives the file that was written.
    fn object(&self, view: usize, file: String) -> Result<String, String> {
        self.0.object(view, &file).map(|()| file)
    }

    fn measure(&self, view: usize, places: Vec<f64>, millimetres: f64) -> Result<String, String> {
        self.0.measure(view, &places, millimetres)
    }

    fn take(&self, action: String) -> Result<String, String> {
        self.0.take(&action)
    }

    fn standing(&self) -> Result<String, String> {
        self.0.standing()
    }

    /// Gives the file that was written.
    fn save(&self, action: String, file: String) -> Result<String, String> {
        self.0.save(&action, &file).map(|()| file)
    }

    fn bring(&self, file: String) -> Result<String, String> {
        self.0.bring(&file)
    }

    /// Gives the file that was written.
    fn export_to(&self, file: String) -> Result<String, String> {
        self.0.export_to(&file).map(|()| file)
    }
}
