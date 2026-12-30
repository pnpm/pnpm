use super::{
    Delegation,
    INCLUDE_KEY,
    Include,
    IncludeError,
    IncludeSource,
    SETTINGS_FORBIDDEN_TO_PACKAGES,
    SettingSlot,
    WorkspaceIncludes,
    selector::defined_slots,
};
use std::{
    collections::BTreeMap,
    path::Path,
};
use yaml_serde::Mapping;

/// Which source owns each setting of a workspace.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Ownership {
    /// Slots a setting list reserves, by the include that lists them.
    reserved: BTreeMap<SettingSlot, usize>,
    /// Slots a file defines without a reservation.
    defined: BTreeMap<SettingSlot, Claimant>,
}

/// The source that owns a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingOwner<'a> {
    /// No source delegates or defines the setting.
    Unowned,
    /// The root manifest defines the setting.
    Root,
    /// An included source owns the setting.
    Include(&'a IncludeSource),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Claimant {
    Root,
    Include(usize),
}

impl Claimant {
    fn for_path(includes: &[Include], path: &Path) -> Result<Self, IncludeError> {
        for (index, include) in includes.iter().enumerate() {
            let IncludeSource::Local { spec, path: candidate } = &include.source else { continue };
            if candidate == path
                || same_file::is_same_file(candidate, path)
                    .map_err(|source| IncludeError::ReadFragment { spec: spec.clone(), source })?
            {
                return Ok(Self::Include(index));
            }
        }
        Ok(Self::Root)
    }
}

impl WorkspaceIncludes {
    /// Check that writing the setting into `path` respects every slot the new value defines.
    pub fn check_setting_write(
        &self,
        path: &Path,
        key: &str,
        value: &yaml_serde::Value,
    ) -> Result<(), IncludeError> {
        let claimant = Claimant::for_path(&self.includes, path)?;
        for slot in defined_slots(key, value) {
            check_permitted(claimant, key, &slot, &self.includes)?;
            self.ownership.check_slot(claimant, &slot, &self.includes)?;
        }
        Ok(())
    }
}

impl Ownership {
    /// Check every reservation and definition and record its owner.
    ///
    /// `fragments` pairs each local source's settings with its index in
    /// `includes`.
    pub(super) fn build(
        root: &Mapping,
        includes: &[Include],
        fragments: &[(usize, Mapping)],
    ) -> Result<Self, IncludeError> {
        let mut ownership = Ownership::default();
        for (position, include) in includes.iter().enumerate() {
            if let Delegation::Listed(slots) = &include.delegation {
                ownership.reserve(position, slots, includes)?;
            }
        }
        ownership.define(Claimant::Root, root, includes)?;
        for (position, fragment) in fragments {
            ownership.define(Claimant::Include(*position), fragment, includes)?;
        }
        Ok(ownership)
    }

    /// Check that a config dependency's entry defines only settings it is
    /// permitted and no other source owns, and record it as their owner. A
    /// package's `patchedDependencies` slots are shared with the local owner.
    pub(super) fn define_package_entry(
        &mut self,
        position: usize,
        settings: &Mapping,
        includes: &[Include],
    ) -> Result<(), IncludeError> {
        let claimant = Claimant::Include(position);
        for (key, value) in settings {
            let Some(key) = key.as_str() else {
                continue;
            };
            for slot in defined_slots(key, value) {
                check_permitted(claimant, key, &slot, includes)?;
                if !is_shareable_with_package(&slot) {
                    self.define_slot(claimant, slot, includes)?;
                }
            }
        }
        Ok(())
    }

    /// Every slot a source reserves or defines.
    pub fn slots(&self) -> impl Iterator<Item = &SettingSlot> {
        self.reserved.keys().chain(self.defined.keys())
    }

    /// The source that owns `slot`.
    #[must_use]
    pub fn owner<'a>(&self, slot: &SettingSlot, includes: &'a [Include]) -> SettingOwner<'a> {
        let reserved = self.reservation_of(slot);
        let claimant = match reserved {
            Some(position)
                if is_shareable_with_package(slot)
                    && matches!(includes[position].source, IncludeSource::Package(_)) =>
            {
                self.defined.get(slot).copied()
            }
            Some(position) => Some(Claimant::Include(position)),
            None => self.defined.get(slot).copied(),
        };
        match claimant {
            None => SettingOwner::Unowned,
            Some(Claimant::Root) => SettingOwner::Root,
            Some(Claimant::Include(position)) => SettingOwner::Include(&includes[position].source),
        }
    }

    /// The include that reserves `slot`, directly or through a reservation of
    /// every catalog.
    fn reservation_of(&self, slot: &SettingSlot) -> Option<usize> {
        self.reserved
            .get(slot)
            .copied()
            .or_else(|| match slot {
                SettingSlot::Catalog(_) => self.reserved.get(&SettingSlot::AllCatalogs).copied(),
                _ => None,
            })
    }

    fn reserve(
        &mut self,
        position: usize,
        slots: &[SettingSlot],
        includes: &[Include],
    ) -> Result<(), IncludeError> {
        for slot in slots {
            self.reserve_slot(position, slot, includes)?;
        }
        Ok(())
    }

    fn reserve_slot(
        &mut self,
        position: usize,
        slot: &SettingSlot,
        includes: &[Include],
    ) -> Result<(), IncludeError> {
        let overlapping = self.reserved
            .iter()
            .find(|(reserved, _)| reserved.covers(slot) || slot.covers(reserved));
        let Some((reserved, &other)) = overlapping else {
            self.reserved.insert(slot.clone(), position);
            return Ok(());
        };
        let both_local = !matches!(includes[other].source, IncludeSource::Package(_))
            && !matches!(includes[position].source, IncludeSource::Package(_));
        if !is_shareable_with_package(slot) || both_local {
            return Err(IncludeError::DuplicateSetting {
                setting: reserved.min(slot).to_string(),
                first: format!("delegated to {}", includes[other].source),
                second: format!("delegated to {}", includes[position].source),
            });
        }
        if !matches!(includes[position].source, IncludeSource::Package(_)) {
            self.reserved.insert(slot.clone(), position);
        }
        Ok(())
    }

    fn define(
        &mut self,
        claimant: Claimant,
        settings: &Mapping,
        includes: &[Include],
    ) -> Result<(), IncludeError> {
        for (key, value) in settings {
            let Some(key) = key.as_str() else {
                continue;
            };
            if key == INCLUDE_KEY {
                continue;
            }
            for slot in defined_slots(key, value) {
                check_permitted(claimant, key, &slot, includes)?;
                self.define_slot(claimant, slot, includes)?;
            }
        }
        Ok(())
    }

    fn define_slot(
        &mut self,
        claimant: Claimant,
        slot: SettingSlot,
        includes: &[Include],
    ) -> Result<(), IncludeError> {
        self.check_slot(claimant, &slot, includes)?;
        let package_reservation = self
            .reservation_of(&slot)
            .is_some_and(|owner| {
                is_shareable_with_package(&slot)
                    && matches!(includes[owner].source, IncludeSource::Package(_))
            });
        if self.reservation_of(&slot).is_none() || package_reservation {
            self.defined.insert(slot, claimant);
        }
        Ok(())
    }

    fn check_slot(
        &self,
        claimant: Claimant,
        slot: &SettingSlot,
        includes: &[Include],
    ) -> Result<(), IncludeError> {
        let describe = |claimant| describe_claimant(claimant, includes);
        if let Some(owner) = self
            .reservation_of(slot)
            .filter(|&owner| {
                claimant != Claimant::Include(owner)
                    && (!is_shareable_with_package(slot)
                        || !matches!(includes[owner].source, IncludeSource::Package(_)))
            })
        {
            return Err(IncludeError::DuplicateSetting {
                setting: slot.to_string(),
                first: format!("delegated to {}", describe(Claimant::Include(owner))),
                second: format!("defined in {}", describe(claimant)),
            });
        }
        if let Some(&other) = self.defined
            .get(slot)
            .filter(|&&other| other != claimant)
        {
            return Err(IncludeError::DuplicateSetting {
                setting: slot.to_string(),
                first: format!("defined in {}", describe(other)),
                second: format!("defined in {}", describe(claimant)),
            });
        }
        Ok(())
    }
}

/// An included source may define only the slots it is permitted.
fn check_permitted(
    claimant: Claimant,
    key: &str,
    slot: &SettingSlot,
    includes: &[Include],
) -> Result<(), IncludeError> {
    let Claimant::Include(position) = claimant else {
        return Ok(());
    };
    let include = &includes[position];
    if matches!(include.source, IncludeSource::Package(_))
        && let SettingSlot::Setting(name) = slot
        && SETTINGS_FORBIDDEN_TO_PACKAGES.contains(&name.as_str())
    {
        return Err(IncludeError::ForbiddenPackageSetting {
            name: match &include.source {
                IncludeSource::Package(name) => name.clone(),
                IncludeSource::Local { .. } => include.source.to_string(),
            },
            setting: name.clone(),
        });
    }
    if include.permits(key, slot) {
        return Ok(());
    }
    Err(IncludeError::SettingNotDelegated {
        setting: slot.to_string(),
        spec: include.source.to_string(),
    })
}

fn is_shareable_with_package(slot: &SettingSlot) -> bool {
    matches!(
        slot,
        SettingSlot::Setting(name)
            if matches!(name.as_str(), "patchedDependencies" | "patchedDependencies.unused"),
    )
}

fn describe_claimant(claimant: Claimant, includes: &[Include]) -> String {
    match claimant {
        Claimant::Root => crate::WORKSPACE_MANIFEST_FILENAME.to_string(),
        Claimant::Include(position) => includes[position].source.to_string(),
    }
}
