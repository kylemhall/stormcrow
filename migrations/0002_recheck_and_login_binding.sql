-- A sign-in in progress belongs to the browser that started it, so the
-- callback link is useless anywhere else. Attempts in flight are dropped.
DELETE FROM oidc_logins;
ALTER TABLE oidc_logins
    ADD COLUMN browser_hash bytea NOT NULL,
    ADD COLUMN consent boolean NOT NULL DEFAULT false;

-- When the identity provider last vouched for each person, and the encrypted
-- refresh token used to ask it again
ALTER TABLE users
    ADD COLUMN verified_at timestamptz NOT NULL DEFAULT now(),
    ADD COLUMN recheck_started_at timestamptz,
    ADD COLUMN refresh_key_id text,
    ADD COLUMN refresh_nonce bytea,
    ADD COLUMN refresh_ciphertext bytea;
