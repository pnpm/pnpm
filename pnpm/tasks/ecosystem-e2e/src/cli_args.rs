use clap::{
    Parser,
    ValueEnum,
};
use std::path::PathBuf;

/// Install real-world JavaScript stacks with pnpm across `node_modules`
/// layouts, then build and serve each app to prove the produced layout
/// actually works. The cross product of `--layout` × stacks is the grid:
/// the layout axis catches breakage introduced by the global virtual store.
#[derive(Debug, Parser)]
pub struct CliArgs {
    /// Path to the pnpm executable used to scaffold and install each stack.
    #[clap(long, default_value = "pnpm")]
    pub pnpm: String,

    /// Which `node_modules` layouts to exercise.
    #[clap(long, value_enum, default_value_t = LayoutChoice::Both)]
    pub layout: LayoutChoice,

    /// Restrict the run to stacks whose name matches (repeatable). Defaults
    /// to every known stack.
    #[clap(long = "stack")]
    pub stacks: Vec<String>,

    /// Directory holding the scaffolded templates and per-cell work trees.
    /// Wiped at the start of every run unless `--keep` is passed.
    #[clap(long, default_value = "ecosystem-e2e-work")]
    pub work_dir: PathBuf,

    /// Keep the work directory from a previous run instead of wiping it, so
    /// already-scaffolded templates can be reused while iterating locally.
    #[clap(long)]
    pub keep: bool,

    /// Stop after the build stage instead of booting and probing each app.
    /// The serve stage is what proves the layout works at runtime, so this
    /// is for quick iteration only.
    #[clap(long)]
    pub skip_serve: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LayoutChoice {
    Isolated,
    GlobalVirtualStore,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Isolated,
    GlobalVirtualStore,
}

impl Layout {
    pub fn label(self) -> &'static str {
        match self {
            Layout::Isolated => "isolated",
            Layout::GlobalVirtualStore => "global-virtual-store",
        }
    }

    /// Value written for `virtualStoreType` in the cell's
    /// `pnpm-workspace.yaml`.
    pub fn virtual_store_type(self) -> &'static str {
        match self {
            Layout::Isolated => "project",
            Layout::GlobalVirtualStore => "global",
        }
    }
}

impl LayoutChoice {
    pub fn expand(self) -> Vec<Layout> {
        match self {
            LayoutChoice::Isolated => vec![Layout::Isolated],
            LayoutChoice::GlobalVirtualStore => vec![Layout::GlobalVirtualStore],
            LayoutChoice::Both => vec![Layout::Isolated, Layout::GlobalVirtualStore],
        }
    }
}
