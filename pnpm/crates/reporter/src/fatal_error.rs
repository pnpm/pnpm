use serde::Serialize;

use crate::{
    LogLevel,
    NdjsonReporter,
    SkippedOptionalParent,
    emit_record,
};

/// Advice for a caller handling a failure. The action identifies the suggestion
/// even when the wording of the message changes.
#[derive(Debug, Serialize)]
#[serde(tag = "action", content = "message", rename_all = "camelCase")]
pub enum RemediationHint {
    UpdateLockfile(&'static str),
    CheckVersion(&'static str),
    FetchMetadata(&'static str),
}

/// Fatal error record consumed by pnpm's log reporters.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FatalErrorLog {
    pub name: &'static str,
    pub level: LogLevel,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub message: String,
    pub prefix: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pkgs_stack: Vec<SkippedOptionalParent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<RemediationHint>,
}

impl NdjsonReporter {
    pub fn emit_fatal_error(error: &FatalErrorLog) {
        emit_record(error);
    }
}
