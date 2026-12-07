use crate::{
    MavenError,
    xml::{
        XmlElement,
        parse_xml,
    },
};
use serde::Deserialize;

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
    let group_id = resolve_field(&root, parent, "groupId")?;
    let artifact_id = root
        .child_text("artifactId")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| MavenError::InvalidPom("POM is missing <artifactId>".to_owned()))?;
    let version = resolve_field(&root, parent, "version")?;

    check_match("groupId", group_id, expected_group_id)?;
    check_match("artifactId", artifact_id, expected_artifact_id)?;
    check_match("version", version, expected_version)?;

    let packaging = root
        .child_text("packaging")
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    Ok(PomSummary {
        group_id: group_id.to_owned(),
        artifact_id: artifact_id.to_owned(),
        version: version.to_owned(),
        packaging,
    })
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
