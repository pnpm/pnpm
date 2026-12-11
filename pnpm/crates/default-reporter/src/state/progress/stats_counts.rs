//! The counts a stats line shows, and how they scale into its bar.

/// What a stats line shows: the added and removed totals, and the
/// downloaded and reused counts of the same projects.
#[derive(Clone, Copy)]
pub(super) struct StatsCounts {
    pub(super) added: u64,
    pub(super) removed: u64,
    pub(super) downloaded: u64,
    pub(super) reused: u64,
}

impl StatsCounts {
    /// Where most packages came from, as `60% downloaded` or `90% reused`.
    /// Rounded down, so 100% means every package. `None` when no package
    /// was downloaded or reused.
    pub(super) fn source_share(self) -> Option<String> {
        let total = self.downloaded + self.reused;
        if total == 0 {
            return None;
        }
        let (share, source) = if self.downloaded >= self.reused {
            (self.downloaded, "downloaded")
        } else {
            (self.reused, "reused")
        };
        Some(format!("{}% {source}", share * 100 / total))
    }

    /// How many of the bar's `chars` added signs are downloaded `↓`
    /// packages, in the share the line reports. A download keeps at
    /// least one sign of its own. Zero when the sources are unknown.
    pub(super) fn downloaded_part(self, chars: usize) -> usize {
        let total = self.downloaded + self.reused;
        if total == 0 {
            return 0;
        }
        let part = usize::try_from(self.downloaded * chars as u64 / total).unwrap_or(chars);
        if self.downloaded > 0 { part.max(1).min(chars) } else { part }
    }

    /// How many signs of a bar `max_width` characters wide are added `+`
    /// and removed `-`. Counts that fit get one sign each. Larger counts
    /// are scaled to the width, and a side that changed keeps at least one
    /// sign.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "pnpm scales the bar in JavaScript numbers, and each narrowed count is at most `max_width`"
    )]
    pub(super) fn bar_widths(self, max_width: usize) -> (usize, usize) {
        let Self { added, removed, .. } = self;
        let changes = added + removed;
        if changes <= max_width as u64 {
            return (added as usize, removed as usize);
        }
        if added == 0 {
            (0, max_width)
        } else if removed == 0 {
            (max_width, 0)
        } else {
            let ratio = max_width as f64 / changes as f64;
            let added_chars = ((added as f64 * ratio).floor() as usize)
                .max(1)
                .min(max_width.saturating_sub(1));
            (added_chars, max_width - added_chars)
        }
    }
}
