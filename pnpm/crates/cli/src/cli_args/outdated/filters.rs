use super::{
    OutdatedArgs,
    OutdatedQuery,
    TargetVersion,
    ignored_dependencies_matcher,
    workspace::project_dir,
};
use crate::cli_args::{
    ecosystem_deps::{
        EcosystemFilterKind,
        declared_ecosystem_dep_names,
        patterns_for_ecosystem,
        validate_ecosystem_selectors,
    },
    engine_deps::declared_engine_deps,
};
use pnpm_config::Config;
use pnpm_matcher::{
    Matcher,
    create_matcher,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};

/// The dependency groups and the name matchers one outdated query walks.
pub(super) struct OutdatedFilters {
    pub(super) include: Vec<DependencyGroup>,
    pub(super) match_names: Option<Matcher>,
    pub(super) ignore_names: Option<Matcher>,
    pub(super) full_metadata: bool,
}

impl OutdatedFilters {
    pub(super) fn validated<'a>(
        args: &OutdatedArgs,
        config: &Config,
        package_patterns: &[String],
        manifests: impl IntoIterator<Item = &'a PackageManifest>,
        recursive: bool,
    ) -> miette::Result<Self> {
        Self::validated_with_standalone(args, config, package_patterns, manifests, &[], recursive)
    }

    pub(super) fn validated_with_standalone<'a>(
        args: &OutdatedArgs,
        config: &Config,
        package_patterns: &[String],
        manifests: impl IntoIterator<Item = &'a PackageManifest>,
        standalone_dirs: &[std::path::PathBuf],
        recursive: bool,
    ) -> miette::Result<Self> {
        validate_ecosystem_selectors(package_patterns, config)?;
        let include = args.dependency_options.include(config.optional);
        let mut manifests = manifests.into_iter().peekable();
        if !recursive || manifests.peek().is_some() || !standalone_dirs.is_empty() {
            validate_package_patterns(
                manifests,
                standalone_dirs,
                config,
                package_patterns,
                &include,
                recursive,
            )?;
        }
        let normalized_patterns = normalize_filter_patterns(package_patterns)?;
        Ok(Self {
            include,
            match_names: (!normalized_patterns.is_empty()).then(|| {
                create_matcher(&normalized_patterns)
            }),
            ignore_names: ignored_dependencies_matcher(config),
            full_metadata: args.output.long,
        })
    }

    pub(super) fn query<'a>(&'a self, target_version: TargetVersion<'a>) -> OutdatedQuery<'a> {
        OutdatedQuery {
            target_version,
            include_direct: &self.include,
            match_names: self.match_names.as_ref(),
            ignore_names: self.ignore_names.as_ref(),
            include_deprecated: true,
            full_metadata: self.full_metadata,
            apply_trust_policy: false,
            follow_prerelease_channels: true,
        }
    }
}

fn normalize_filter_patterns(package_patterns: &[String]) -> miette::Result<Vec<String>> {
    if package_patterns.is_empty() {
        return Ok(Vec::new());
    }
    let mut all = patterns_for_ecosystem(package_patterns, EcosystemFilterKind::Node)?;
    for pattern in patterns_for_ecosystem(package_patterns, EcosystemFilterKind::Cargo)? {
        if !all.contains(&pattern) {
            all.push(pattern);
        }
    }
    for pattern in patterns_for_ecosystem(package_patterns, EcosystemFilterKind::Python)? {
        if !all.contains(&pattern) {
            all.push(pattern);
        }
    }
    Ok(all)
}

pub(super) fn validate_package_patterns<'a>(
    manifests: impl IntoIterator<Item = &'a PackageManifest>,
    standalone_dirs: &[std::path::PathBuf],
    config: &Config,
    package_patterns: &[String],
    include: &[DependencyGroup],
    recursive: bool,
) -> miette::Result<()> {
    let positive_patterns: Vec<&String> = package_patterns
        .iter()
        .filter(|pattern| !pattern.starts_with('!'))
        .collect();
    if positive_patterns.is_empty() {
        return Ok(());
    }
    let deps = collect_all_declared_names(manifests, standalone_dirs, config, include)?;
    for pattern in positive_patterns {
        let candidates = validation_patterns(std::slice::from_ref(pattern))?;
        let matcher = create_matcher(&candidates);
        if deps
            .iter()
            .any(|dep| matcher.matches(dep))
        {
            continue;
        }
        let message = if recursive {
            "None of the specified packages were found in the dependencies of any of the projects."
        } else {
            "None of the specified packages were found in the dependencies."
        };
        return Err(miette::miette!(code = "ERR_PNPM_NO_PACKAGE_IN_DEPENDENCIES", "{message}"));
    }
    Ok(())
}

fn validation_patterns(pattern: &[String]) -> miette::Result<Vec<String>> {
    let mut candidates = Vec::new();
    for (kind, prefix) in [
        (EcosystemFilterKind::Node, "npm:"),
        (EcosystemFilterKind::Python, "pypi:"),
        (EcosystemFilterKind::Cargo, "crate:"),
    ] {
        for name in patterns_for_ecosystem(pattern, kind)? {
            candidates.push(format!("{prefix}{name}"));
        }
    }
    // The Rust toolchain is declared without a prefix, and selected the way
    // a crate is.
    candidates.extend(patterns_for_ecosystem(pattern, EcosystemFilterKind::Cargo)?);
    Ok(candidates)
}

fn collect_all_declared_names<'a>(
    manifests: impl IntoIterator<Item = &'a PackageManifest>,
    standalone_dirs: &[std::path::PathBuf],
    config: &Config,
    include: &[DependencyGroup],
) -> miette::Result<Vec<String>> {
    let mut deps = Vec::new();
    for manifest in manifests {
        deps.extend(
            manifest
                .dependencies(include.iter().copied())
                .map(|(name, _)| format!("npm:{name}")),
        );
        deps.extend(
            declared_engine_deps(manifest, config, include)
                .into_iter()
                .map(|dep| format!("npm:{}", dep.name)),
        );
        deps.extend(declared_ecosystem_dep_names(project_dir(manifest), config, include)?);
    }
    for dir in standalone_dirs {
        deps.extend(declared_ecosystem_dep_names(dir, config, include)?);
    }
    Ok(deps)
}
