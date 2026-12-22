use super::{
    Participant,
    ResolvedEpic,
    versions::{
        LaneOverflow,
        next_prerelease_number,
    },
};
use crate::error::VersioningError;
use node_semver::Version;
use std::collections::BTreeMap;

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
    let current_major = epic_lead_band_major(lead.parsed_version.version());
    (new_lead.major > current_major)
        .then(|| new_lead.major.checked_mul(100))
        .flatten()
}

fn epic_lead_band_major(version: &Version) -> u64 {
    if !version.pre_release.is_empty() && version.minor == 0 && version.patch == 0 {
        version.major.saturating_sub(1)
    } else {
        version.major
    }
}

/// The version a member re-bases to: `target` itself off every lane, or the
/// next prerelease of `target` on its lane.
pub(super) fn rebased_member_version(
    current: &Version,
    target: &str,
    lane_tag: Option<&String>,
) -> Result<String, LaneOverflow> {
    let Some(lane_tag) = lane_tag else {
        return Ok(target.to_string());
    };
    let next_n = next_prerelease_number(current, target, lane_tag)?;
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
        None => epic_lead_band_major(participants[epic.lead_dir.as_str()].parsed_version.version()),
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
        enforce_epic_band(epic, &band, participants, new_versions)?;
    }
    Ok(())
}

fn enforce_epic_band(
    epic: &ResolvedEpic,
    band: &EpicBand,
    participants: &BTreeMap<String, Participant<'_>>,
    new_versions: &BTreeMap<String, String>,
) -> Result<(), VersioningError> {
    if new_versions.len() < epic.member_dirs.len() {
        for (member_dir, member_version) in new_versions {
            if epic.member_dirs.contains(member_dir) {
                check_member_in_band(epic, band, participants, member_dir, member_version)?;
            }
        }
        return Ok(());
    }
    for member_dir in &epic.member_dirs {
        if let Some(member_version) = new_versions.get(member_dir) {
            check_member_in_band(epic, band, participants, member_dir, member_version)?;
        }
    }
    Ok(())
}

fn check_member_in_band(
    epic: &ResolvedEpic,
    band: &EpicBand,
    participants: &BTreeMap<String, Participant<'_>>,
    member_dir: &str,
    member_version: &str,
) -> Result<(), VersioningError> {
    let member_major =
        Version::parse(member_version).expect("participants have valid versions").major;
    if band.contains(member_major) {
        return Ok(());
    }
    Err(VersioningError::EpicOutOfBand {
        pkg_name: participants[member_dir].name.to_string(),
        new_version: member_version.to_string(),
        member_major,
        lead: epic.lead_ref.clone(),
        band_major: band.major,
    })
}
