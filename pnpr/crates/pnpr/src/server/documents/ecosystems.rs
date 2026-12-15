//! The [`HostedDocument`] implementation of each ecosystem's document.

use super::HostedDocument;
use pnpr_cargo::{
    CRATE_DOCUMENT_FORMAT_VERSION,
    CrateDocument,
};
use pnpr_maven::{
    MAVEN_FORMAT_VERSION,
    MavenDocument,
};
use pnpr_oci::{
    IMAGE_DOCUMENT_FORMAT_VERSION,
    ImageDocument,
};
use pnpr_pypi::{
    PROJECT_DOCUMENT_FORMAT_VERSION,
    ProjectDocument,
};
use pnpr_registry::Ecosystem;

impl HostedDocument for CrateDocument {
    const ECOSYSTEM: Ecosystem = Ecosystem::Cargo;
    const FORMAT_VERSION: u32 = CRATE_DOCUMENT_FORMAT_VERSION;
    /// Measured 3.00, for 1,000 versions with 12 dependencies each.
    const PARSED_BYTES_PER_SOURCE_BYTE: usize = 4;

    fn format_version(&self) -> u32 {
        self.format_version
    }

    fn empty(name: &str) -> Self {
        CrateDocument::new(name.to_owned())
    }

    fn parse(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        CrateDocument::parse(bytes)
    }

    fn to_bytes(&self) -> Vec<u8> {
        CrateDocument::to_bytes(self)
    }

    fn releases(&self) -> Vec<String> {
        self.versions
            .iter()
            .map(|entry| entry.vers.clone())
            .collect()
    }

    fn owners(&self) -> &[String] {
        &self.owners
    }

    fn owners_mut(&mut self) -> &mut Vec<String> {
        &mut self.owners
    }

    fn merge(&mut self, addition: Self) -> bool {
        let before = self.versions.len();
        for entry in addition.versions {
            if self.version(&entry.vers).is_some() {
                continue;
            }
            // The document carries the name as first published, not the
            // lowercase key it is stored under.
            if self.versions.is_empty() {
                self.name.clone_from(&entry.name);
            }
            self.versions.push(entry);
            // The crates API reports one description per crate, so the
            // newest publish that landed owns it.
            self.description.clone_from(&addition.description);
        }
        self.versions.len() != before
    }
}

impl HostedDocument for ProjectDocument {
    const ECOSYSTEM: Ecosystem = Ecosystem::Pypi;
    const FORMAT_VERSION: u32 = PROJECT_DOCUMENT_FORMAT_VERSION;
    /// Measured 3.55, for 4,000 files.
    const PARSED_BYTES_PER_SOURCE_BYTE: usize = 4;

    fn format_version(&self) -> u32 {
        self.format_version
    }

    fn empty(name: &str) -> Self {
        ProjectDocument::new(name.to_owned())
    }

    fn parse(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        ProjectDocument::parse(bytes)
    }

    fn to_bytes(&self) -> Vec<u8> {
        ProjectDocument::to_bytes(self)
    }

    fn releases(&self) -> Vec<String> {
        self.files
            .iter()
            .map(|file| file.filename.clone())
            .collect()
    }

    fn owners(&self) -> &[String] {
        &self.owners
    }

    fn owners_mut(&mut self) -> &mut Vec<String> {
        &mut self.owners
    }

    fn merge(&mut self, addition: Self) -> bool {
        let before = self.files.len();
        for file in addition.files {
            if self.file(&file.filename).is_some() {
                continue;
            }
            self.files.push(file);
        }
        self.files.len() != before
    }
}

impl HostedDocument for ImageDocument {
    const ECOSYSTEM: Ecosystem = Ecosystem::Oci;
    const FORMAT_VERSION: u32 = IMAGE_DOCUMENT_FORMAT_VERSION;
    /// Measured 1.69, for 5,000 manifests and 5,000 tags.
    const PARSED_BYTES_PER_SOURCE_BYTE: usize = 2;

    fn format_version(&self) -> u32 {
        self.format_version
    }

    fn empty(name: &str) -> Self {
        ImageDocument::new(name.to_owned())
    }

    fn parse(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        ImageDocument::parse(bytes)
    }

    fn to_bytes(&self) -> Vec<u8> {
        ImageDocument::to_bytes(self)
    }

    fn releases(&self) -> Vec<String> {
        self.manifests()
            .iter()
            .map(|entry| entry.digest.to_string())
            .collect()
    }

    fn owners(&self) -> &[String] {
        &self.owners
    }

    fn owners_mut(&mut self) -> &mut Vec<String> {
        &mut self.owners
    }

    fn merge(&mut self, addition: Self) -> bool {
        ImageDocument::merge(self, addition)
    }
}

impl HostedDocument for MavenDocument {
    const ECOSYSTEM: Ecosystem = Ecosystem::Maven;
    const FORMAT_VERSION: u32 = MAVEN_FORMAT_VERSION;
    /// Measured 2.07, for 1,000 versions with 4 files each.
    const PARSED_BYTES_PER_SOURCE_BYTE: usize = 3;

    fn format_version(&self) -> u32 {
        self.format_version
    }

    fn empty(name: &str) -> Self {
        MavenDocument::empty(name)
    }

    fn parse(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        MavenDocument::parse(bytes)
    }

    fn to_bytes(&self) -> Vec<u8> {
        MavenDocument::to_bytes(self)
    }

    fn releases(&self) -> Vec<String> {
        self.release_versions()
    }

    fn owners(&self) -> &[String] {
        &self.owners
    }

    fn owners_mut(&mut self) -> &mut Vec<String> {
        &mut self.owners
    }

    fn merge(&mut self, addition: Self) -> bool {
        self.merge(addition)
    }
}
