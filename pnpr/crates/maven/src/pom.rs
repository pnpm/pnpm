use crate::{
    MavenError,
    xml::{
        XmlElement,
        parse_xml,
    },
};
use serde::Deserialize;
use std::collections::BTreeMap;

const MAX_PROPERTY_PASSES: usize = 8;

/// Key fields read from an uploaded POM file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PomSummary {
    pub group_id: String,
    pub artifact_id: String,
    pub version: String,
    pub packaging: Option<String>,
}

/// Parses a POM document and verifies that its effective coordinates match the upload path.
pub fn verify_pom_coordinates(
    bytes: &[u8],
    expected_group_id: &str,
    expected_artifact_id: &str,
    expected_version: &str,
) -> Result<PomSummary, MavenError> {
    let root = parse_xml(bytes)?;
    if root.local_name() != "project" {
        return Err(MavenError::InvalidPom("POM root element must be <project>".to_owned()));
    }
    let parent = root.child("parent");
    let raw_group_id = resolve_field(&root, parent, "groupId")?;
    let raw_artifact_id = root
        .child_text("artifactId")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| MavenError::InvalidPom("POM is missing <artifactId>".to_owned()))?;
    let raw_version = resolve_field(&root, parent, "version")?;

    let raw_coords = (raw_group_id, raw_artifact_id, raw_version);
    let props = collect_pom_properties(&root, parent, raw_coords);
    let group_id = resolve_coordinate("groupId", raw_group_id.to_owned(), &props)?;
    let artifact_id = resolve_coordinate("artifactId", raw_artifact_id.to_owned(), &props)?;
    let version = resolve_coordinate("version", raw_version.to_owned(), &props)?;

    check_match("groupId", &group_id, expected_group_id)?;
    check_match("artifactId", &artifact_id, expected_artifact_id)?;
    check_match("version", &version, expected_version)?;

    let packaging = root
        .child_text("packaging")
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    Ok(PomSummary { group_id, artifact_id, version, packaging })
}

/// Parses a Gradle `.module` metadata file and verifies its `component` coordinates match the upload path.
pub fn verify_gradle_module_coordinates(
    bytes: &[u8],
    expected_group_id: &str,
    expected_artifact_id: &str,
    expected_version: &str,
) -> Result<(), MavenError> {
    #[derive(Deserialize)]
    struct ModuleFile {
        component: Option<Component>,
    }

    #[derive(Deserialize)]
    struct Component {
        group: Option<String>,
        module: Option<String>,
        version: Option<String>,
    }

    let parsed: ModuleFile = serde_json::from_slice(bytes)
        .map_err(|_| MavenError::InvalidPom("invalid Gradle module metadata JSON".to_owned()))?;
    let Some(component) = parsed.component else {
        return Err(MavenError::InvalidPom(
            "Gradle module metadata is missing component coordinates".to_owned(),
        ));
    };
    let group = component.group.as_deref().unwrap_or("");
    let module = component.module.as_deref().unwrap_or("");
    let version = component.version.as_deref().unwrap_or("");
    check_match("component.group", group, expected_group_id)?;
    check_match("component.module", module, expected_artifact_id)?;
    check_match("component.version", version, expected_version)?;
    Ok(())
}

fn resolve_field<'a>(
    root: &'a XmlElement,
    parent: Option<&'a XmlElement>,
    field: &str,
) -> Result<&'a str, MavenError> {
    root.child_text(field)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            parent
                .and_then(|element| element.child_text(field))
                .filter(|val| !val.is_empty())
        })
        .ok_or_else(|| MavenError::InvalidPom(format!("POM is missing <{field}>")))
}

fn check_match(field: &str, actual: &str, expected: &str) -> Result<(), MavenError> {
    if actual != expected {
        return Err(MavenError::CoordinateMismatch {
            field: field.to_owned(),
            expected: expected.to_owned(),
            actual: actual.to_owned(),
        });
    }
    Ok(())
}

fn collect_pom_properties(
    root: &XmlElement,
    parent: Option<&XmlElement>,
    (raw_group, raw_artifact, raw_version): (&str, &str, &str),
) -> BTreeMap<String, String> {
    let mut props = BTreeMap::new();
    if let Some(properties) = root.child("properties") {
        for entry in &properties.children {
            props.insert(entry.local_name().to_owned(), entry.text.trim().to_owned());
        }
    }
    insert_parent_props(&mut props, parent);
    props.entry("project.groupId".to_owned()).or_insert_with(|| raw_group.to_owned());
    props.entry("project.artifactId".to_owned()).or_insert_with(|| raw_artifact.to_owned());
    props.entry("project.version".to_owned()).or_insert_with(|| raw_version.to_owned());
    props
}

fn insert_parent_props(props: &mut BTreeMap<String, String>, parent: Option<&XmlElement>) {
    let Some(parent_elem) = parent else {
        return;
    };
    for field in ["groupId", "artifactId", "version"] {
        if let Some(value) = parent_elem
            .child_text(field)
            .filter(|val| !val.is_empty())
        {
            props.insert(format!("project.parent.{field}"), value.to_owned());
        }
    }
}

fn resolve_coordinate(
    field: &str,
    mut current: String,
    props: &BTreeMap<String, String>,
) -> Result<String, MavenError> {
    for _ in 0..MAX_PROPERTY_PASSES {
        let Some(start) = current.find("${") else {
            return Ok(current);
        };
        let Some(rel_end) = current[start + 2..].find('}') else {
            return Err(MavenError::InvalidPom(format!("POM <{field}> has unterminated property")));
        };
        let key = &current[start + 2..start + 2 + rel_end];
        let Some(replacement) = props.get(key) else {
            return Err(MavenError::InvalidPom(format!(
                "POM <{field}> references unresolved property ${{{key}}}",
            )));
        };
        if replacement.contains(&format!("${{{key}}}")) {
            return Err(MavenError::InvalidPom(format!(
                "POM <{field}> has cyclic property reference ${{{key}}}",
            )));
        }
        current.replace_range(start..=(start + 2 + rel_end), replacement);
    }
    if !current.contains("${") {
        return Ok(current);
    }
    Err(MavenError::InvalidPom(format!("POM <{field}> exceeds property substitution depth limit")))
}
