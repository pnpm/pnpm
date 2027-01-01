use super::{
    init_section::insert_section_nulls,
    overlay_some,
    settings::WorkspaceSettings,
};
use crate::VirtualStoreType;
use pnpm_workspace::VIRTUAL_STORE_FIELD_ALIASES;
use serde::{
    Deserialize,
    Serialize,
};

/// The `virtualStore` setting: the store type alone, or a section.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum VirtualStoreSetting {
    Type(VirtualStoreType),
    Section(VirtualStoreSettings),
}

/// The `virtualStore` section. Each field wins over its flat counterpart in
/// [`VIRTUAL_STORE_FIELD_ALIASES`].
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VirtualStoreSettings {
    #[serde(rename = "type")]
    pub store_type: Option<VirtualStoreType>,
    pub dir: Option<String>,
    pub dir_max_length: Option<u64>,
}

impl WorkspaceSettings {
    pub(super) fn expand_virtual_store_delta(
        map: &mut serde_json::Map<String, serde_json::Value>,
    ) -> serde_json::Result<()> {
        let Some(value) = map.remove("virtualStore") else { return Ok(()) };
        insert_section_nulls(map, &value, &VIRTUAL_STORE_FIELD_ALIASES);
        let mut settings =
            Self { virtual_store: serde_json::from_value(value)?, ..Self::default() };
        settings.flatten_virtual_store();
        crate::insert_set_fields(map, &settings);
        Ok(())
    }

    pub(super) fn flatten_virtual_store(&mut self) {
        let section = match self.virtual_store.take() {
            None => return,
            Some(VirtualStoreSetting::Type(store_type)) => {
                VirtualStoreSettings { store_type: Some(store_type), ..Default::default() }
            }
            Some(VirtualStoreSetting::Section(section)) => section,
        };
        overlay_some(&mut self.virtual_store_type, section.store_type);
        overlay_some(&mut self.virtual_store_dir, section.dir);
        overlay_some(&mut self.virtual_store_dir_max_length, section.dir_max_length);
    }
}
