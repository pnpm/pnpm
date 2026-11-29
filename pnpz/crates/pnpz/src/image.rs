//! Writes store paths and files as a container image: a `docker-archive`,
//! the tar with a `manifest.json` that `podman load` reads.
//!
//! The archive is a tar of layers, each a tar of its own that is named by
//! the SHA-256 of its bytes. The header ahead of a layer states that name
//! and the layer's size, so every layer is produced twice: once to measure
//! it, and once into the archive. Nothing is buffered, which lets an image
//! of any size go to a pipe.

pub mod layer;

pub use layer::{
    Layer,
    LoaderLink,
    loader_link,
};

use crate::{
    lockfile::Closure,
    store::Store,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpz_nix_store::StorePath;
use serde::Serialize;
use sha2::{
    Digest as _,
    Sha256,
};
use std::{
    cmp::Reverse,
    collections::BTreeMap,
    io::{
        self,
        Write,
    },
};
use tar::{
    Builder,
    EntryType,
    Header,
};

/// How many layers the store paths of an image take at most. Container
/// runtimes accept about 125 layers; the rest is left for the other layers.
pub const MAX_STORE_LAYERS: usize = 100;

/// [`layer::ENTRY_TIME`], in the form the image's description states it.
const CREATED: &str = "1970-01-01T00:00:01Z";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// From the bottom layer to the top one.
    pub layers: Vec<Layer>,
    pub config: Config,
}

/// What a container made from the image runs, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// The image's name as `<name>:<tag>`. See [`reference()`].
    pub reference: String,
    /// The processor, in the naming image formats use.
    pub architecture: &'static str,
    pub env: BTreeMap<String, String>,
    pub command: Vec<String>,
    pub working_directory: Option<String>,
}

#[derive(Debug, Display, Error, Diagnostic)]
pub enum ImageError {
    #[display("failed to write the image: {source}")]
    #[diagnostic(code(ERR_PNPZ_IMAGE_WRITE))]
    Write { source: io::Error },
    #[display("the files of the image ({layer}) changed while it was written")]
    #[diagnostic(code(ERR_PNPZ_IMAGE_SOURCE_CHANGED))]
    SourceChanged { layer: String },
}

/// The name and size of a layer: what its header in the archive states.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Measure {
    /// The SHA-256 of the layer's bytes, in hexadecimal.
    digest: String,
    size: u64,
}

/// Passes on what is written to it, and measures it.
struct Measuring<Output> {
    output: Output,
    hasher: Sha256,
    size: u64,
}

impl<Output: Write> Measuring<Output> {
    fn new(output: Output) -> Self {
        Self { output, hasher: Sha256::new(), size: 0 }
    }

    fn finish(self) -> Measure {
        Measure { digest: format!("{:x}", self.hasher.finalize()), size: self.size }
    }
}

impl<Output: Write> Write for Measuring<Output> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let written = self.output.write(buffer)?;
        self.hasher.update(&buffer[..written]);
        self.size += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

/// `name` with the tag `latest`, unless it already carries a tag.
#[must_use]
pub fn reference(name: &str) -> String {
    let has_tag = name
        .rsplit('/')
        .next()
        .is_some_and(|last| last.contains(':'));
    if has_tag { name.to_string() } else { format!("{name}:latest") }
}

/// Groups the paths of `closure` into layers, the paths most others refer to
/// first.
///
/// A layer is stored and transferred once however many images hold it, so
/// each path gets a layer of its own while [`MAX_STORE_LAYERS`] allows. The
/// paths past that share the last layer.
#[must_use]
pub fn store_layers(closure: &Closure) -> Vec<Layer> {
    let mut referrers: BTreeMap<&StorePath, usize> = BTreeMap::new();
    let references = closure
        .iter()
        .flat_map(|(path, locked)| {
            locked.references
                .iter()
                .filter(move |reference| *reference != path)
        });
    for reference in references {
        *referrers.entry(reference).or_default() += 1;
    }
    let mut ordered: Vec<&StorePath> = closure.keys().collect();
    ordered.sort_by_key(|path| {
        (
            Reverse(
                referrers
                    .get(path)
                    .copied()
                    .unwrap_or(0),
            ),
            *path,
        )
    });
    let alone = if ordered.len() > MAX_STORE_LAYERS { MAX_STORE_LAYERS - 1 } else { ordered.len() };
    let (alone, sharing) = ordered.split_at(alone);
    let shared: Vec<StorePath> = sharing
        .iter()
        .copied()
        .cloned()
        .collect();
    alone
        .iter()
        .map(|path| vec![(*path).clone()])
        .chain((!shared.is_empty()).then_some(shared))
        .map(Layer::StorePaths)
        .collect()
}

impl Image {
    /// Writes the image to `output`, reading store paths from `store`.
    /// Returns the size of the image's layers.
    pub fn write(&self, store: &Store, output: impl Write) -> Result<u64, ImageError> {
        let mut archive = Builder::new(output);
        let mut measures = Vec::with_capacity(self.layers.len());
        for layer in &self.layers {
            measures.push(append_layer(&mut archive, layer, store)?);
        }
        let description = self.description(&measures);
        let description_name = format!("{:x}.json", Sha256::digest(&description));
        let index = index(&self.config.reference, &description_name, &measures);
        append_document(&mut archive, &description_name, &description)
            .and_then(|()| append_document(&mut archive, "manifest.json", &index))
            .and_then(|()| archive.into_inner()?.flush())
            .map_err(|source| ImageError::Write { source })?;
        Ok(measures
            .iter()
            .map(|measure| measure.size)
            .sum())
    }

    /// The JSON document that describes the image to a container runtime.
    fn description(&self, measures: &[Measure]) -> Vec<u8> {
        let Config {
            architecture,
            env,
            command,
            working_directory,
            ..
        } = &self.config;
        let description = Description {
            architecture,
            os: "linux",
            created: CREATED,
            config: Runtime {
                env: env
                    .iter()
                    .map(|(name, value)| format!("{name}={value}"))
                    .collect(),
                command,
                working_directory: working_directory.as_deref(),
            },
            rootfs: RootFilesystem {
                kind: "layers",
                diff_ids: measures
                    .iter()
                    .map(|measure| format!("sha256:{}", measure.digest))
                    .collect(),
            },
            history: self.layers
                .iter()
                .map(|layer| History {
                    created: CREATED,
                    created_by: format!("pnpz export: {layer}"),
                })
                .collect(),
        };
        serde_json::to_vec(&description).expect("an image description serializes to JSON")
    }
}

#[derive(Serialize)]
struct Description<'image> {
    architecture: &'image str,
    os: &'static str,
    created: &'static str,
    config: Runtime<'image>,
    rootfs: RootFilesystem,
    history: Vec<History>,
}

#[derive(Serialize)]
struct Runtime<'image> {
    #[serde(rename = "Env")]
    env: Vec<String>,
    #[serde(rename = "Cmd", skip_serializing_if = "<[String]>::is_empty")]
    command: &'image [String],
    #[serde(rename = "WorkingDir", skip_serializing_if = "Option::is_none")]
    working_directory: Option<&'image str>,
}

#[derive(Serialize)]
struct RootFilesystem {
    #[serde(rename = "type")]
    kind: &'static str,
    diff_ids: Vec<String>,
}

#[derive(Serialize)]
struct History {
    created: &'static str,
    created_by: String,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct IndexEntry<'image> {
    config: &'image str,
    repo_tags: [&'image str; 1],
    layers: Vec<String>,
}

/// The `manifest.json` of the archive: which of its entries are the image's
/// description and layers.
fn index(reference: &str, description_name: &str, measures: &[Measure]) -> Vec<u8> {
    let entry = IndexEntry {
        config: description_name,
        repo_tags: [reference],
        layers: measures
            .iter()
            .map(layer_entry_name)
            .collect(),
    };
    serde_json::to_vec(&[entry]).expect("an image index serializes to JSON")
}

fn layer_entry_name(measure: &Measure) -> String {
    format!("{}/layer.tar", measure.digest)
}

fn entry_header(size: u64) -> Header {
    let mut header = Header::new_gnu();
    header.set_entry_type(EntryType::Regular);
    header.set_mode(0o644);
    header.set_size(size);
    header.set_mtime(layer::ENTRY_TIME);
    header
}

fn append_document(
    archive: &mut Builder<impl Write>,
    name: &str,
    document: &[u8],
) -> io::Result<()> {
    archive.append_data(&mut entry_header(document.len() as u64), name, document)
}

/// Measures `layer`, then writes it into `archive` as an entry.
fn append_layer(
    archive: &mut Builder<impl Write>,
    layer: &Layer,
    store: &Store,
) -> Result<Measure, ImageError> {
    let write_error = |source| ImageError::Write { source };
    let mut measuring = Measuring::new(io::sink());
    layer.write(store, &mut measuring).map_err(write_error)?;
    let expected = measuring.finish();
    // The entry's contents follow as the layer writes them. A tar archive is
    // a whole number of blocks, so the entry needs no padding after it.
    archive
        .append_data(&mut entry_header(expected.size), layer_entry_name(&expected), io::empty())
        .map_err(write_error)?;
    let mut measuring = Measuring::new(archive.get_mut());
    layer.write(store, &mut measuring).map_err(write_error)?;
    if measuring.finish() != expected {
        return Err(ImageError::SourceChanged { layer: layer.to_string() });
    }
    Ok(expected)
}

#[cfg(test)]
mod tests;
