use jiff::Timestamp;
use std::time::Duration;

use super::{
    LoginSession,
    MAX_ENTRIES,
    OidcState,
    random_secret,
    rejected,
    unavailable,
};
use pnpr_error::Result;

/// How long a handoff code can be redeemed. The UI redeems it on the page the
/// sign-in redirects to.
pub const HANDOFF_TTL: Duration = Duration::from_mins(1);

pub(super) struct Handoff {
    session: LoginSession,
    expires: i64,
}

#[expect(
    clippy::missing_panics_doc,
    reason = "the handoff lock guards a map whose updates do not panic"
)]
impl OidcState {
    /// A one-time code that [`redeem_handoff`](Self::redeem_handoff) trades for
    /// `session`, so the sign-in redirect to the web UI carries no token.
    pub fn hand_off(&self, session: LoginSession) -> Result<String> {
        let code = random_secret()?;
        let now = Timestamp::now().as_second();
        let mut handoffs = self.browser.handoffs.lock().expect("OIDC handoff mutex poisoned");
        handoffs.retain(|_, handoff| handoff.expires > now);
        if handoffs.len() >= MAX_ENTRIES {
            return Err(unavailable());
        }
        #[expect(
            clippy::cast_possible_wrap,
            reason = "the TTL is a constant far below `i64::MAX` seconds"
        )]
        let expires = now + HANDOFF_TTL.as_secs() as i64;
        handoffs.insert(
            super::super::token_store::sha256_hex(code.as_bytes()),
            Handoff { session, expires },
        );
        Ok(code)
    }

    /// The session a handoff code was issued for. A code works once and only
    /// before it expires.
    pub fn redeem_handoff(&self, code: &str) -> Result<LoginSession> {
        let now = Timestamp::now().as_second();
        let hash = super::super::token_store::sha256_hex(code.as_bytes());
        self.browser.handoffs
            .lock()
            .expect("OIDC handoff mutex poisoned")
            .remove(&hash)
            .filter(|handoff| handoff.expires > now)
            .map(|handoff| handoff.session)
            .ok_or_else(rejected)
    }
}
