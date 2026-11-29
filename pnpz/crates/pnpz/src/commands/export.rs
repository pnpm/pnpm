use super::{
    Frozen,
    Project,
    block_on,
    closure_of,
    fetch,
    locked,
    megabytes,
    remotes,
};
use crate::{
    closure::reachable,
    environment::{
        describe,
        variables,
    },
    image::{
        Config,
        Image,
        Layer,
        loader_link,
        reference,
        store_layers,
    },
    lockfile::{
        Closure,
        Lockfile,
        Scope,
    },
    manifest::Manifest,
    system::{
        image_architecture,
        image_system,
    },
};
use clap::Args;
use miette::{
    Context as _,
    IntoDiagnostic as _,
    miette,
};
use pnpm_diagnostics::eprintln;
use std::{
    collections::BTreeMap,
    fs::{
        self,
        File,
    },
    io::{
        self,
        BufWriter,
        IsTerminal as _,
    },
    path::{
        Component,
        Path,
        PathBuf,
    },
    process,
    time::Instant,
};

/// Where the commands of an image's packages are linked. See
/// [`Layer::Base`].
const IMAGE_SEARCH_PATH: &str = "/usr/bin";

const OUTPUT_BUFFER_SIZE: usize = 1 << 20;

#[derive(Debug, Args)]
pub struct ExportArguments {
    /// The image's name, as `<name>` or `<name>:<tag>`.
    #[arg(short, long)]
    tag: String,
    /// A file or directory to add to the image, as `<source>:<path in the
    /// image>`. May be repeated.
    #[arg(long = "copy", value_name = "SOURCE:TARGET")]
    copies: Vec<String>,
    /// The directory the image's command starts in.
    #[arg(short, long, value_name = "DIRECTORY")]
    workdir: Option<String>,
    /// A variable to set in the image, as `<name>=<value>`. May be repeated.
    #[arg(short = 'e', long = "env", value_name = "NAME=VALUE")]
    variables: Vec<String>,
    /// The platform of the image, such as `aarch64-linux`. The default is
    /// Linux on this machine's processor.
    #[arg(long)]
    system: Option<String>,
    /// The file to write the image to. The default is standard output.
    #[arg(short, long, value_name = "FILE")]
    output: Option<PathBuf>,
    /// The command a container of the image runs.
    #[arg(trailing_var_arg = true)]
    command: Vec<String>,
}

pub fn export(arguments: &ExportArguments) -> miette::Result<()> {
    let project = Project::open()?;
    let system = arguments.system.clone().unwrap_or_else(|| image_system(&project.system));
    let image = image(arguments, &project, &system)?;
    let size = write(&image, &project, arguments.output.as_deref())?;
    let Image { layers, config } = &image;
    eprintln!("Image: {}, {} layers, {}", config.reference, layers.len(), megabytes(size));
    Ok(())
}

/// The image `arguments` ask for, of the project's runtime packages for
/// `system`. The store holds those packages when this returns.
fn image(arguments: &ExportArguments, project: &Project, system: &str) -> miette::Result<Image> {
    let architecture = image_architecture(system)
        .ok_or_else(|| {
            miette!(
                code = "ERR_PNPZ_NO_IMAGE_FOR_SYSTEM",
                help = "an image is for x86_64-linux or aarch64-linux",
                "pnpz cannot write an image for {system}",
            )
        })?;
    let manifest = Manifest::load(&project.directory)?;
    let copies = arguments.copies
        .iter()
        .map(|copy| copied_layer(copy))
        .collect::<miette::Result<Vec<Layer>>>()?;
    let (lockfile, closure) = block_on(runtime_environment(project, &manifest, system))?;
    let packages = lockfile.environment_paths(system, Scope::Runtime);
    let loader = loader_link(&project.store, closure.keys(), system);
    let base = Layer::base(&project.store, &packages, loader).into_diagnostic()?;
    let config = Config {
        reference: reference(&arguments.tag),
        architecture,
        env: image_variables(arguments, variables(&manifest, &lockfile, system, Scope::Runtime))?,
        command: arguments.command.clone(),
        working_directory: arguments.workdir.clone(),
    };
    let layers = store_layers(&closure)
        .into_iter()
        .chain([base])
        .chain(copies)
        .collect();
    Ok(Image { layers, config })
}

/// The lockfile, and the part of `system`'s closure its runtime packages
/// need, which the store holds when this returns.
async fn runtime_environment(
    project: &Project,
    manifest: &Manifest,
    system: &str,
) -> miette::Result<(Lockfile, Closure)> {
    let started = Instant::now();
    let remotes = remotes()?;
    let lockfile = locked(project, manifest, Frozen::No, &remotes).await?;
    let roots = lockfile.environment_paths(system, Scope::Runtime);
    let closure = reachable(closure_of(&lockfile, system)?, &roots)?;
    eprintln!("Packages: {}", describe(&lockfile, system, Scope::Runtime).join(", "));
    let archives = lockfile.archives(system);
    fetch(&project.store, &remotes, (&closure, &archives), started).await?;
    Ok((lockfile, closure))
}

/// The layer a `--copy` argument asks for.
fn copied_layer(copy: &str) -> miette::Result<Layer> {
    let invalid = || {
        miette!(
            code = "ERR_PNPZ_INVALID_COPY",
            help = "the path in the image is absolute and holds no `..`, as in `--copy dist:/app`",
            "{copy:?} is not in the form <source>:<path in the image>",
        )
    };
    let (source, target) = copy.rsplit_once(':').ok_or_else(invalid)?;
    let target = Path::new(target).strip_prefix("/").map_err(|_| invalid())?;
    let is_plain = target
        .components()
        .all(|component| matches!(component, Component::Normal(_)));
    if source.is_empty() || target.as_os_str().is_empty() || !is_plain {
        return Err(invalid());
    }
    Ok(Layer::Copy { source: PathBuf::from(source), target: target.to_path_buf() })
}

/// The variables of the image: the search path and the manifest's, then
/// those of `--env`, which replace an earlier one of the same name.
fn image_variables(
    arguments: &ExportArguments,
    from_manifest: Vec<(String, String)>,
) -> miette::Result<BTreeMap<String, String>> {
    let mut variables: BTreeMap<String, String> = from_manifest.into_iter().collect();
    variables.insert("PATH".to_string(), IMAGE_SEARCH_PATH.to_string());
    for variable in &arguments.variables {
        let (name, value) = variable
            .split_once('=')
            .filter(|(name, _)| !name.is_empty())
            .ok_or_else(|| {
                miette!(
                    code = "ERR_PNPZ_INVALID_VARIABLE",
                    "{variable:?} is not in the form <name>=<value>",
                )
            })?;
        variables.insert(name.to_string(), value.to_string());
    }
    Ok(variables)
}

/// Writes `image` to `output`, or to standard output. Returns the size of
/// its layers.
fn write(image: &Image, project: &Project, output: Option<&Path>) -> miette::Result<u64> {
    let Some(output) = output else {
        let stdout = io::stdout();
        if stdout.is_terminal() {
            return Err(miette!(
                code = "ERR_PNPZ_IMAGE_TO_TERMINAL",
                help = "pipe it into `podman load`, or pass --output",
                "an image is binary, and standard output is a terminal",
            ));
        }
        let buffered = BufWriter::with_capacity(OUTPUT_BUFFER_SIZE, stdout.lock());
        return Ok(image.write(&project.store, buffered)?);
    };
    // Written under another name first, so that a failed export does not
    // leave a file that looks like an image.
    let mut partial = output.as_os_str().to_owned();
    partial.push(format!(".{}.partial", process::id()));
    let partial = PathBuf::from(partial);
    let written = File::create(&partial)
        .into_diagnostic()
        .and_then(|file| {
            let buffered = BufWriter::with_capacity(OUTPUT_BUFFER_SIZE, file);
            Ok(image.write(&project.store, buffered)?)
        })
        .and_then(|size| fs::rename(&partial, output).into_diagnostic().map(|()| size));
    if written.is_err() {
        // The export's own failure is the one to report.
        let _ = fs::remove_file(&partial);
    }
    written.wrap_err_with(|| format!("failed to write {}", output.display()))
}
