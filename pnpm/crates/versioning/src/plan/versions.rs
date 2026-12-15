use pnpm_semver_include_prerelease::parse_strict_semver_range;
use pnpm_semver_increment::ParsedVersion;

use super::{
    BTreeMap,
    BumpState,
    Identifier,
    IntentBumpType,
    Participant,
    PlannedRelease,
    ReleaseBumpType,
    Version,
    VersioningError,
    VersioningSettings,
    parse_workspace_spec_alias,
};

pub(super) fn bump_release_order(bump_type: IntentBumpType) -> u8 {
    match bump_type.release() {
        None => 0,
        Some(ReleaseBumpType::Patch) => 1,
        Some(ReleaseBumpType::Minor) => 2,
        Some(ReleaseBumpType::Major) => 3,
    }
}

pub(super) fn max_bump_type(
    types: impl Iterator<Item = IntentBumpType>,
) -> Option<ReleaseBumpType> {
    max_bump_type_of(types.filter_map(IntentBumpType::release))
}

pub(super) fn max_bump_type_of(
    types: impl Iterator<Item = ReleaseBumpType>,
) -> Option<ReleaseBumpType> {
    types.max()
}

pub(super) fn compute_new_version(
    current: &str,
    bump_type: ReleaseBumpType,
    lane_tag: Option<&str>,
    cumulative_bump: ReleaseBumpType,
    first_release: bool,
) -> Result<String, LaneOverflow> {
    let parsed = ParsedVersion::parse(current).expect("participants have valid versions");
    let Some(lane_tag) = lane_tag else {
        return Ok(stable_release_version(
            current,
            &parsed,
            bump_type,
            cumulative_bump,
            first_release,
        ));
    };
    let current_version = parsed.version();
    if first_release {
        // A manifest prerelease already on this lane is published verbatim; a
        // stable (or off-lane) seed debuts at the lane's first prerelease.
        return Ok(if is_prerelease_on_lane(current_version, lane_tag) {
            current.to_string()
        } else {
            format!("{}-{lane_tag}.0", stable_part(current_version))
        });
    }
    let target = stable_target(&parsed, cumulative_bump);
    let next_n = next_prerelease_number(current_version, &target, lane_tag)?;
    Ok(format!("{target}-{lane_tag}.{next_n}"))
}

/// The version a package off every lane releases at.
fn stable_release_version(
    current: &str,
    current_version: &ParsedVersion,
    bump_type: ReleaseBumpType,
    cumulative_bump: ReleaseBumpType,
    first_release: bool,
) -> String {
    if first_release {
        return current.to_string();
    }
    if current_version.version().pre_release.is_empty() {
        return inc_stable(current_version, bump_type);
    }
    // Graduation: the accumulated stable version the lane was building
    // toward.
    escalate_stable_target(&stable_part(current_version.version()), cumulative_bump)
}

/// The stable version `bump_type` lands on, whether it bumps a stable
/// version or escalates the target a prerelease was building toward.
fn stable_target(current_version: &ParsedVersion, bump_type: ReleaseBumpType) -> String {
    if current_version.version().pre_release.is_empty() {
        inc_stable(current_version, bump_type)
    } else {
        escalate_stable_target(&stable_part(current_version.version()), bump_type)
    }
}

fn is_prerelease_on_lane(version: &Version, lane_tag: &str) -> bool {
    // semver parses an all-digit prerelease identifier as a number, so match the
    // tag comparison in `next_prerelease_number`.
    match version.pre_release.first() {
        Some(Identifier::AlphaNumeric(tag)) => tag == lane_tag,
        Some(Identifier::Numeric(tag)) => tag.to_string() == lane_tag,
        None => false,
    }
}

fn inc_stable(version: &ParsedVersion, bump_type: ReleaseBumpType) -> String {
    match bump_type {
        ReleaseBumpType::Major => version.next_major(),
        ReleaseBumpType::Minor => version.next_minor(),
        ReleaseBumpType::Patch => version.next_patch(),
    }
    .to_string()
}

/// Re-derives the stable version a lane is building toward when the
/// cumulative bump escalates. The invariant: the stable part of the current
/// prerelease already reflects the previous cumulative bump applied to the
/// version the lane started from, so only an escalation changes it.
fn escalate_stable_target(target: &str, cumulative_bump: ReleaseBumpType) -> String {
    let target_version = ParsedVersion::parse(target).expect("stable parts are valid versions");
    let numbers = target_version.version();
    match cumulative_bump {
        ReleaseBumpType::Major => {
            if numbers.minor == 0 && numbers.patch == 0 {
                target.to_string()
            } else {
                target_version.next_major().to_string()
            }
        }
        ReleaseBumpType::Minor => {
            if numbers.patch == 0 {
                target.to_string()
            } else {
                target_version.next_minor().to_string()
            }
        }
        ReleaseBumpType::Patch => target.to_string(),
    }
}

fn stable_part(version: &Version) -> String {
    format!("{}.{}.{}", version.major, version.minor, version.patch)
}

pub(super) fn next_prerelease_number(
    current: &Version,
    target: &str,
    lane_tag: &str,
) -> Result<u64, LaneOverflow> {
    if current.pre_release.is_empty() || stable_part(current) != target {
        return Ok(0);
    }
    // semver parses an all-digit prerelease identifier as a number, so the
    // tag comparison must not be strict about the identifier kind.
    let current_tag = match current.pre_release.first() {
        Some(Identifier::AlphaNumeric(tag)) => tag.clone(),
        Some(Identifier::Numeric(tag)) => tag.to_string(),
        None => return Ok(0),
    };
    if current_tag != lane_tag {
        return Ok(0);
    }
    let Some(Identifier::Numeric(current_n)) = current.pre_release.get(1) else {
        return Ok(0);
    };
    current_n
        .checked_add(1)
        .ok_or_else(|| LaneOverflow {
            current_version: current.to_string(),
            lane: lane_tag.to_string(),
        })
}

/// A lane whose prerelease number cannot advance past `current_version`.
#[derive(Debug, Clone)]
pub(super) struct LaneOverflow {
    current_version: String,
    lane: String,
}

impl From<LaneOverflow> for VersioningError {
    fn from(LaneOverflow { current_version, lane }: LaneOverflow) -> Self {
        VersioningError::PrereleaseOverflow { current_version, lane }
    }
}

/// Packages that a planning pass could not version, each with the overflow
/// that stopped it. Bump propagation may still give them a version in a
/// later pass, so only [`reject_unversioned_packages`] turns them into a
/// failure.
pub(super) type VersionErrors = BTreeMap<String, LaneOverflow>;

/// Fails the plan if a planned package has no version, or if a package in
/// `errors` has a version that is not newer than its current one.
pub(super) fn reject_unversioned_packages(
    participants: &BTreeMap<String, Participant<'_>>,
    state: &BTreeMap<String, BumpState>,
    mut errors: VersionErrors,
    new_versions: &BTreeMap<String, String>,
) -> Result<(), VersioningError> {
    let rejected = state
        .keys()
        .find(|dir| {
            let Some(new_version) = new_versions.get(*dir) else {
                return true;
            };
            errors.contains_key(*dir)
                && !advances(participants[dir.as_str()].current_version, new_version)
        });
    match rejected {
        None => Ok(()),
        Some(dir) => Err(errors
            .remove(dir)
            .expect("a package lacks a version only after a recorded overflow")
            .into()),
    }
}

fn advances(current_version: &str, new_version: &str) -> bool {
    let current = Version::parse(current_version).expect("participants have valid versions");
    Version::parse(new_version).is_ok_and(|version| version > current)
}

pub(super) fn apply_fixed_group_versions(
    participants: &BTreeMap<String, Participant<'_>>,
    state: &BTreeMap<String, BumpState>,
    new_versions: &mut BTreeMap<String, String>,
    cumulative_bump: &dyn Fn(&str, ReleaseBumpType) -> ReleaseBumpType,
    fixed_groups: &[Vec<String>],
    lanes_by_dir: &BTreeMap<String, String>,
) -> VersionErrors {
    let mut errors = VersionErrors::new();
    for group in fixed_groups {
        let Some(group_bump) = max_bump_type_of(
            group
                .iter()
                .filter_map(|dir| {
                    state.get(dir).map(|entry| cumulative_bump(dir, entry.bump_type))
                }),
        ) else {
            continue;
        };
        match shared_group_version(participants, group, group_bump, lanes_by_dir) {
            Ok(None) => {}
            Ok(Some(shared_version)) => {
                for dir in group
                    .iter()
                    .filter(|dir| state.contains_key(*dir))
                {
                    new_versions.insert(dir.clone(), shared_version.clone());
                }
            }
            // Recorded for every member, including any that join the plan in
            // a later pass.
            Err(overflow) => {
                for dir in group {
                    new_versions.remove(dir);
                    errors.insert(dir.clone(), overflow.clone());
                }
            }
        }
    }
    errors
}

/// The one version every member of a fixed group releases at: the group's
/// highest current version, bumped, and on a lane numbered past every
/// member's own prerelease.
fn shared_group_version(
    participants: &BTreeMap<String, Participant<'_>>,
    group: &[String],
    group_bump: ReleaseBumpType,
    lanes_by_dir: &BTreeMap<String, String>,
) -> Result<Option<String>, LaneOverflow> {
    let current_of = |dir: &String| {
        ParsedVersion::parse(participants[dir.as_str()].current_version)
            .expect("participants have valid versions")
    };
    let Some(highest_current) = group
        .iter()
        .map(current_of)
        .max_by(|left, right| left.version().cmp(right.version()))
    else {
        return Ok(None);
    };
    let target = stable_target(&highest_current, group_bump);

    let Some(lane_tag) = group
        .first()
        .and_then(|dir| lanes_by_dir.get(dir))
    else {
        return Ok(Some(target));
    };
    let mut next_n = 0;
    for dir in group {
        next_n = next_n.max(next_prerelease_number(current_of(dir).version(), &target, lane_tag)?);
    }
    Ok(Some(format!("{target}-{lane_tag}.{next_n}")))
}

/// The range that pnpm materializes for a workspace: spec at pack time,
/// given the dependency's version at the dependent's previous release.
/// Dependent propagation republishes the dependent whenever the dependency's
/// new version falls outside this range.
#[must_use]
pub fn materialize_workspace_range(spec: &str, dep_current_version: &str) -> Option<String> {
    let (_, range) = split_workspace_spec(spec)?;
    Some(match range {
        "^" => format!("^{dep_current_version}"),
        "~" => format!("~{dep_current_version}"),
        "*" | "" => dep_current_version.to_string(),
        explicit => explicit.to_string(),
    })
}

fn split_workspace_spec(spec: &str) -> Option<(Option<&str>, &str)> {
    let rest = spec.strip_prefix("workspace:")?;
    let alias = parse_workspace_spec_alias(rest);
    Some((alias, alias.map_or(rest, |name| &rest[name.len() + 1..])))
}

pub(crate) fn updated_workspace_spec(
    alias: &str,
    spec: &str,
    updates: &std::collections::HashMap<&str, &str>,
) -> Option<String> {
    let (target, range) = split_workspace_spec(spec)?;
    let next = updates.get(target.unwrap_or(alias))?;
    if matches!(range, "" | "*" | "^" | "~") {
        return None;
    }
    let parsed = parse_strict_semver_range(range)?;
    if Version::parse(next).ok()?.satisfies(&parsed) {
        return None;
    }
    let version = range
        .strip_prefix(['^', '~'])
        .unwrap_or(range);
    if Version::parse(version.trim()).is_ok() {
        Some(format!("{}{next}", spec.strip_suffix(version)?))
    } else {
        Some(format!("{spec} || {next}"))
    }
}

pub(super) fn range_accepts(range: &str, version: &str) -> bool {
    let (Some(range), Ok(version)) = (parse_strict_semver_range(range), Version::parse(version))
    else {
        return false;
    };
    version.satisfies(&range)
}

pub(super) fn enforce_max_bump(
    releases: &[PlannedRelease],
    versioning: Option<&VersioningSettings>,
) -> Result<(), VersioningError> {
    let Some(max_bump) = versioning.and_then(|settings| settings.max_bump) else {
        return Ok(());
    };
    for release in releases {
        let effective_bump = effective_bump_class(&release.version);
        if effective_bump <= max_bump {
            continue;
        }
        let intent_files: Vec<String> = release.intents
            .iter()
            .filter(|intent| {
                intent.releases
                    .values()
                    .any(|bump| bump.release() == Some(effective_bump))
            })
            .map(|intent| intent.file_path.display().to_string())
            .collect();
        let raised_by = if intent_files.is_empty() {
            format!(
                "constraint chain: {}",
                release.causes
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<String>>()
                    .join(", "),
            )
        } else {
            format!("intent file(s) {}", intent_files.join(", "))
        };
        return Err(VersioningError::MaxBumpExceeded {
            pkg_name: release.name.clone(),
            bump_type: effective_bump.to_string(),
            max_bump: max_bump.to_string(),
            raised_by,
        });
    }
    Ok(())
}

/// The bump class a release actually applies. Fixed-group version sharing
/// and lane escalation can move a version further than the package's own
/// declared or propagated bump, so the cap compares against the real
/// distance between the current and the new version as well.
fn effective_bump_class(release: &crate::ReleaseVersion) -> ReleaseBumpType {
    let (Ok(current), Ok(new_version)) =
        (Version::parse(&release.current), Version::parse(&release.next))
    else {
        return release.bump;
    };
    let diff_class = if new_version.major != current.major {
        Some(ReleaseBumpType::Major)
    } else if new_version.minor != current.minor {
        Some(ReleaseBumpType::Minor)
    } else if new_version.patch != current.patch {
        Some(ReleaseBumpType::Patch)
    } else {
        None
    };
    diff_class
        .into_iter()
        .chain([release.bump])
        .max()
        .unwrap_or(release.bump)
}
