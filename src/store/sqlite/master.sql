-- A master can be reopened from another session. Each label reserves one job.
CREATE TABLE IF NOT EXISTS master (
    id       INTEGER PRIMARY KEY,
    request  TEXT NOT NULL,
    config   TEXT NOT NULL,
    root     TEXT NOT NULL,
    stopped  INTEGER NOT NULL DEFAULT 0,
    generation INTEGER NOT NULL DEFAULT 0,
    limit_approved_at TEXT,
    job_limit INTEGER NOT NULL DEFAULT 3
        CHECK (job_limit > 0 AND (job_limit <= 3 OR limit_approved_at IS NOT NULL))
);

CREATE TABLE IF NOT EXISTS master_job (
    master   INTEGER NOT NULL REFERENCES master(id),
    label    TEXT NOT NULL,
    job      TEXT NOT NULL UNIQUE REFERENCES job(id),
    request  TEXT NOT NULL,
    config   TEXT NOT NULL,
    PRIMARY KEY (master, label)
);

CREATE INDEX IF NOT EXISTS active_job ON run (job) WHERE status = 'running';
CREATE INDEX IF NOT EXISTS continued_run ON run (resumed_from) WHERE resumed_from IS NOT NULL;
