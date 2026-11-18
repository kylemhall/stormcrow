CREATE TYPE task_status AS ENUM ('inbox', 'backlog', 'focus', 'done');

-- Declared from low to high so ORDER BY priority DESC puts the most urgent first
CREATE TYPE task_priority AS ENUM ('whenever', 'soon', 'this_week', 'today', 'now');

CREATE TABLE users (
    id uuid PRIMARY KEY,
    issuer text NOT NULL,
    subject text NOT NULL,
    email text NOT NULL,
    name text NOT NULL,
    field_defs jsonb NOT NULL,
    field_defs_version bigint NOT NULL DEFAULT 1,
    created_at timestamptz NOT NULL DEFAULT now(),
    last_seen_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (issuer, subject)
);

CREATE TABLE sessions (
    token_hash bytea PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    last_used_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL
);
CREATE INDEX sessions_user_id ON sessions (user_id);

-- A sign-in in progress, so whichever replica receives the callback can finish it
CREATE TABLE oidc_logins (
    state text PRIMARY KEY,
    pkce_verifier text NOT NULL,
    nonce text NOT NULL,
    return_to text NOT NULL,
    expires_at timestamptz NOT NULL
);

CREATE TABLE api_tokens (
    id uuid PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    name text NOT NULL,
    token_hash bytea NOT NULL UNIQUE,
    prefix text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    last_used_at timestamptz
);
CREATE INDEX api_tokens_user_id ON api_tokens (user_id);

-- What a submitter sent, and the status of the task it became. The Sent view
-- reads only this table, never the recipient's tasks.
CREATE TABLE submissions (
    id uuid PRIMARY KEY,
    submitter_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    recipient_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    title text NOT NULL,
    body text NOT NULL,
    priority task_priority NOT NULL,
    status task_status NOT NULL DEFAULT 'inbox',
    status_changed_at timestamptz NOT NULL DEFAULT now(),
    removed_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX submissions_submitter ON submissions (submitter_id, created_at DESC);
CREATE INDEX submissions_recipient ON submissions (recipient_id);

CREATE TABLE tasks (
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    id text NOT NULL CHECK (length(id) BETWEEN 1 AND 200),
    title text NOT NULL,
    body text NOT NULL DEFAULT '',
    status task_status NOT NULL,
    priority task_priority NOT NULL DEFAULT 'whenever',
    priority_set_at timestamptz NOT NULL,
    sort_order bigint NOT NULL,
    version bigint NOT NULL DEFAULT 1,
    fields jsonb NOT NULL DEFAULT '{}',
    extra jsonb NOT NULL DEFAULT '{}',
    submission_id uuid UNIQUE REFERENCES submissions ON DELETE SET NULL,
    created_at timestamptz NOT NULL,
    updated_at timestamptz NOT NULL,
    PRIMARY KEY (user_id, id)
);
CREATE INDEX tasks_list ON tasks (user_id, status, priority DESC, sort_order);

-- Keep each submission's status in step with its task, in the same
-- transaction, whichever code path changed the task
CREATE FUNCTION tasks_sync_submission() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        UPDATE submissions SET removed_at = now() WHERE id = OLD.submission_id;
        RETURN OLD;
    END IF;
    UPDATE submissions SET status = NEW.status, status_changed_at = now()
     WHERE id = NEW.submission_id AND status IS DISTINCT FROM NEW.status;
    RETURN NEW;
END;
$$;

CREATE TRIGGER tasks_sync_submission_update
    AFTER UPDATE OF status ON tasks
    FOR EACH ROW WHEN (NEW.submission_id IS NOT NULL)
    EXECUTE FUNCTION tasks_sync_submission();

CREATE TRIGGER tasks_sync_submission_delete
    AFTER DELETE ON tasks
    FOR EACH ROW WHEN (OLD.submission_id IS NOT NULL)
    EXECUTE FUNCTION tasks_sync_submission();

CREATE TABLE zoho_credentials (
    user_id uuid PRIMARY KEY REFERENCES users ON DELETE CASCADE,
    key_id text NOT NULL,
    nonce bytea NOT NULL,
    ciphertext bytea NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now()
);

-- Fixed-window counters, shared by every replica
CREATE TABLE rate_limits (
    subject text NOT NULL,
    window_start timestamptz NOT NULL,
    count integer NOT NULL,
    PRIMARY KEY (subject, window_start)
);
