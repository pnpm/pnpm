-- How a publication's principal authenticated, as its publication statement
-- reports it: `user-token`, `interactive-session`, or `oidc-workload`, with
-- the workload's issuer, subject, and matched claims as JSON. NULL for
-- publications recorded before this evidence existed.
ALTER TABLE publications ADD COLUMN principal_kind VARBINARY(512);
-- TEXT, not a bounded VARBINARY: an accepted OIDC binding's serialized
-- workload is not size-limited at configuration, so the column must hold
-- whatever validation accepts.
ALTER TABLE publications ADD COLUMN workload TEXT;
-- Whether the version was staged before it was released, and the principal
-- that approved it.
ALTER TABLE publications ADD COLUMN staged BIGINT;
ALTER TABLE publications ADD COLUMN approver VARBINARY(512);
