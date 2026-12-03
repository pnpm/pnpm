-- The browser sessions OIDC sign-ins issue, by the hash of their token, so
-- they outlive a restart and reach every replica. `provider`, `issuer`, and
-- `subject` name the sign-in, and `scim_bound` is 1 when the SCIM directory
-- bound it to the account, to check against the config. Times are Unix
-- seconds.
CREATE TABLE IF NOT EXISTS sessions (
    session_key VARBINARY(512) NOT NULL PRIMARY KEY,
    user_id VARBINARY(512) NOT NULL,
    provider VARBINARY(512) NOT NULL,
    issuer LONGTEXT NOT NULL,
    subject VARBINARY(512) NOT NULL,
    scim_bound BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    writes_until BIGINT NOT NULL,
    teams LONGTEXT NOT NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_as_cs;
CREATE INDEX sessions_by_account ON sessions (user_id);
CREATE INDEX sessions_by_expiry ON sessions (expires_at);

-- The generation of the last change to `sessions`, so a replica rereads
-- them only after one.
CREATE TABLE IF NOT EXISTS session_directory (
    singleton BIGINT PRIMARY KEY CHECK (singleton = 1),
    generation BIGINT NOT NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_as_cs;
INSERT INTO session_directory (singleton, generation) VALUES (1, 0)
    ON DUPLICATE KEY UPDATE singleton = session_directory.singleton;
