use super::{
    Diagnostic,
    Display,
    Error,
    PathBuf,
    io,
};

/// Error when reading `pnpm-workspace.yaml`.
///
/// `ENOENT` is treated as "no manifest" and every other failure
/// propagates. `serde_saphyr::Error` is boxed so the returned
/// `Result` stays small.
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum LoadWorkspaceYamlError {
    #[display("The \"noProxy\" setting should be a boolean or string, but got {received_type}")]
    #[diagnostic(code(ERR_PNPM_INVALID_SETTING))]
    InvalidNoProxy { received_type: &'static str },
    #[display("Failed to read pnpm-workspace.yaml at {}: {source}", path.display())]
    ReadFile {
        path: PathBuf,
        #[error(source)]
        source: io::Error,
    },
    #[display("Failed to parse pnpm-workspace.yaml at {}: {source}", path.display())]
    #[diagnostic(code(ERR_PNPM_INVALID_SETTING))]
    ParseYaml {
        path: PathBuf,
        #[error(source)]
        source: Box<serde_saphyr::Error>,
    },
    /// A relative `storeDir` in the global config file, which has no fixed
    /// directory to resolve it against.
    #[display(r#"The "storeDir" setting in {} is not an absolute path: {store_dir:?}"#, path.display())]
    #[diagnostic(
        code(ERR_PNPM_RELATIVE_STORE_DIR),
        help("Edit that file to set an absolute path or a path that starts with ~/.")
    )]
    RelativeGlobalStoreDir { path: PathBuf, store_dir: String },
    #[display("Failed to replace env in config: {var}")]
    #[diagnostic(code(ERR_PNPM_CONFIG_UNRESOLVED_ENV_VAR))]
    ConfigUnresolvedEnvVar { var: String },
    /// The registry URL is redacted before it reaches this variant.
    #[display("The \"registries\" key {registry} embeds credentials")]
    #[diagnostic(
        code(ERR_PNPM_INVALID_SETTING),
        help("Put them in an .npmrc file instead, so they are not committed.")
    )]
    CredentialsInRegistryKey { registry: String },
    /// The registry URL is redacted before it reaches this variant.
    #[display(
        r#"The "registries[{registry:?}].{field}" setting is not allowed in pnpm-workspace.yaml"#
    )]
    #[diagnostic(
        code(ERR_PNPM_INVALID_SETTING),
        help("Set it in an .npmrc file instead, so it is not committed.")
    )]
    SecretInRegistryDeclaration { registry: String, field: String },
    /// The registry URL is redacted before it reaches this variant.
    #[display(r#"The "registries[{registry:?}].{field}" setting is not a known registry setting"#)]
    #[diagnostic(
        code(ERR_PNPM_INVALID_SETTING),
        help(r#"A registry declares "serverType", "scopes", and "prefix"."#)
    )]
    UnknownRegistryDeclarationField { registry: String, field: String },
    #[display(r#"The "registries" setting mixes registry declarations with "<scope>: <url>" entries ({scopes})"#)]
    #[diagnostic(
        code(ERR_PNPM_INVALID_SETTING),
        help(
            r#"Key every entry by registry URL and list the scopes routed to it under "scopes"."#
        )
    )]
    MixedRegistriesShapes { scopes: String },
    /// The registry URL is redacted before it reaches this variant.
    #[display(r#"The "registries[{registry:?}]" entry is a string"#)]
    #[diagnostic(
        code(ERR_PNPM_INVALID_SETTING),
        help(
            r#"A registry URL keys a declaration, e.g. {{ serverType: "artifactory" }}. A string value routes a scope, and a URL is not a scope."#
        )
    )]
    StringValuedRegistryDeclaration { registry: String },
    /// The registry URL is redacted before it reaches this variant.
    #[display(r#"The "registries[{registry:?}].scopes" setting should list "@"-prefixed scopes, but got {scope:?}"#)]
    #[diagnostic(
        code(ERR_PNPM_INVALID_SETTING),
        help(r#"A bare "@" is the scope-less default registry."#)
    )]
    RegistryScopeWithoutAtSign { registry: String, scope: String },
    /// The registry URLs are redacted before they reach this variant.
    #[display("The scope {scope:?} is routed to two registries: {registries}")]
    #[diagnostic(code(ERR_PNPM_INVALID_SETTING))]
    ScopeRoutedTwice { scope: String, registries: String },
    #[display("The prefix {prefix:?} is declared by two registries")]
    #[diagnostic(code(ERR_PNPM_INVALID_SETTING))]
    PrefixDeclaredTwice { prefix: String },
    /// The registry URL is redacted before it reaches this variant.
    #[display(r#"The "registries[{registry:?}].{field}" setting is for an npm registry, but the entry serves {ecosystem}"#)]
    #[diagnostic(
        code(ERR_PNPM_INVALID_SETTING),
        help(r#"Scopes, bare-specifier prefixes and server descriptions are npm's. Drop the field, or drop "ecosystem" to declare an npm registry."#)
    )]
    EcosystemRegistryDeclaresNpmField { registry: String, ecosystem: String, field: String },
    /// The registry URL is redacted before it reaches this variant.
    #[display("The {ecosystem} index {registry:?} is declared twice")]
    #[diagnostic(
        code(ERR_PNPM_INVALID_SETTING),
        help(
            "Two keys that differ only by a trailing slash address the same index. Declare it once."
        )
    )]
    EcosystemIndexDeclaredTwice { ecosystem: String, registry: String },
    /// The registry URLs are redacted before they reach this variant.
    #[display("Two Cargo registries are declared: {registries}")]
    #[diagnostic(
        code(ERR_PNPM_INVALID_SETTING),
        help("pnpm resolves Cargo dependencies from one sparse index. Declare the one to use.")
    )]
    CargoIndexDeclaredTwice { registries: String },
    #[display("Invalid Python package routes for {registry:?}: {reason}")]
    #[diagnostic(code(ERR_PNPM_INVALID_SETTING))]
    InvalidPythonRegistryPackages { registry: String, reason: String },
    #[display("The Python package pattern {pattern:?} is routed to two registries: {registries}")]
    #[diagnostic(code(ERR_PNPM_INVALID_SETTING))]
    PythonPackageRoutedTwice { pattern: String, registries: String },
    #[display("Invalid value of referenceTime: {value:?} {reason}")]
    #[diagnostic(code(ERR_PNPM_INVALID_REFERENCE_TIME))]
    InvalidReferenceTime { value: String, reason: &'static str },
    #[display("The \"pipelines['{pipeline}']\" setting contains an entry with no task name")]
    #[diagnostic(code(ERR_PNPM_INVALID_SETTING))]
    EmptyPipelineTaskName { pipeline: String },
    #[display(
        "The \"tasks['{task}'].concurrency\" setting should be a positive integer, but got {concurrency}"
    )]
    #[diagnostic(code(ERR_PNPM_INVALID_SETTING))]
    InvalidTaskConcurrency { task: String, concurrency: String },
    #[display(
        "The \"tasks['{task}'].concurrencyGroup\" setting is not a valid group name: {group:?}"
    )]
    #[diagnostic(
        code(ERR_PNPM_INVALID_SETTING),
        help(
            "A group name is one or more letters, digits, '.', '_' or '-', and names a slot directory of its own, so it cannot be '.', '..', a Windows device name, end with '.', or contain a path separator."
        )
    )]
    InvalidTaskConcurrencyGroup { task: String, group: String },
    #[display("The \"tasks['{task}'].priority\" setting should be an integer, but got {priority}")]
    #[diagnostic(code(ERR_PNPM_INVALID_SETTING))]
    InvalidTaskPriority { task: String, priority: String },
    #[display(
        "The \"tasks['{task}'].dependsOn\" setting contains an entry with no task name: {entry:?}"
    )]
    #[diagnostic(code(ERR_PNPM_INVALID_SETTING))]
    EmptyTaskDependsOnEntry { task: String, entry: String },
    #[display("Invalid `_auth` setting: {source}")]
    InvalidJsonAuth {
        #[error(source)]
        source: serde_json::Error,
    },
    /// A `tokenHelper` was configured in a workspace or project `.npmrc`.
    /// It names an executable, so it is only honored from a trusted,
    /// non-repo source (`~/.npmrc` or the global `auth.ini`); a
    /// checked-in `.npmrc` must not be able to run an arbitrary command.
    #[display("tokenHelper must not be configured in project-level .npmrc")]
    #[diagnostic(
        code(ERR_PNPM_TOKEN_HELPER_IN_PROJECT_CONFIG),
        help("Set {key:?} in ~/.npmrc or the global pnpm auth.ini.")
    )]
    TokenHelperInProjectConfig { key: String },
    /// A repository-controlled file names a registry whose URL holds a
    /// `${VAR}` placeholder. pnpm does not expand it there, and dropping the
    /// URL would resolve the packages it serves from another registry.
    /// `setting` is redacted before it reaches this variant.
    #[display(r#"The "{setting}" registry URL in "{file}" contains an environment variable"#)]
    #[diagnostic(
        code(ERR_PNPM_REGISTRY_ENV_NOT_EXPANDED),
        help(
            "pnpm does not expand environment variables in registry URLs that come from a file committed to the repository. Ignoring the URL would resolve the packages it serves from another registry. Write the URL literally, or move the setting to the global config.yaml."
        )
    )]
    RegistryEnvNotExpanded { setting: String, file: String },
    /// An `_auth` or `_password` credential did not decode as base64. Both
    /// exist to carry a base64-encoded value, so a value that cannot be
    /// decoded would otherwise reach the registry as a credential nobody
    /// chose, a silent 401 instead of a fixable error.
    #[display("Failed to decode {key} as base64")]
    #[diagnostic(
        code(ERR_PNPM_AUTH_INVALID_BASE64),
        help("{key} must contain a base64-encoded {} value", base64_credential_content(key))
    )]
    AuthInvalidBase64 { key: &'static str },
    /// A decoded `_auth` credential held no `:`, so it names no password.
    #[display("No separator found in the decoded form of _auth")]
    #[diagnostic(
        code(ERR_PNPM_AUTH_MISSING_SEPARATOR),
        help(
            "_auth is a base64 encoded form of <username>:<password> where the colon (:) serves as the separator"
        )
    )]
    AuthMissingSeparator,
    /// A honored `tokenHelper` value contained a character pnpm reserves
    /// for future quoting / interpolation support.
    #[display("Unexpected character {character:?} in tokenHelper")]
    #[diagnostic(
        code(ERR_PNPM_TOKEN_HELPER_UNSUPPORTED_CHARACTER),
        help(
            "Try wrapping the current command in a script whose name does not contain unsupported characters."
        )
    )]
    TokenHelperUnsupportedCharacter { character: char },
    /// The root manifest a `$dep-name` self-reference in `overrides`
    /// resolves against exists but could not be read or parsed.
    /// Boxed so the returned `Result` stays small.
    #[display("Failed to read the root package.json: {source}")]
    ReadRootManifest {
        #[error(source)]
        source: Box<pnpm_package_manifest::PackageManifestError>,
    },
    /// An `overrides` value used the `$dep-name` self-reference syntax,
    /// but the root manifest declares no such direct dependency.
    #[display(
        r#"Cannot resolve version {spec} in overrides. The direct dependencies don't have dependency "{dependency_name}"."#
    )]
    #[diagnostic(code(ERR_PNPM_CANNOT_RESOLVE_OVERRIDE_VERSION))]
    CannotResolveOverrideVersion { spec: String, dependency_name: String },

    /// The signing trust root for remote side-effects artifacts appeared in a
    /// committed file. Only the global config yaml and the environment may
    /// carry it; see [`RemoteSideEffectsCacheSettings`](crate::workspace_yaml::sections::RemoteSideEffectsCacheSettings).
    #[display("{prefix}.{field} cannot be set by a workspace ({})", path.display())]
    #[diagnostic(
        code(ERR_PNPM_WORKSPACE_REMOTE_SIDE_EFFECTS_TRUST),
        help(
            "Set it in the global config file or in the environment instead of {}.",
            path.display(),
        )
    )]
    WorkspaceRemoteSideEffectsTrust { path: PathBuf, prefix: &'static str, field: &'static str },

    /// A machine-only field of `remoteCache` appeared in a committed file;
    /// see [`RemoteCacheSettings`](crate::workspace_yaml::sections::RemoteCacheSettings).
    #[display("remoteCache.{field} cannot be set by a workspace ({})", path.display())]
    #[diagnostic(
        code(ERR_PNPM_WORKSPACE_REMOTE_CACHE_TRUST),
        help(
            "Set it in the global config file or in the environment instead of {}.",
            path.display(),
        )
    )]
    WorkspaceRemoteCacheTrust { path: PathBuf, field: &'static str },

    /// An `editor` appeared in a committed file, which may not choose the
    /// executable `pnpm edit` runs.
    #[display("editor cannot be set by a workspace ({})", path.display())]
    #[diagnostic(
        code(ERR_PNPM_WORKSPACE_EDITOR),
        help(
            "Set it in the global config file or in the environment instead of {}.",
            path.display(),
        )
    )]
    WorkspaceEditor { path: PathBuf },

    #[diagnostic(transparent)]
    UnexpandedEnvInPath(#[error(source)] crate::UnexpandedWindowsEnvVar),

    #[diagnostic(transparent)]
    Include(#[error(source)] pnpm_workspace::IncludeError),

    #[display(r#""{setting}" in the settings delegated to "{spec}" is not a pnpm setting"#)]
    #[diagnostic(code(ERR_PNPM_INVALID_WORKSPACE_INCLUDE))]
    UnknownDelegatedSetting { spec: String, setting: String },
}

fn base64_credential_content(key: &str) -> &'static str {
    if key == "_auth" { "<username>:<password>" } else { "password" }
}
