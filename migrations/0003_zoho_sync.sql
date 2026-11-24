-- Which Zoho sources each person syncs, and what the sync has learned about
-- their Zoho accounts. started_at is also the lease that keeps two replicas
-- from syncing the same person at once.
CREATE TABLE zoho_sync (
    user_id uuid PRIMARY KEY REFERENCES users ON DELETE CASCADE,
    desk_enabled boolean NOT NULL DEFAULT false,
    projects_enabled boolean NOT NULL DEFAULT false,
    started_at timestamptz,
    finished_at timestamptz,
    last_error text,
    desk_agent_id text,
    projects_portal_id text,
    projects_portal_url text,
    projects_zpuid text
);

-- One row per Zoho ticket or project task that has been synced. task_id is
-- cleared when the person deletes the task, so the sync doesn't bring it back.
CREATE TABLE zoho_items (
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    source text NOT NULL CHECK (source IN ('desk', 'projects')),
    external_id text NOT NULL,
    task_id text,
    open boolean NOT NULL,
    -- The title the sync last gave the task, to tell whether the person has renamed it
    title text NOT NULL,
    -- The URL the sync put in the task's link field, to find that link again
    url text NOT NULL,
    -- A Projects task can only be fetched on its own through its project
    project_id text,
    PRIMARY KEY (user_id, source, external_id),
    FOREIGN KEY (user_id, task_id) REFERENCES tasks (user_id, id) ON DELETE SET NULL (task_id)
);
CREATE INDEX zoho_items_task ON zoho_items (user_id, task_id);
