use crate::{
    Config,
    HoistingLimits,
    NodeLinker,
};
use serde::{
    Deserialize,
    Serialize,
    de::{
        MapAccess,
        Visitor,
        value::MapAccessDeserializer,
    },
};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum NodeLinkerSetting {
    Type(NodeLinker),
    Options(NodeLinkerOptions),
}

impl<'de> Deserialize<'de> for NodeLinkerSetting {
    fn deserialize<Deserializer>(deserializer: Deserializer) -> Result<Self, Deserializer::Error>
    where
        Deserializer: serde::Deserializer<'de>,
    {
        deserializer.deserialize_any(NodeLinkerSettingVisitor)
    }
}

struct NodeLinkerSettingVisitor;

impl<'de> Visitor<'de> for NodeLinkerSettingVisitor {
    type Value = NodeLinkerSetting;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a linker name or an object with linker options")
    }

    fn visit_str<Error>(self, value: &str) -> Result<Self::Value, Error>
    where
        Error: serde::de::Error,
    {
        let linker = match value {
            "isolated" => NodeLinker::Isolated,
            "hoisted" => NodeLinker::Hoisted,
            "pnp" => NodeLinker::Pnp,
            "loaded" => NodeLinker::Loaded,
            _ => {
                return Err(Error::unknown_variant(
                    value,
                    &["isolated", "hoisted", "pnp", "loaded"],
                ));
            }
        };
        Ok(NodeLinkerSetting::Type(linker))
    }

    fn visit_string<Error>(self, value: String) -> Result<Self::Value, Error>
    where
        Error: serde::de::Error,
    {
        self.visit_str(&value)
    }

    fn visit_map<Map>(self, map: Map) -> Result<Self::Value, Map::Error>
    where
        Map: MapAccess<'de>,
    {
        NodeLinkerOptions::deserialize(MapAccessDeserializer::new(map))
            .map(NodeLinkerSetting::Options)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum NodeLinkerOptions {
    Isolated {
        #[serde(default)]
        hoist: Option<HoistSetting>,
    },
    Hoisted {
        #[serde(default)]
        #[serde(rename = "hoistingLimits")]
        hoisting_limits: Option<HoistingLimits>,
    },
    Pnp {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        _marker: Option<()>,
    },
    Loaded {
        #[serde(default)]
        excluded: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum HoistSetting {
    Enabled(bool),
    Patterns(NodeLinkerHoistPatterns),
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeLinkerHoistPatterns {
    pub public: Option<Vec<String>>,
    pub private: Option<Vec<String>>,
    pub workspace_packages: Option<bool>,
}

impl From<NodeLinker> for NodeLinkerSetting {
    fn from(linker: NodeLinker) -> Self {
        Self::Type(linker)
    }
}

impl NodeLinkerSetting {
    /// Apply the selected linker and its options.
    pub fn apply_to(self, config: &mut Config) {
        match self {
            Self::Type(linker) => select_linker(config, linker),
            Self::Options(NodeLinkerOptions::Isolated { hoist }) => {
                select_linker(config, NodeLinker::Isolated);
                apply_isolated_hoist(config, hoist);
            }
            Self::Options(NodeLinkerOptions::Hoisted { hoisting_limits }) => {
                select_linker(config, NodeLinker::Hoisted);
                apply_hoisting_limits(config, hoisting_limits);
            }
            Self::Options(NodeLinkerOptions::Pnp { .. }) => select_linker(config, NodeLinker::Pnp),
            Self::Options(NodeLinkerOptions::Loaded { excluded }) => {
                select_linker(config, NodeLinker::Loaded);
                config.node_linker_excluded = excluded;
            }
        }
    }

    /// The object form for the isolated and hoisted linkers only when a
    /// source used it, so existing `updateConfig` hooks still see a string.
    pub(crate) fn from_resolved(config: &Config) -> Self {
        let configured_as_object =
            config.explicit_settings.get("nodeLinker").is_some_and(serde_json::Value::is_object);
        match config.node_linker {
            NodeLinker::Isolated | NodeLinker::Hoisted if !configured_as_object => {
                Self::Type(config.node_linker)
            }
            NodeLinker::Isolated => {
                Self::Options(NodeLinkerOptions::Isolated { hoist: Some(resolved_hoist(config)) })
            }
            NodeLinker::Hoisted => Self::Options(NodeLinkerOptions::Hoisted {
                hoisting_limits: Some(config.hoisting_limits),
            }),
            NodeLinker::Loaded => Self::Options(NodeLinkerOptions::Loaded {
                excluded: config.node_linker_excluded.clone(),
            }),
            NodeLinker::Pnp => Self::Type(NodeLinker::Pnp),
        }
    }
}

impl NodeLinkerSetting {
    /// Mirror the linker options into the flat settings they alias, the
    /// way the settings resolve them, so code that reads a flat setting
    /// sees the object form too.
    pub(crate) fn mirror_flat_aliases(
        &self,
        target: &mut serde_json::Map<String, serde_json::Value>,
    ) {
        match self {
            Self::Options(NodeLinkerOptions::Isolated { hoist: Some(hoist) }) => {
                mirror_hoist(hoist, target);
            }
            Self::Options(NodeLinkerOptions::Hoisted { hoisting_limits: Some(limits) }) => {
                if let Ok(limits) = serde_json::to_value(limits) {
                    target.insert("hoistingLimits".to_string(), limits);
                }
            }
            _ => {}
        }
    }
}

impl Config {
    /// Drop the flat settings that mirror the recorded `nodeLinker` object
    /// before that object is unset. CLI-owned settings and flat settings
    /// with a different value stay.
    pub fn forget_node_linker_aliases(&mut self) {
        let Some(linker) = self.explicit_settings.get("nodeLinker").cloned() else { return };
        let Ok(linker) = serde_json::from_value::<NodeLinkerSetting>(linker) else { return };
        let mut mirrored = serde_json::Map::new();
        linker.mirror_flat_aliases(&mut mirrored);
        for (key, value) in mirrored {
            if !self.cli_settings.contains(&key) && self.explicit_settings.get(&key) == Some(&value)
            {
                self.explicit_settings.remove(&key);
            }
        }
    }
}

fn mirror_hoist(hoist: &HoistSetting, target: &mut serde_json::Map<String, serde_json::Value>) {
    if let HoistSetting::Patterns(NodeLinkerHoistPatterns {
        workspace_packages: Some(value), ..
    }) = hoist
    {
        target.insert("hoistWorkspacePackages".to_string(), (*value).into());
    }
    let (private, public) = match hoist {
        HoistSetting::Enabled(false) => (Some(Vec::new()), Some(Vec::new())),
        HoistSetting::Enabled(true) => (
            Some(crate::defaults::default_hoist_pattern()),
            Some(crate::defaults::default_public_hoist_pattern()),
        ),
        HoistSetting::Patterns(patterns) => (patterns.private.clone(), patterns.public.clone()),
    };
    if matches!(hoist, HoistSetting::Enabled(false)) {
        target.insert("hoist".to_string(), false.into());
    } else if private
        .as_ref()
        .is_some_and(|private| !private.is_empty())
    {
        target.insert("hoist".to_string(), true.into());
    }
    if let Some(private) = private {
        target.insert("hoistPattern".to_string(), private.into());
    }
    if let Some(public) = public {
        target.insert("publicHoistPattern".to_string(), public.into());
    }
}

fn select_linker(config: &mut Config, linker: NodeLinker) {
    config.node_linker = linker;
    config.node_linker_excluded.clear();
}

/// The patterns that `virtualStoreOnly` restores when it ends, and
/// `hoist: false` only when public hoisting is off too, so a round trip
/// keeps public-only hoisting.
fn resolved_hoist(config: &Config) -> HoistSetting {
    let (private, public) = match &config.hoist_patterns_before_virtual_store_only {
        Some(saved) => (&saved.hoist_pattern, &saved.public_hoist_pattern),
        None => (&config.hoist_pattern, &config.public_hoist_pattern),
    };
    let hoists_publicly = public
        .as_ref()
        .is_some_and(|patterns| !patterns.is_empty());
    if !config.hoist && !hoists_publicly {
        return HoistSetting::Enabled(false);
    }
    HoistSetting::Patterns(NodeLinkerHoistPatterns {
        public: public.clone(),
        private: if config.hoist { private.clone() } else { Some(Vec::new()) },
        workspace_packages: Some(config.hoist_workspace_packages),
    })
}

/// While `virtualStoreOnly` keeps the active patterns empty, the patterns
/// go to the snapshot it restores when it ends.
fn apply_isolated_hoist(config: &mut Config, hoist: Option<HoistSetting>) {
    let Some(hoist) = hoist else { return };
    let (private, public) =
        match config.hoist_patterns_before_virtual_store_only.as_mut() {
            Some(saved) => (&mut saved.hoist_pattern, &mut saved.public_hoist_pattern),
            None => (&mut config.hoist_pattern, &mut config.public_hoist_pattern),
        };
    match hoist {
        HoistSetting::Enabled(false) => {
            config.hoist = false;
            *private = None;
            *public = None;
        }
        HoistSetting::Enabled(true) => {
            config.hoist = true;
            *private = Some(crate::defaults::default_hoist_pattern());
            *public = Some(crate::defaults::default_public_hoist_pattern());
        }
        HoistSetting::Patterns(patterns) => {
            config.hoist_workspace_packages =
                patterns.workspace_packages.unwrap_or(config.hoist_workspace_packages);
            if let Some(patterns) = patterns.private {
                // An empty list hoists nothing without turning `hoist` off,
                // so a higher-priority `hoistPattern` still applies.
                if !patterns.is_empty() {
                    config.hoist = true;
                }
                *private = Some(patterns);
            }
            if let Some(patterns) = patterns.public {
                *public = Some(patterns);
            }
        }
    }
}

fn apply_hoisting_limits(config: &mut Config, hoisting_limits: Option<HoistingLimits>) {
    if let Some(hoisting_limits) = hoisting_limits {
        config.hoisting_limits = hoisting_limits;
    }
}

#[cfg(test)]
mod tests;
