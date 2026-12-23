-- A master can be reopened from another session. Each label reserves one job.
CREATE TABLE IF NOT EXISTS master (
    id       INTEGER PRIMARY KEY,
    request  TEXT NOT NULL,
    config   TEXT NOT NULL,
    root     TEXT NOT NULL,
    stopped  INTEGER NOT NULL DEFAULT 0,
    generation INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS master_job (
    master   INTEGER NOT NULL REFERENCES master(id),
    label    TEXT NOT NULL,
    job      TEXT NOT NULL UNIQUE REFERENCES job(id),
    request  TEXT NOT NULL,
    config   TEXT NOT NULL,
    PRIMARY KEY (master, label)
);
