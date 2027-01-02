//! The 3MF writer (`A-061`), after the 3MF core specification.
//!
//! The archive is written from its start to its end: its entries are stored without compression, and the sizes and checksums follow each entry. The same mesh therefore gives the same bytes on every host and for every destination (`A-142`).

use std::cell::RefCell;
use std::fmt::Write as _;
use std::io::{self, Write};
use std::rc::Rc;

use core_contracts::stage::{StageContext, StageError};
use quick_xml::Writer;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, Event};
use zip::write::{SimpleFileOptions, StreamWriter};
use zip::{CompressionMethod, DateTime, System, ZipWriter};

use crate::export::{Output, StoredSolid, check_cancelled};

/// The number of vertices or triangles that are formatted before the bytes are handed on.
const BATCH: u64 = 256;

/// The part that holds the model.
const MODEL: &str = "3D/3dmodel.model";

/// Bytes that the archive has written and nobody has taken yet.
#[derive(Clone, Default)]
struct Pipe(Rc<RefCell<Vec<u8>>>);

impl Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

type Archive = Writer<ZipWriter<StreamWriter<Pipe>>>;

fn failed(error: impl std::fmt::Display) -> StageError {
    StageError::Artefact(format!("the 3MF file could not be written: {error}"))
}

/// Starts an entry whose bytes depend on nothing but its content. The archive would otherwise name the host's own system.
fn start(archive: &mut Archive, name: &str) -> Result<(), StageError> {
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .last_modified_time(DateTime::DEFAULT)
        .system(System::Unix)
        .unix_permissions(0o644);
    archive
        .get_mut()
        .start_file(name, options)
        .map_err(failed)?;
    let declaration = Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), None));
    archive.write_event(declaration).map_err(failed)
}

fn open(archive: &mut Archive, name: &str, attributes: &[(&str, &str)]) -> Result<(), StageError> {
    let element = BytesStart::new(name).with_attributes(attributes.iter().copied());
    archive.write_event(Event::Start(element)).map_err(failed)
}

fn close(archive: &mut Archive, name: &str) -> Result<(), StageError> {
    archive
        .write_event(Event::End(BytesEnd::new(name)))
        .map_err(failed)
}

fn empty(archive: &mut Archive, name: &str, attributes: &[(&str, &str)]) -> Result<(), StageError> {
    let element = BytesStart::new(name).with_attributes(attributes.iter().copied());
    archive.write_event(Event::Empty(element)).map_err(failed)
}

/// Writes a solid.
///
/// # Errors
/// Returns the store's refusal, or [`StageError::Artefact`] if the archive cannot hold the solid.
pub async fn write(
    solid: &mut StoredSolid<'_>,
    output: &mut Output<'_>,
    context: &dyn StageContext,
) -> Result<(), StageError> {
    let pipe = Pipe::default();
    let mut archive = Writer::new(ZipWriter::new_stream(pipe.clone()));
    let xml = &mut archive;

    start(xml, "[Content_Types].xml")?;
    let types = "http://schemas.openxmlformats.org/package/2006/content-types";
    open(xml, "Types", &[("xmlns", types)])?;
    for (extension, kind) in [
        (
            "rels",
            "application/vnd.openxmlformats-package.relationships+xml",
        ),
        (
            "model",
            "application/vnd.ms-package.3dmanufacturing-3dmodel+xml",
        ),
    ] {
        empty(
            xml,
            "Default",
            &[("Extension", extension), ("ContentType", kind)],
        )?;
    }
    close(xml, "Types")?;

    start(xml, "_rels/.rels")?;
    let relationships = "http://schemas.openxmlformats.org/package/2006/relationships";
    open(xml, "Relationships", &[("xmlns", relationships)])?;
    let target = format!("/{MODEL}");
    let kind = "http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel";
    empty(
        xml,
        "Relationship",
        &[("Target", &target), ("Id", "rel0"), ("Type", kind)],
    )?;
    close(xml, "Relationships")?;

    start(xml, MODEL)?;
    let core = "http://schemas.microsoft.com/3dmanufacturing/core/2015/02";
    open(
        xml,
        "model",
        &[
            ("unit", "millimeter"),
            ("xml:lang", "en-US"),
            ("xmlns", core),
        ],
    )?;
    open(xml, "resources", &[])?;
    open(xml, "object", &[("id", "1"), ("type", "model")])?;
    open(xml, "mesh", &[])?;
    open(xml, "vertices", &[])?;
    let mut text = [String::new(), String::new(), String::new()];
    for index in 0..solid.vertices() {
        check_cancelled(context, index)?;
        let point = solid.vertex(index).await?;
        for (text, part) in text.iter_mut().zip(point) {
            text.clear();
            // The shortest text of the `f64` value reads back to the same number in a reader of either width.
            write!(text, "{}", f64::from(part)).map_err(failed)?;
        }
        let [x, y, z] = &text;
        empty(xml, "vertex", &[("x", x), ("y", y), ("z", z)])?;
        if index % BATCH == 0 {
            hand_on(&pipe, output, false).await?;
        }
    }
    close(xml, "vertices")?;
    open(xml, "triangles", &[])?;
    for index in 0..solid.facets() {
        check_cancelled(context, index)?;
        for (text, vertex) in text.iter_mut().zip(solid.facet(index).await?) {
            text.clear();
            write!(text, "{vertex}").map_err(failed)?;
        }
        let [a, b, c] = &text;
        empty(xml, "triangle", &[("v1", a), ("v2", b), ("v3", c)])?;
        if index % BATCH == 0 {
            hand_on(&pipe, output, false).await?;
        }
    }
    close(xml, "triangles")?;
    close(xml, "mesh")?;
    close(xml, "object")?;
    close(xml, "resources")?;
    open(xml, "build", &[])?;
    empty(xml, "item", &[("objectid", "1")])?;
    close(xml, "build")?;
    close(xml, "model")?;
    archive.into_inner().finish().map_err(failed)?;
    hand_on(&pipe, output, true).await
}

/// Passes on what the archive has written.
async fn hand_on(pipe: &Pipe, output: &mut Output<'_>, end: bool) -> Result<(), StageError> {
    let mut bytes = pipe.0.take();
    output.drain(&mut bytes, end).await?;
    // The buffer goes back with its room, and with its bytes if there were too few to hand on.
    pipe.0.replace(bytes);
    Ok(())
}
