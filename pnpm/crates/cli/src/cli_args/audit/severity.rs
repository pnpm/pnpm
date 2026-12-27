//! The severity of a reported advisory.

use pnpm_config::AuditLevel as ConfigAuditLevel;
use serde::Serialize;

/// Ordered from least to most severe. [`AdvisorySeverity::Unknown`] ranks last
/// so that no audit level hides an advisory whose severity could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum AdvisorySeverity {
    Info,
    Low,
    Moderate,
    High,
    Critical,
    Unknown,
}

impl AdvisorySeverity {
    pub(crate) fn from_raw(value: Option<&str>) -> Self {
        let Some(value) = value else { return Self::Unknown };
        match value.to_ascii_lowercase().as_str() {
            "info" => Self::Info,
            "low" => Self::Low,
            "moderate" => Self::Moderate,
            "high" => Self::High,
            "critical" => Self::Critical,
            _ => Self::Unknown,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Low => "low",
            Self::Moderate => "moderate",
            Self::High => "high",
            Self::Critical => "critical",
            Self::Unknown => "unknown",
        }
    }

    pub(crate) fn reaches(self, audit_level: ConfigAuditLevel) -> bool {
        self >= Self::from(audit_level)
    }
}

impl From<ConfigAuditLevel> for AdvisorySeverity {
    fn from(level: ConfigAuditLevel) -> Self {
        match level {
            ConfigAuditLevel::Info => Self::Info,
            ConfigAuditLevel::Low => Self::Low,
            ConfigAuditLevel::Moderate => Self::Moderate,
            ConfigAuditLevel::High => Self::High,
            ConfigAuditLevel::Critical => Self::Critical,
        }
    }
}
