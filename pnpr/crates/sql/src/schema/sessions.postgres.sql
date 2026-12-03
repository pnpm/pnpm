-- The browser sessions OIDC sign-ins issue, by the hash of their token, so
-- they outlive a restart and reach every replica. `provider`, `issuer`, and
-- `subject` name the sign-in, and `scim_bound` is 1 when the SCIM directory
-- bound it to the account, to check against the config. Times are Unix
-- seconds.
CREATE TABLE IF NOT EXISTS sessions (
    session_key TEXT COLLATE "C" NOT NULL PRIMARY KEY,
    user_id TEXT COLLATE "C" NOT NULL,
    provider TEXT COLLATE "C" NOT NULL,
    issuer TEXT COLLATE "C" NOT NULL,
    subject TEXT COLLATE "C" NOT NULL,
    scim_bound BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    writes_until BIGINT NOT NULL,
    teams TEXT COLLATE "C" NOT NULL
);
CREATE INDEX IF NOT EXISTS sessions_by_account ON sessions (user_id);
CREATE INDEX IF NOT EXISTS sessions_by_expiry ON sessions (expires_at);

-- The generation of the last change to `sessions`, so a replica rereads
-- them only after one.
CREATE TABLE IF NOT EXISTS session_directory (
    singleton BIGINT PRIMARY KEY CHECK (singleton = 1),
    generation BIGINT NOT NULL
);
INSERT INTO session_directory (singleton, generation) VALUES (1, 0)
    ON CONFLICT DO NOTHING;
