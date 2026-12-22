use super::{
    ReporterState,
    frame::BlockPlacement,
};
use crate::format::zoom_out;

impl ReporterState {
    /// A line below the progress line while `prefix` resolves peer
    /// dependencies, a phase no progress event reports. Append-only output
    /// cannot erase it afterwards, so it shows none.
    pub(super) fn start_peer_resolution(&mut self, prefix: &str) {
        if self.options.append_only {
            return;
        }
        let mut msg = String::from("Resolving peer dependencies...");
        if !self.options.progress.hide_prefix && prefix != self.rendering.cwd {
            msg = zoom_out(&self.rendering.cwd, prefix, &msg);
        }
        let slot = self.display.peer_resolution_slots.entry(prefix.to_string()).or_default();
        self.display.frame.emit(slot, msg, BlockPlacement::Pinned);
    }

    pub(super) fn finish_peer_resolution(&mut self, prefix: &str) {
        if let Some(mut slot) = self.display.peer_resolution_slots.remove(prefix) {
            self.display.frame.clear(&mut slot);
        }
    }
}
