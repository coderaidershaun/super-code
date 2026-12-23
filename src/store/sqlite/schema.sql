-- One row for each `super-code run`, written when the run starts and updated as
-- the vendor reports, so a run that is killed still leaves what it had.
CREATE TABLE IF NOT EXISTS run (
    id             INTEGER NOT NULL PRIMARY KEY,
    -- What the agent is for, the key of the config that chose its vendor,
    -- model, effort and skills; and a few words that tell apart several
    -- agents of one purpose.
    purpose        TEXT    NOT NULL,
    label          TEXT,
    -- The config the caller named, and the file that held the purpose: the
    -- named config's or the default's.
    config         TEXT    NOT NULL,
    config_file    TEXT    NOT NULL,
    -- A JSON object: each of vendor, model, effort that the caller overrode,
    -- with the config's own value. NULL = nothing was overridden.
    overridden     TEXT,
    -- The skill names as a JSON array, and the library version they came from.
    skills         TEXT    NOT NULL,
    skills_version TEXT,
    vendor         TEXT    NOT NULL,
    -- The model and effort the run was started with.
    model          TEXT    NOT NULL,
    effort         TEXT    NOT NULL,
    -- Why the model or effort may not be applied exactly; set only when the
    -- caller passed --allow-inexact past a refusal.
    inexact        TEXT,
    prompt         TEXT    NOT NULL,
    cwd            TEXT    NOT NULL,
    -- The vendor's command line as a JSON array, with the prompt left out.
    command        TEXT    NOT NULL,
    resumed_from   INTEGER REFERENCES run (id),
    -- The run whose agent started this one, from SUPER_CODE_RUN; and the job
    -- and packet it works for, from SUPER_CODE_JOB and SUPER_CODE_PACKET: the
    -- packet by its id, such as o1, the key of `packet` with the job.
    parent         INTEGER,
    job            TEXT,
    packet         TEXT,
    -- The `super-code run` process. A run still 'running' whose recorder is
    -- gone was killed too hard to say so.
    recorder_pid   INTEGER NOT NULL,
    vendor_pid     INTEGER,
    boot_id        TEXT,
    stop_requested INTEGER NOT NULL DEFAULT 0,
    started_at     TEXT    NOT NULL,
    ended_at       TEXT,
    status         TEXT    NOT NULL CHECK (status IN ('running', 'completed', 'failed', 'killed')),
    interruption   TEXT,
    exit_code      INTEGER,
    session_id     TEXT,
    native_session_ids TEXT NOT NULL DEFAULT '[]',
    -- The model the vendor itself reported.
    model_reported TEXT,
    tokens_input       INTEGER,
    tokens_output      INTEGER,
    tokens_cache_read  INTEGER,
    tokens_cache_write INTEGER,
    tokens_reasoning   INTEGER,
    -- Where the token counts come from: 'turns' while they are summed from the
    -- vendor's report of each model call as the run goes, 'end' once the
    -- vendor's own total at the end replaced them. NULL = no count yet.
    tokens_from    TEXT,
    cost_usd       REAL,
    duration_ms    INTEGER,
    final_message  TEXT,
    -- The skill files, as a JSON array of `<skill>/<file>`, that a tool call
    -- of the agent named: the skills it was given and opened. NULL = none.
    skills_read    TEXT,
    -- The step of the workflow a decision of super-code's own belongs to,
    -- such as 'fit-request' or 'count-orchestrators'; 'ask' for an agent's own
    -- `super-code decision`; 'mend' or 'resolve' for an agent super-code starts
    -- itself at a job's end. NULL = an agent started by another, or an older run.
    step           TEXT,
    -- Where the skills came from: 'config' (the purpose's own), 'concern' (all
    -- listed by a clean-up concern) or 'caller' (named by --skills otherwise).
    skills_from    TEXT,
    -- The part the caller gave the agent with --role: 'critic', 'challenger',
    -- 'reader' or 'candidate'. NULL = none given.
    role           TEXT,
    -- The caller's reason for the run, from --why: one line, at most 160
    -- characters. NULL = none given.
    why            TEXT
);

-- The normalised stream of a run: each row is one printed JSON line.
CREATE TABLE IF NOT EXISTS event (
    run_id INTEGER NOT NULL REFERENCES run (id),
    seq    INTEGER NOT NULL,
    at     TEXT    NOT NULL,
    body   TEXT    NOT NULL,
    PRIMARY KEY (run_id, seq)
) WITHOUT ROWID;

-- Every line the vendor wrote, untouched, so nothing the normalised stream
-- leaves out is lost.
CREATE TABLE IF NOT EXISTS raw_line (
    run_id INTEGER NOT NULL REFERENCES run (id),
    seq    INTEGER NOT NULL,
    at     TEXT    NOT NULL,
    stream TEXT    NOT NULL CHECK (stream IN ('stdout', 'stderr')),
    line   TEXT    NOT NULL,
    PRIMARY KEY (run_id, seq)
) WITHOUT ROWID;

-- A fault of the workflow itself. While one is open (cleared_at IS NULL),
-- every command that starts work refuses, and every running run is stopped.
-- Only a person at a terminal clears it.
CREATE TABLE IF NOT EXISTS halt (
    id            INTEGER NOT NULL PRIMARY KEY,
    code          TEXT    NOT NULL,
    message       TEXT    NOT NULL,
    -- The run whose agent or command raised it, when one did.
    raised_by_run INTEGER,
    raised_at     TEXT    NOT NULL,
    cleared_at    TEXT
);

-- One request of a person, from `super-code start` on: the job folder
-- .super-code/jobs/<id>/ and what may start for it.
CREATE TABLE IF NOT EXISTS job (
    id             TEXT    NOT NULL PRIMARY KEY,
    dir            TEXT    NOT NULL,
    status         TEXT    NOT NULL,
    -- The hash of the screen that may start, when it was recorded, and the person's
    -- words, or that no approval was asked.
    confirmed_hash TEXT,
    said           TEXT,
    -- The commit the work started from, and the tree of the merged result.
    base           TEXT,
    merged_tree    TEXT,
    -- Why the request stopped, when it did.
    stop_reason    TEXT,
    -- sha256 of the policy and of config-orchestration.yaml when the job's
    -- orchestrators started: what the job was orchestrated by.
    policy_hash    TEXT,
    table_hash     TEXT,
    apply_mode     TEXT,
    lead           TEXT
);

-- Each policy text a job started under, kept once by its sha256, so a job can
-- be read with the policy it ran by and two policies compared.
CREATE TABLE IF NOT EXISTS policy (
    hash       TEXT NOT NULL PRIMARY KEY,
    text       TEXT NOT NULL,
    first_seen TEXT NOT NULL
);

-- The commit that marks a job's validation as met: made by `packets verify`
-- on the job's merged branch when every must passes on the merged tree.
CREATE TABLE IF NOT EXISTS validated_commit (
    job      TEXT    NOT NULL PRIMARY KEY REFERENCES job (id),
    hash     TEXT    NOT NULL,
    branch   TEXT    NOT NULL,
    at       TEXT    NOT NULL
);

-- One orchestrator's packet: its job, prompt and validation, and how it went.
CREATE TABLE IF NOT EXISTS packet (
    job             TEXT    NOT NULL REFERENCES job (id),
    id              TEXT    NOT NULL,
    label           TEXT    NOT NULL,
    dir             TEXT    NOT NULL,
    status          TEXT    NOT NULL,
    -- sha256 of job.md when it was last fitted, and the record of the fitting.
    job_hash        TEXT,
    fit             TEXT,
    -- The pattern the orchestrator recorded, with its additions and reason, as JSON.
    decision        TEXT,
    -- sha256 of validation.yaml as the person confirmed it.
    validation_hash TEXT,
    run_id          INTEGER,
    tree            TEXT,
    branch          TEXT,
    PRIMARY KEY (job, id)
) WITHOUT ROWID;

-- Each result of a check, in order; the latest for a check is what counts.
CREATE TABLE IF NOT EXISTS check_record (
    id        INTEGER NOT NULL PRIMARY KEY,
    job       TEXT    NOT NULL,
    packet    TEXT    NOT NULL,
    check_id  TEXT    NOT NULL,
    result    TEXT    NOT NULL CHECK (result IN ('pass', 'fail', 'blocked')),
    evidence  TEXT    NOT NULL,
    -- cli: super-code ran the command; agent: an agent's judgement.
    source    TEXT    NOT NULL CHECK (source IN ('cli', 'agent')),
    -- work: while the work goes on; done: at `check done`; verify: on the merged tree.
    phase     TEXT    NOT NULL CHECK (phase IN ('work', 'done', 'verify')),
    by_run    INTEGER,
    -- The packet's newest agent that had ended when this was recorded: the run
    -- whose work the check judged.
    after_run INTEGER,
    -- The tree the check ran on, from `git write-tree`, when known.
    tree_hash TEXT,
    -- The round of the loop this record ended; 0 when it ended none.
    counted   INTEGER NOT NULL DEFAULT 0,
    at        TEXT    NOT NULL
);

-- Each step-up super-code told an orchestrator: when a must failed two or more
-- counted rounds in a row, the rung of the policy's ladder it named (the n-th
-- failure names rung n); and the packet's first new agent started after it,
-- which took it.
CREATE TABLE IF NOT EXISTS step_up (
    id       INTEGER NOT NULL PRIMARY KEY,
    job      TEXT    NOT NULL,
    packet   TEXT    NOT NULL,
    round    INTEGER,
    check_id TEXT,
    rung     INTEGER,
    told_at  TEXT    NOT NULL,
    taken_by INTEGER
);

-- Each step of a job's clean-up, in order: the plan, each change kept or discarded,
-- each concern's outcome, the orchestrator's run, the push and the apply.
CREATE TABLE IF NOT EXISTS clean_step (
    job      TEXT    NOT NULL REFERENCES job (id),
    step     TEXT    NOT NULL,
    position INTEGER NOT NULL,
    -- How the step ended, such as committed, discarded, done, pushed or applied.
    status   TEXT    NOT NULL,
    -- The concern the step belongs to, when it has one.
    purpose  TEXT,
    -- The runs of the step as a JSON array of ids.
    runs     TEXT    NOT NULL,
    -- What the report says of the step.
    detail   TEXT    NOT NULL,
    -- The lines a kept change added and removed.
    added    INTEGER,
    removed  INTEGER,
    at       TEXT    NOT NULL,
    PRIMARY KEY (job, step)
) WITHOUT ROWID;

-- The project this file records: its identity, and the repository and host it
-- was last opened in. One row; the Postgres store keeps one row per project.
CREATE TABLE IF NOT EXISTS project (
    id         TEXT NOT NULL PRIMARY KEY,
    repo       TEXT NOT NULL,
    host       TEXT NOT NULL,
    first_seen TEXT NOT NULL
);

-- The lead can return to the same job through a different host session.
CREATE TABLE IF NOT EXISTS agent_message (
    id          INTEGER PRIMARY KEY,
    recipient   INTEGER REFERENCES run(id),
    lead_job    TEXT REFERENCES job(id),
    sender      INTEGER REFERENCES run(id),
    in_reply_to INTEGER REFERENCES agent_message(id),
    peer        INTEGER NOT NULL DEFAULT 0 CHECK (peer IN (0, 1)),
    body        TEXT NOT NULL,
    sent_at     TEXT NOT NULL,
    read_at     TEXT,
    CHECK ((recipient IS NULL) <> (lead_job IS NULL)),
    CHECK (sender IS NOT NULL OR recipient IS NOT NULL)
);
CREATE INDEX IF NOT EXISTS inbox ON agent_message (recipient, read_at, id);
CREATE INDEX IF NOT EXISTS lead_inbox ON agent_message (lead_job, read_at, id) WHERE lead_job IS NOT NULL;
