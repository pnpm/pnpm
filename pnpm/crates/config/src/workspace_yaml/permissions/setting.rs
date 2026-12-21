use super::{
    super::map_settings::{
        RuleEntry,
        RuleMapEntries,
        UnusedEntry,
    },
    PackagePermissions,
};
use indexmap::IndexMap;
use pnpm_workspace::map_settings::{
    PermissionRules,
    RuleSettings,
    UnusedPermissionsPolicy,
};
use serde::{
    Deserialize,
    Deserializer,
    de::Error,
};

type PackageRules = IndexMap<String, PackagePermissions>;
type Entries = RuleMapEntries<UnusedPermissionsPolicy, PackagePermissions>;

/// Read the selector map or a rules section. A package named `rules` may
/// still have its own build or skill decision in the shorthand.
pub fn deserialize_permissions<'de, Deser: Deserializer<'de>>(
    source: Deser,
) -> Result<Option<PermissionRules<PackageRules>>, Deser::Error> {
    Option::<Entries>::deserialize(source)?.map(into_rules).transpose()
}

fn disambiguate_empty_rules(entries: &mut Entries) {
    let has_package_sibling =
        !entries.packages.is_empty() || matches!(entries.unused, Some(UnusedEntry::Package(_)));
    if has_package_sibling
        && matches!(&entries.rules, Some(RuleEntry::Nested(rules)) if rules.is_empty())
    {
        entries.rules = Some(RuleEntry::Package(PackagePermissions::default()));
    }
}

fn into_rules<Err: Error>(mut entries: Entries) -> Result<PermissionRules<PackageRules>, Err> {
    disambiguate_empty_rules(&mut entries);
    let mut packages = entries.packages;
    match entries.rules {
        Some(RuleEntry::Nested(rules)) => {
            if !packages.is_empty() {
                return Err(Err::custom("put all package permissions inside permissions.rules"));
            }
            let unused = match entries.unused {
                Some(UnusedEntry::Policy(policy)) => Some(policy),
                None => None,
                Some(UnusedEntry::Package(_)) => {
                    return Err(Err::custom("permissions.unused must be warn, ignore, or prune"));
                }
            };
            Ok(PermissionRules::Section(RuleSettings { rules, unused }))
        }
        marker => {
            if let Some(RuleEntry::Package(entry)) = marker {
                packages.insert("rules".to_string(), entry);
            }
            match entries.unused {
                Some(UnusedEntry::Package(entry)) => {
                    packages.insert("unused".to_string(), entry);
                }
                Some(UnusedEntry::Policy(_)) => {
                    return Err(Err::custom("permissions.unused requires permissions.rules"));
                }
                None => {}
            }
            Ok(PermissionRules::Flat(packages))
        }
    }
}
