use super::{
    BTreeMap,
    BumpState,
    LaneOverflow,
    Participant,
    ResolvedEpic,
    Version,
    VersionErrors,
    VersioningError,
    next_prerelease_number,
};

/// The band floor (`new_major × 100`) an epic re-bases its members to, or
/// `None` when no re-base is due. A re-base fires only when the lead releases
/// to a new, higher *stable* major in this plan; a prerelease lead version
/// (the lead on a lane) defers the re-base until its stable release.
pub(super) fn epic_rebase_floor(
    epic: &ResolvedEpic,
    participants: &BTreeMap<String, Participant<'_>>,
    new_versions: &BTreeMap<String, String>,
) -> Option<u64> {
    let lead = participants.get(epic.lead_dir.as_str())?;
    let new_lead = Version::parse(new_versions.get(&epic.lead_dir)?).ok()?;
    if !new_lead.pre_release.is_empty() {
        return None;
    }
    let current_major = epic_lead_band_major(&Version::parse(lead.current_version).ok()?);
    (new_lead.major > current_major).then_some(new_lead.major * 100)
}

fn epic_lead_band_major(version: &Version) -> u64 {
    if !version.pre_release.is_empty() && version.minor == 0 && version.patch == 0 {
        version.major.saturating_sub(1)
    } else {
        version.major
    }
}

/// Overrides the computed version of every bumped epic member with the band
/// floor when its lead crosses to a new stable major. A member on a lane
/// re-bases to a prerelease of the floor; every other member to `floor.0.0`.
pub(super) fn apply_epic_band_versions(
    participants: &BTreeMap<String, Participant<'_>>,
    state: &BTreeMap<String, BumpState>,
    new_versions: &mut BTreeMap<String, String>,
    epics: &[ResolvedEpic],
    lanes_by_dir: &BTreeMap<String, String>,
) -> VersionErrors {
    let mut errors = VersionErrors::new();
    for epic in epics {
        let Some(floor) = epic_rebase_floor(epic, participants, new_versions) else {
            continue;
        };
        let target = format!("{floor}.0.0");
        for member_dir in epic.member_dirs
            .iter()
            .filter(|dir| state.contains_key(*dir))
        {
            let current_version = participants[member_dir.as_str()].current_version;
            match rebased_member_version(current_version, &target, lanes_by_dir.get(member_dir)) {
                Ok(version) => {
                    new_versions.insert(member_dir.clone(), version);
                }
                Err(error) => {
                    new_versions.remove(member_dir);
                    errors.insert(member_dir.clone(), error);
                }
            }
        }
    }
    errors
}

/// The version a member re-bases to: `target` itself off every lane, or the
/// next prerelease of `target` on its lane.
fn rebased_member_version(
    current_version: &str,
    target: &str,
    lane_tag: Option<&String>,
) -> Result<String, LaneOverflow> {
    let Some(lane_tag) = lane_tag else {
        return Ok(target.to_string());
    };
    let current = Version::parse(current_version).expect("participants have valid versions");
    let next_n = next_prerelease_number(&current, target, lane_tag)?;
    Ok(format!("{target}-{lane_tag}.{next_n}"))
}

/// The band of member majors an epic permits, `[lead_major*100,
/// lead_major*100+99]`, where `lead_major` is the major the plan establishes
/// for the lead; its re-based major when the lead crosses to a new stable
/// major, otherwise the lead's current major (a prerelease lead does not open
/// the next band).
pub(super) struct EpicBand {
    pub(super) major: u64,
    pub(super) low: u64,
    pub(super) high: u64,
}

impl EpicBand {
    pub(super) fn contains(&self, member_major: u64) -> bool {
        (self.low..=self.high).contains(&member_major)
    }
}

pub(super) fn epic_band(
    epic: &ResolvedEpic,
    participants: &BTreeMap<String, Participant<'_>>,
    new_versions: &BTreeMap<String, String>,
) -> EpicBand {
    let major = match epic_rebase_floor(epic, participants, new_versions) {
        Some(floor) => floor / 100,
        None => epic_lead_band_major(
            &Version::parse(participants[epic.lead_dir.as_str()].current_version)
                .expect("participants have valid versions"),
        ),
    };
    let low = major * 100;
    EpicBand { major, low, high: low + 99 }
}

/// Enforces that every released member's new major stays inside its epic's
/// band. The re-base already keeps members in band when the lead moves; this
/// guards the other direction, an ordinary `major` intent that would carry a
/// member over the band ceiling (`1199.x` -> `1200.0.0` while the lead is
/// still on 11) is rejected rather than silently landing in the next band.
pub(super) fn enforce_epic_bands(
    epics: &[ResolvedEpic],
    participants: &BTreeMap<String, Participant<'_>>,
    new_versions: &BTreeMap<String, String>,
) -> Result<(), VersioningError> {
    for epic in epics {
        let band = epic_band(epic, participants, new_versions);
        for member_dir in &epic.member_dirs {
            let Some(member_version) = new_versions.get(member_dir) else {
                continue;
            };
            let member_major =
                Version::parse(member_version).expect("participants have valid versions").major;
            if !band.contains(member_major) {
                return Err(VersioningError::EpicOutOfBand {
                    pkg_name: participants[member_dir.as_str()].name.to_string(),
                    new_version: member_version.clone(),
                    member_major,
                    lead: epic.lead_ref.clone(),
                    band_major: band.major,
                });
            }
        }
    }
    Ok(())
}
