//! Clean-room records, as `PROVENANCE.md` of a crate holds them.

use std::collections::BTreeSet;

/// One record of `PROVENANCE.md`: its fields by name.
#[must_use]
pub fn records(document: &str) -> Vec<(String, Vec<(String, String)>)> {
    let sections = document.split("\n## ").skip(1);
    sections
        .map(|section| {
            let (title, body) = section.split_once('\n').unwrap_or((section, ""));
            let fields = body.lines().filter_map(|line| line.strip_prefix("- "));
            let fields = fields.map(|field| {
                let (name, value) = field.split_once(':').unwrap_or((field, ""));
                (name.to_owned(), value.trim().to_owned())
            });
            (title.to_owned(), fields.collect())
        })
        .collect()
}

/// What is wrong with a set of clean-room records, given the source files of their directory.
#[must_use]
pub fn record_faults(document: &str, sources: &BTreeSet<String>) -> Vec<String> {
    let mut faults = Vec::new();
    let mut covered = BTreeSet::new();
    for (title, fields) in records(document) {
        for wanted in [
            "Directory",
            "Entry point",
            "Source files",
            "Sources consulted",
            "Confirmation",
        ] {
            let value = fields
                .iter()
                .find(|(name, _)| name == wanted)
                .map(|(_, value)| value.as_str());
            if value.unwrap_or_default().is_empty() {
                faults.push(format!("{title}: {wanted} is empty"));
            }
        }
        let quoted = |wanted: &str| -> Vec<String> {
            let value = fields.iter().find(|(name, _)| name == wanted);
            let value = value.map(|(_, value)| value.as_str()).unwrap_or_default();
            value
                .split('`')
                .skip(1)
                .step_by(2)
                .map(ToOwned::to_owned)
                .collect()
        };
        let files = quoted("Source files");
        for file in files.iter().chain(&quoted("Entry point")) {
            let file = file
                .split_once("::")
                .map_or(file.as_str(), |(file, _)| file);
            if !sources.contains(file) {
                faults.push(format!("{title}: {file} does not exist"));
            }
        }
        for entry in quoted("Entry point") {
            if !files.iter().any(|file| entry.starts_with(file.as_str())) {
                faults.push(format!(
                    "{title}: the entry point {entry} is in no listed file"
                ));
            }
        }
        let confirmation = fields.iter().find(|(name, _)| name == "Confirmation");
        if !confirmation.is_some_and(|(_, value)| value.contains("none was copyleft code")) {
            faults.push(format!("{title}: copyleft code is not ruled out"));
        }
        covered.extend(files);
    }
    let missing = sources.difference(&covered);
    faults.extend(missing.map(|file| format!("{file} is in no record")));
    faults
}
