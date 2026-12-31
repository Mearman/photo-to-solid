//! The bindings of the iOS shell. Every function hands on to the application, and none does more (`A-025`).

use application_native::Mobile;

#[swift_bridge::bridge]
mod ffi {
    extern "Rust" {
        type Application;

        #[swift_bridge(associated_to = Application)]
        fn open(data: String, libraries: String) -> Result<Application, String>;
        fn add_photo(self: &Application, name: String, file: Vec<u8>);
        fn preview(self: &Application, number: usize, file: String) -> Result<String, String>;
        fn clear(self: &Application);
        fn submit(self: &Application, choices: String) -> Result<String, String>;
        fn export_to(self: &Application, file: String) -> Result<String, String>;
    }
}

/// The application as Swift holds it.
pub struct Application(Mobile);

impl Application {
    fn open(data: String, libraries: String) -> Result<Self, String> {
        Mobile::open(&data, &libraries, None).map(Self)
    }

    fn add_photo(&self, name: String, file: Vec<u8>) {
        self.0.add_photo(&name, &file);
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

    /// Gives the file that was written.
    fn export_to(&self, file: String) -> Result<String, String> {
        self.0.export_to(&file).map(|()| file)
    }
}
