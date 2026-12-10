#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    path::{
        Path,
        PathBuf,
    },
    sync::{
        Arc,
        Mutex,
    },
};

type Slot<Value> = Arc<Mutex<Option<Value>>>;

/// Results of a per-path probe, computed once per path.
///
/// A caller that asks for a path while another caller probes it waits for
/// that probe instead of repeating it. Callers asking for other paths do not
/// wait. A failed probe is not memoized, so the next caller probes again.
#[derive(Debug)]
pub(super) struct ProbeMemo<Value>(Mutex<HashMap<PathBuf, Slot<Value>>>);

impl<Value> Default for ProbeMemo<Value> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<Value: Clone> ProbeMemo<Value> {
    pub(super) fn get_or_probe<Error>(
        &self,
        path: &Path,
        probe: impl FnOnce() -> Result<Value, Error>,
    ) -> Result<Value, Error> {
        let slot = self.slot(path);
        let mut memo = slot.lock().expect("probe slot lock");
        if let Some(value) = memo.as_ref() {
            return Ok(value.clone());
        }
        let value = probe()?;
        *memo = Some(value.clone());
        Ok(value)
    }

    fn slot(&self, path: &Path) -> Slot<Value> {
        let mut slots = self.0.lock().expect("probe memo lock");
        if let Some(slot) = slots.get(path) {
            return Arc::clone(slot);
        }
        Arc::clone(slots.entry(path.to_path_buf()).or_default())
    }
}
