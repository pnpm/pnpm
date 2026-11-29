use crate::{
    store::Store,
    system::loader_path,
};
use derive_more::Display;
use pnpz_nix_store::StorePath;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::{
        self,
        File,
    },
    io::{
        self,
        Read,
        Seek as _,
        Write,
    },
    os::unix::fs::PermissionsExt as _,
    path::{
        Path,
        PathBuf,
    },
};
use tar::{
    Builder,
    EntryType,
    Header,
};

/// The time every entry of an image is dated: one second after the epoch,
/// as Nix dates the files of a store path. A fixed time keeps a layer's
/// digest the same wherever and whenever it is written.
pub const ENTRY_TIME: u64 = 1;

const COMMAND_DIRECTORY: &str = "usr/bin";

const USERS: &str = "root:x:0:0:root:/root:/bin/sh\nnobody:x:65534:65534:nobody:/:/bin/sh\n";
const GROUPS: &str = "root:x:0:\nnobody:x:65534:\n";

/// Files an image adds on top of the layers before it.
#[derive(Debug, Display, Clone, PartialEq, Eq)]
pub enum Layer {
    /// Store paths, at `/nix/store`.
    #[display("{}", describe_store_paths(_0))]
    StorePaths(Vec<StorePath>),
    /// What programs expect of any system: the commands of the packages in
    /// `/usr/bin` and `/bin`, a `/tmp`, the users `root` and `nobody`, and
    /// the dynamic loader.
    #[display("commands, users, and /tmp")]
    Base {
        /// The target of each link in `/usr/bin`, keyed by the link's name.
        commands: BTreeMap<OsString, PathBuf>,
        /// See [`loader_link`].
        loader: Option<LoaderLink>,
    },
    /// A file or directory of the host.
    #[display("files at /{}", target.display())]
    Copy {
        source: PathBuf,
        /// Where the image holds it, relative to the image's root.
        target: PathBuf,
    },
}

/// A link at the path where programs expect the dynamic loader, relative to
/// the image's root, and the loader it points at.
pub type LoaderLink = (PathBuf, PathBuf);

/// The link that lets an image run a program that was built with glibc and
/// not for a Nix store, such as a publisher's release: the loader of the
/// newest glibc among `paths`, at the path such a program names.
///
/// That loader looks for libraries where nixpkgs put glibc's and nowhere
/// else, so the program finds the C library and no other.
///
/// `None` when `paths` hold no glibc for `system`.
#[must_use]
pub fn loader_link<'paths>(
    store: &Store,
    paths: impl IntoIterator<Item = &'paths StorePath>,
    system: &str,
) -> Option<LoaderLink> {
    let link = Path::new(loader_path(system)?);
    let loader = Path::new("lib").join(link.file_name()?);
    paths
        .into_iter()
        .filter(|path| is_glibc(path.name()))
        .filter(|path| {
            store
                .location_of(path)
                .join(&loader)
                .is_file()
        })
        .max_by_key(|path| version_numbers(path.name()))
        .map(|glibc| (link.to_path_buf(), Path::new(&glibc.to_string()).join(&loader)))
}

/// Whether `name` is the name of a glibc store path, such as `glibc-2.44-25`,
/// and not of a package named after it, such as `glibc-locales-2.44-25`.
fn is_glibc(name: &str) -> bool {
    name.strip_prefix("glibc-")
        .is_some_and(|version| version.starts_with(|first: char| first.is_ascii_digit()))
}

/// The numbers in `name`, which order two versions of one package.
fn version_numbers(name: &str) -> Vec<u64> {
    name.split(|character: char| !character.is_ascii_digit())
        .map(str::parse)
        .filter_map(Result::ok)
        .collect()
}

fn describe_store_paths(paths: &[StorePath]) -> String {
    match paths {
        [path] => path.to_string(),
        paths => format!("{} store paths", paths.len()),
    }
}

impl Layer {
    /// The [`Layer::Base`] of an image whose commands come from the `bin`
    /// directories of `packages`. The first package to hold a name gets it.
    pub fn base(
        store: &Store,
        packages: &[&StorePath],
        loader: Option<LoaderLink>,
    ) -> io::Result<Self> {
        let mut commands = BTreeMap::new();
        for package in packages {
            let directory = store.location_of(package).join("bin");
            if !directory.is_dir() {
                continue;
            }
            for name in sorted_entries(&directory)? {
                let target = Path::new(&package.to_string()).join("bin").join(&name);
                commands.entry(name).or_insert(target);
            }
        }
        Ok(Self::Base { commands, loader })
    }

    /// Writes the layer to `output` as a tar archive. The same layer always
    /// writes the same bytes.
    pub fn write(&self, store: &Store, output: impl Write) -> io::Result<()> {
        let mut writer = LayerWriter { archive: Builder::new(output) };
        match self {
            Self::StorePaths(paths) => {
                for path in paths {
                    let target = Path::new("nix/store").join(path.base_name());
                    writer.tree(&store.location_of(path), &target)?;
                }
            }
            Self::Base { commands, loader } => writer.base(commands, loader.as_ref())?,
            // A source that is a symlink is followed. Those inside it are
            // kept as they are.
            Self::Copy { source, target } => {
                writer.tree(&fs::canonicalize(source).map_err(at(source))?, target)?;
            }
        }
        writer.archive.into_inner().map(drop)
    }
}

fn sorted_entries(directory: &Path) -> io::Result<Vec<OsString>> {
    let mut names = fs::read_dir(directory)
        .and_then(|entries| {
            entries
                .map(|entry| Ok(entry?.file_name()))
                .collect::<io::Result<Vec<_>>>()
        })
        .map_err(at(directory))?;
    names.sort();
    Ok(names)
}

/// Adds the path an operation failed on to its error.
fn at(path: &Path) -> impl FnOnce(io::Error) -> io::Error {
    move |error| io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

fn header(entry_type: EntryType, mode: u32, size: u64) -> Header {
    let mut header = Header::new_gnu();
    header.set_entry_type(entry_type);
    header.set_mode(mode);
    header.set_size(size);
    header.set_mtime(ENTRY_TIME);
    header.set_uid(0);
    header.set_gid(0);
    header
}

struct LayerWriter<Output: Write> {
    archive: Builder<Output>,
}

impl<Output: Write> LayerWriter<Output> {
    fn directory(&mut self, path: &Path, mode: u32) -> io::Result<()> {
        let mut header = header(EntryType::Directory, mode, 0);
        self.archive.append_data(&mut header, path, io::empty())
    }

    fn symlink(&mut self, path: &Path, target: &Path) -> io::Result<()> {
        let mut header = header(EntryType::Symlink, 0o777, 0);
        self.archive.append_link(&mut header, path, target)
    }

    fn file(&mut self, path: &Path, mode: u32, contents: &[u8]) -> io::Result<()> {
        let mut header = header(EntryType::Regular, mode, contents.len() as u64);
        self.archive.append_data(&mut header, path, contents)
    }

    /// Adds the file, symlink, or directory tree at `source` as `target`,
    /// owned by `root`. Directory entries are added in name order.
    fn tree(&mut self, source: &Path, target: &Path) -> io::Result<()> {
        let metadata = fs::symlink_metadata(source).map_err(at(source))?;
        let mode = metadata.permissions().mode() & 0o777;
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            let link_target = fs::read_link(source).map_err(at(source))?;
            return self.symlink(target, &link_target);
        }
        if file_type.is_file() {
            return self
                .host_file(source, target, mode, metadata.len())
                .map_err(at(source));
        }
        if !file_type.is_dir() {
            let reason = "is not a file, a directory, or a symlink";
            return Err(at(source)(io::Error::new(io::ErrorKind::InvalidInput, reason)));
        }
        self.directory(target, mode)?;
        for name in sorted_entries(source)? {
            self.tree(&source.join(&name), &target.join(&name))?;
        }
        Ok(())
    }

    fn host_file(&mut self, source: &Path, target: &Path, mode: u32, size: u64) -> io::Result<()> {
        let mut file = File::open(source)?;
        let mut header = header(EntryType::Regular, mode, size);
        self.archive.append_data(&mut header, target, (&mut file).take(size))?;
        // A shorter file would leave the entry short of the size its header
        // states, which shifts every entry after it.
        if file.stream_position()? != size {
            let reason = "the file changed while it was read";
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, reason));
        }
        Ok(())
    }

    fn base(
        &mut self,
        commands: &BTreeMap<OsString, PathBuf>,
        loader: Option<&LoaderLink>,
    ) -> io::Result<()> {
        self.directory(Path::new("etc"), 0o755)?;
        self.file(Path::new("etc/group"), 0o644, GROUPS.as_bytes())?;
        self.file(Path::new("etc/passwd"), 0o644, USERS.as_bytes())?;
        self.directory(Path::new("root"), 0o700)?;
        self.directory(Path::new("tmp"), 0o1777)?;
        self.directory(Path::new("usr"), 0o755)?;
        self.directory(Path::new(COMMAND_DIRECTORY), 0o755)?;
        for (name, target) in commands {
            self.symlink(&Path::new(COMMAND_DIRECTORY).join(name), target)?;
        }
        self.symlink(Path::new("bin"), Path::new(COMMAND_DIRECTORY))?;
        let Some((link, target)) = loader else { return Ok(()) };
        if let Some(directory) = link.parent() {
            self.directory(directory, 0o755)?;
        }
        self.symlink(link, target)
    }
}
