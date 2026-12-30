use crate::{
    ComVer,
    NEXT_LOCKFILE_MAJOR,
};
use derive_more::{
    Display,
    Error,
};
use serde::{
    Deserialize,
    Serialize,
};

/// Supported lockfile majors, ordered by version. Each carries the minor read from disk.
#[derive(Debug, Display, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "ComVer", into = "String")]
pub enum LockfileVersion {
    #[display("9.{_0}")]
    V9(u16),
    #[display("13.{_0}")]
    V13(u16),
}

#[derive(Debug, Display, Error)]
#[display(
    "The lockfileVersion of {_0} is incompatible with this version of pnpm, which supports lockfileVersion 9.x and 13.x"
)]
pub struct LockfileVersionError(#[error(not(source))] ComVer);

impl TryFrom<ComVer> for LockfileVersion {
    type Error = LockfileVersionError;

    fn try_from(version: ComVer) -> Result<Self, Self::Error> {
        match version.major {
            9 => Ok(Self::V9(version.minor)),
            NEXT_LOCKFILE_MAJOR => Ok(Self::V13(version.minor)),
            _ => Err(LockfileVersionError(version)),
        }
    }
}

impl From<LockfileVersion> for String {
    fn from(version: LockfileVersion) -> Self {
        version.to_string()
    }
}

#[cfg(test)]
mod tests;
