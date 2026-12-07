use crate::{
    MavenError,
    xml::{
        XmlElement,
        escape_xml,
        parse_xml,
    },
};
use serde::{
    Deserialize,
    Serialize,
};
use std::{
    cmp::Ordering,
    fmt::Write as _,
};

/// Parsed `<metadata>` from an artifact-level `maven-metadata.xml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactMetadataXml {
    pub group_id: String,
    pub artifact_id: String,
    pub latest: Option<String>,
    pub release: Option<String>,
    pub last_updated: Option<String>,
    pub versions: Vec<String>,
}

/// Snapshot metadata stored for a `-SNAPSHOT` version directory.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SnapshotMetadata {
    pub timestamp: Option<String>,
    pub build_number: Option<u64>,
    pub local_copy: bool,
    pub last_updated: Option<String>,
    pub snapshot_versions: Vec<SnapshotVersion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uploaded_digests: Option<crate::ArtifactDigests>,
}

/// One `<snapshotVersion>` entry inside snapshot `maven-metadata.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotVersion {
    pub classifier: Option<String>,
    pub extension: String,
    pub value: String,
    pub updated: String,
}

/// Coordinates plus parsed snapshot body from a `<version>-SNAPSHOT/maven-metadata.xml` upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSnapshotMetadata {
    pub group_id: String,
    pub artifact_id: String,
    pub version: String,
    pub snapshot: SnapshotMetadata,
}

/// Parses an artifact-level `maven-metadata.xml` document.
pub fn parse_artifact_metadata(bytes: &[u8]) -> Result<ArtifactMetadataXml, MavenError> {
    let root = parse_metadata_root(bytes)?;
    let group_id = required_text(&root, "groupId")?;
    let artifact_id = required_text(&root, "artifactId")?;
    let versioning = root.child("versioning");
    let latest = optional_text(versioning, "latest");
    let release = optional_text(versioning, "release");
    let last_updated = optional_text(versioning, "lastUpdated");
    let versions = versioning
        .and_then(|node| node.child("versions"))
        .map(|list| {
            list.children("version")
                .map(|node| node.text.trim().to_owned())
                .filter(|text| !text.is_empty())
                .collect()
        })
        .unwrap_or_default();
    Ok(ArtifactMetadataXml { group_id, artifact_id, latest, release, last_updated, versions })
}

/// Parses a snapshot-level `maven-metadata.xml` document.
pub fn parse_snapshot_metadata(bytes: &[u8]) -> Result<ParsedSnapshotMetadata, MavenError> {
    let root = parse_metadata_root(bytes)?;
    let group_id = required_text(&root, "groupId")?;
    let artifact_id = required_text(&root, "artifactId")?;
    let version = required_text(&root, "version")?;
    let snapshot = parse_snapshot_section(root.child("versioning"));
    Ok(ParsedSnapshotMetadata { group_id, artifact_id, version, snapshot })
}

/// Renders an artifact-level `maven-metadata.xml` document from sorted versions.
#[must_use]
pub fn render_artifact_metadata(
    group_id: &str,
    artifact_id: &str,
    mut ordered: Vec<&str>,
    last_updated: Option<&str>,
) -> String {
    ordered.sort_by(|left, right| compare_maven_versions(left, right));
    let latest = ordered.last().copied();
    let release = ordered
        .iter()
        .rev()
        .find(|version| !version.ends_with("-SNAPSHOT"))
        .copied();

    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<metadata>\n");
    let _ = writeln!(xml, "  <groupId>{}</groupId>", escape_xml(group_id));
    let _ = writeln!(xml, "  <artifactId>{}</artifactId>", escape_xml(artifact_id));
    xml.push_str("  <versioning>\n");
    if let Some(latest_ver) = latest {
        let _ = writeln!(xml, "    <latest>{}</latest>", escape_xml(latest_ver));
    }
    if let Some(release_ver) = release {
        let _ = writeln!(xml, "    <release>{}</release>", escape_xml(release_ver));
    }
    xml.push_str("    <versions>\n");
    for version in &ordered {
        let _ = writeln!(xml, "      <version>{}</version>", escape_xml(version));
    }
    xml.push_str("    </versions>\n");
    if let Some(updated) = last_updated {
        let _ = writeln!(xml, "    <lastUpdated>{}</lastUpdated>", escape_xml(updated));
    }
    xml.push_str("  </versioning>\n</metadata>\n");
    xml
}

/// Renders a snapshot-level `maven-metadata.xml` document.
#[must_use]
pub fn render_snapshot_metadata(
    group_id: &str,
    artifact_id: &str,
    version: &str,
    snap: &SnapshotMetadata,
) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<metadata modelVersion=\"1.1.0\">\n",
    );
    let _ = writeln!(xml, "  <groupId>{}</groupId>", escape_xml(group_id));
    let _ = writeln!(xml, "  <artifactId>{}</artifactId>", escape_xml(artifact_id));
    let _ = writeln!(xml, "  <version>{}</version>", escape_xml(version));
    xml.push_str("  <versioning>\n");
    write_snapshot_block(&mut xml, snap);
    if let Some(updated) = snap.last_updated.as_deref() {
        let _ = writeln!(xml, "    <lastUpdated>{}</lastUpdated>", escape_xml(updated));
    }
    write_snapshot_versions_block(&mut xml, &snap.snapshot_versions);
    xml.push_str("  </versioning>\n</metadata>\n");
    xml
}

/// Orders Maven version strings using Maven `ComparableVersion` rules.
#[must_use]
pub fn compare_maven_versions(left: &str, right: &str) -> Ordering {
    let left_items = parse_version_items(left);
    let right_items = parse_version_items(right);
    compare_item_lists(&left_items, &right_items).then_with(|| left.cmp(right))
}

fn parse_metadata_root(bytes: &[u8]) -> Result<XmlElement, MavenError> {
    let root = parse_xml(bytes)?;
    if root.local_name() != "metadata" {
        return Err(MavenError::InvalidMetadata("root element must be <metadata>".to_owned()));
    }
    Ok(root)
}

fn required_text(root: &XmlElement, field: &str) -> Result<String, MavenError> {
    root.child_text(field)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| MavenError::InvalidMetadata(format!("metadata is missing <{field}>")))
}

fn optional_text(element: Option<&XmlElement>, field: &str) -> Option<String> {
    element
        .and_then(|node| node.child_text(field))
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn parse_snapshot_section(versioning: Option<&XmlElement>) -> SnapshotMetadata {
    let snapshot_el = versioning.and_then(|node| node.child("snapshot"));
    let timestamp = optional_text(snapshot_el, "timestamp");
    let build_number = optional_text(snapshot_el, "buildNumber")
        .as_deref()
        .map(str::parse::<u64>)
        .and_then(Result::ok);
    let local_copy = optional_text(snapshot_el, "localCopy").is_some_and(|text| text == "true");
    let last_updated = optional_text(versioning, "lastUpdated");
    let snapshot_versions = parse_snapshot_versions(versioning);
    SnapshotMetadata {
        timestamp,
        build_number,
        local_copy,
        last_updated,
        snapshot_versions,
        uploaded_digests: None,
    }
}

fn parse_snapshot_versions(versioning: Option<&XmlElement>) -> Vec<SnapshotVersion> {
    let Some(list) = versioning.and_then(|node| node.child("snapshotVersions")) else {
        return Vec::new();
    };
    list.children("snapshotVersion")
        .filter_map(|entry| {
            let extension = entry
                .child_text("extension")
                .filter(|val| !val.is_empty())?
                .to_owned();
            let value = entry
                .child_text("value")
                .filter(|val| !val.is_empty())?
                .to_owned();
            let updated = entry
                .child_text("updated")
                .unwrap_or("")
                .to_owned();
            let classifier = entry
                .child_text("classifier")
                .filter(|val| !val.is_empty())
                .map(str::to_owned);
            Some(SnapshotVersion { classifier, extension, value, updated })
        })
        .collect()
}

fn write_snapshot_block(xml: &mut String, snap: &SnapshotMetadata) {
    if snap.timestamp.is_none() && snap.build_number.is_none() && !snap.local_copy {
        return;
    }
    xml.push_str("    <snapshot>\n");
    if let Some(timestamp) = snap.timestamp.as_deref() {
        let _ = writeln!(xml, "      <timestamp>{}</timestamp>", escape_xml(timestamp));
    }
    if let Some(build_number) = snap.build_number {
        let _ = writeln!(xml, "      <buildNumber>{build_number}</buildNumber>");
    }
    if snap.local_copy {
        xml.push_str("      <localCopy>true</localCopy>\n");
    }
    xml.push_str("    </snapshot>\n");
}

fn write_snapshot_versions_block(xml: &mut String, versions: &[SnapshotVersion]) {
    if versions.is_empty() {
        return;
    }
    xml.push_str("    <snapshotVersions>\n");
    for item in versions {
        xml.push_str("      <snapshotVersion>\n");
        if let Some(classifier) = item.classifier.as_deref() {
            let _ = writeln!(xml, "        <classifier>{}</classifier>", escape_xml(classifier));
        }
        let _ = writeln!(xml, "        <extension>{}</extension>", escape_xml(&item.extension));
        let _ = writeln!(xml, "        <value>{}</value>", escape_xml(&item.value));
        if !item.updated.is_empty() {
            let _ = writeln!(xml, "        <updated>{}</updated>", escape_xml(&item.updated));
        }
        xml.push_str("      </snapshotVersion>\n");
    }
    xml.push_str("    </snapshotVersions>\n");
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum VersionItem {
    Int(u128),
    Qualifier(QualifierRank),
    List(Vec<Self>),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum QualifierRank {
    Alpha,
    Beta,
    Milestone,
    Rc,
    Snapshot,
    Release,
    Sp,
    Custom(String),
}

struct VersionParser {
    stack: Vec<Vec<VersionItem>>,
    start: usize,
    is_digit: bool,
}

impl VersionParser {
    fn feed(&mut self, version: &str, idx: usize, byte: u8) {
        if byte == b'.' || byte == b'-' {
            let boundary = if byte == b'-' {
                SegmentBoundary::StartSublist
            } else {
                SegmentBoundary::SameList
            };
            self.flush(&version[self.start..idx], TokenKind::plain(self.is_digit), boundary);
            self.start = idx + 1;
            return;
        }
        let next_digit = byte.is_ascii_digit();
        if self.is_digit != next_digit && idx > self.start {
            let kind = TokenKind::transition(self.is_digit, next_digit);
            self.flush(&version[self.start..idx], kind, SegmentBoundary::StartSublist);
            self.start = idx;
        }
        self.is_digit = next_digit;
    }

    fn flush(&mut self, token: &str, kind: TokenKind, boundary: SegmentBoundary) {
        push_token(&mut self.stack, token, kind);
        if matches!(boundary, SegmentBoundary::StartSublist) {
            self.stack.push(Vec::new());
        }
    }
}

#[derive(Clone, Copy)]
enum SegmentBoundary {
    SameList,
    StartSublist,
}

#[derive(Clone, Copy)]
enum TokenKind {
    Integer,
    QualifierBeforeDigit,
    Qualifier,
}

impl TokenKind {
    const fn plain(is_digit: bool) -> Self {
        if is_digit { Self::Integer } else { Self::Qualifier }
    }

    const fn transition(is_digit: bool, next_digit: bool) -> Self {
        match (is_digit, next_digit) {
            (true, _) => Self::Integer,
            (false, true) => Self::QualifierBeforeDigit,
            (false, false) => Self::Qualifier,
        }
    }
}

fn parse_version_items(version: &str) -> Vec<VersionItem> {
    let mut parser = VersionParser { stack: vec![Vec::new()], start: 0, is_digit: false };
    for (idx, &byte) in version.as_bytes().iter().enumerate() {
        parser.feed(version, idx, byte);
    }
    parser.flush(
        &version[parser.start..],
        TokenKind::plain(parser.is_digit),
        SegmentBoundary::SameList,
    );
    unwind_version_stack(parser.stack)
}

fn push_token(stack: &mut [Vec<VersionItem>], token: &str, kind: TokenKind) {
    let list = stack.last_mut().expect("version stack is never empty");
    if token.is_empty() {
        return;
    }
    if matches!(kind, TokenKind::Integer) {
        if let Ok(num) = token.parse::<u128>() {
            list.push(VersionItem::Int(num));
        } else {
            list.push(VersionItem::Qualifier(QualifierRank::Custom(token.to_ascii_lowercase())));
        }
        return;
    }
    let lowered = token.to_ascii_lowercase();
    list.push(VersionItem::Qualifier(parse_qualifier(&lowered, kind)));
}

fn parse_qualifier(lowered: &str, kind: TokenKind) -> QualifierRank {
    let followed_by_digit = matches!(kind, TokenKind::QualifierBeforeDigit);
    match lowered {
        "alpha" => QualifierRank::Alpha,
        "beta" => QualifierRank::Beta,
        "milestone" => QualifierRank::Milestone,
        "a" if followed_by_digit => QualifierRank::Alpha,
        "b" if followed_by_digit => QualifierRank::Beta,
        "m" if followed_by_digit => QualifierRank::Milestone,
        "rc" | "cr" => QualifierRank::Rc,
        "snapshot" => QualifierRank::Snapshot,
        "" | "ga" | "final" | "release" => QualifierRank::Release,
        "sp" => QualifierRank::Sp,
        other => QualifierRank::Custom(other.to_owned()),
    }
}

fn unwind_version_stack(mut stack: Vec<Vec<VersionItem>>) -> Vec<VersionItem> {
    while stack.len() > 1 {
        let mut child = stack.pop().expect("len > 1");
        normalize_items(&mut child);
        stack
            .last_mut()
            .expect("parent exists")
            .push(VersionItem::List(child));
    }
    let mut root = stack.pop().expect("root exists");
    normalize_items(&mut root);
    root
}

fn normalize_items(items: &mut Vec<VersionItem>) {
    let mut idx = items.len();
    while idx > 0 {
        idx -= 1;
        let is_null = match &items[idx] {
            VersionItem::Int(0) | VersionItem::Qualifier(QualifierRank::Release) => true,
            VersionItem::List(children) => children.is_empty(),
            _ => false,
        };
        if is_null {
            items.remove(idx);
        } else if !matches!(items[idx], VersionItem::List(_)) {
            break;
        }
    }
}

fn compare_item_lists(left: &[VersionItem], right: &[VersionItem]) -> Ordering {
    let release = VersionItem::Qualifier(QualifierRank::Release);
    for idx in 0..left.len().max(right.len()) {
        let lhs = left.get(idx).unwrap_or(&release);
        let rhs = right.get(idx).unwrap_or(&release);
        let ord = compare_version_items(lhs, rhs);
        if ord != Ordering::Equal {
            return ord;
        }
    }
    Ordering::Equal
}

fn compare_version_items(left: &VersionItem, right: &VersionItem) -> Ordering {
    match (left, right) {
        (VersionItem::Int(lhs), VersionItem::Int(rhs)) => lhs.cmp(rhs),
        (VersionItem::Int(_), _) => Ordering::Greater,
        (_, VersionItem::Int(_)) => Ordering::Less,
        (VersionItem::Qualifier(lhs), VersionItem::Qualifier(rhs)) => lhs.cmp(rhs),
        (VersionItem::List(lhs), VersionItem::List(rhs)) => compare_item_lists(lhs, rhs),
        (VersionItem::List(lhs), VersionItem::Qualifier(rhs)) => {
            compare_item_lists(lhs, std::slice::from_ref(&VersionItem::Qualifier(rhs.clone())))
        }
        (VersionItem::Qualifier(lhs), VersionItem::List(rhs)) => {
            compare_item_lists(std::slice::from_ref(&VersionItem::Qualifier(lhs.clone())), rhs)
        }
    }
}
