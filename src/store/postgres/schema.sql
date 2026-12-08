-- Version 1 of the store. Every table is keyed by the project its rows belong
-- to, so that several projects can record into one database without mixing.

-- One project that records here: one clone or folder, by the id kept in its
-- .super-code/database.yaml. Clones of one repository are projects of their
-- own that share `repo`; `host` tells them apart.
CREATE TABLE project (
    id         text        NOT NULL PRIMARY KEY,
    -- The repository as the world knows it: `owner/name` from the origin
    -- remote, else the project folder's name. Refreshed at each start.
    repo       text        NOT NULL,
    -- The machine's host name, as it was when super-code last started there.
    host       text        NOT NULL,
    -- The number of the project's last run: run numbers count per project.
    last_run   bigint      NOT NULL DEFAULT 0,
    first_seen timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX project_by_repo ON project (repo);

-- One row for each `super-code run`, written when the run starts and updated as
-- the vendor reports, so a run that is killed still leaves what it had.
CREATE TABLE run (
    project        text        NOT NULL REFERENCES project (id),
    id             bigint      NOT NULL,
    -- What the agent is for, the key of the config that chose its vendor,
    -- model, effort and skills; and a few words that tell apart several
    -- agents of one purpose.
    purpose        text        NOT NULL,
    label          text,
    -- The config the caller named, and the file that held the purpose: the
    -- named config's or the default's.
    config         text        NOT NULL,
    config_file    text        NOT NULL,
    -- Each of vendor, model, effort that the caller overrode, with the
    -- config's own value. NULL = nothing was overridden.
    overridden     jsonb,
    -- The skill names, and the library version they came from.
    skills         jsonb       NOT NULL,
    skills_version text,
    vendor         text        NOT NULL,
    -- The model and effort the run was started with.
    model          text        NOT NULL,
    effort         text        NOT NULL,
    -- Why the model or effort may not be applied exactly; set only when the
    -- caller passed --allow-inexact past a refusal.
    inexact        text,
    prompt         text        NOT NULL,
    cwd            text        NOT NULL,
    -- The vendor's command line, with the prompt left out.
    command        jsonb       NOT NULL,
    resumed_from   bigint,
    -- The run whose agent started this one, from SUPER_CODE_RUN; and the job
    -- and packet it works for, from SUPER_CODE_JOB and SUPER_CODE_PACKET.
    parent         bigint,
    job            text,
    packet         text,
    -- The `super-code run` process. A run still 'running' whose recorder is
    -- gone was killed too hard to say so.
    recorder_pid   bigint      NOT NULL,
    started_at     timestamptz NOT NULL DEFAULT now(),
    ended_at       timestamptz,
    status         text        NOT NULL CHECK (status IN ('running', 'completed', 'failed', 'killed')),
    exit_code      integer,
    session_id     text,
    -- The model the vendor itself reported.
    model_reported text,
    tokens_input       bigint,
    tokens_output      bigint,
    tokens_cache_read  bigint,
    tokens_cache_write bigint,
    tokens_reasoning   bigint,
    -- Where the token counts come from: 'turns' while they are summed from the
    -- vendor's report of each model call as the run goes, 'end' once the
    -- vendor's own total at the end replaced them. NULL = no count yet.
    tokens_from    text,
    cost_usd       double precision,
    duration_ms    bigint,
    final_message  text,
    -- The skill files, as `<skill>/<file>`, that a tool call of the agent
    -- named: the skills it was given and opened. NULL = none.
    skills_read    jsonb,
    -- The step of the workflow a decision of super-code's own belongs to,
    -- such as 'fit-request' or 'count-orchestrators'; 'ask' for an agent's own
    -- `super-code decision`. NULL = not a decision.
    step           text,
    PRIMARY KEY (project, id)
);
CREATE INDEX run_by_status ON run (project, status);
CREATE INDEX run_by_job ON run (project, job);
CREATE INDEX run_by_packet ON run (project, packet);
CREATE INDEX run_by_start ON run (project, started_at);

-- Every run with the repository and host of its project, for questions across
-- projects: `SELECT repo, sum(cost_usd) FROM runs GROUP BY repo`.
CREATE VIEW runs AS
    SELECT project.repo, project.host, run.*
    FROM run JOIN project ON project.id = run.project;

-- The normalised stream of a run: each row is one printed JSON line, kept as
-- written (json, not jsonb), so `follow` and `show` replay it exactly.
CREATE TABLE event (
    project text        NOT NULL,
    run_id  bigint      NOT NULL,
    seq     bigint      NOT NULL,
    at      timestamptz NOT NULL DEFAULT now(),
    body    json        NOT NULL,
    PRIMARY KEY (project, run_id, seq),
    FOREIGN KEY (project, run_id) REFERENCES run (project, id)
);

-- Every line the vendor wrote, untouched, so nothing the normalised stream
-- leaves out is lost.
CREATE TABLE raw_line (
    project text        NOT NULL,
    run_id  bigint      NOT NULL,
    seq     bigint      NOT NULL,
    at      timestamptz NOT NULL DEFAULT now(),
    stream  text        NOT NULL CHECK (stream IN ('stdout', 'stderr')),
    line    text        NOT NULL,
    PRIMARY KEY (project, run_id, seq),
    FOREIGN KEY (project, run_id) REFERENCES run (project, id)
);

-- A fault of the workflow itself. While one is open (cleared_at IS NULL),
-- every command that starts work refuses, and every running run is stopped.
-- Only a person at a terminal clears it.
CREATE TABLE halt (
    id            bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project       text        NOT NULL REFERENCES project (id),
    code          text        NOT NULL,
    message       text        NOT NULL,
    -- The run whose agent or command raised it, when one did.
    raised_by_run bigint,
    raised_at     timestamptz NOT NULL DEFAULT now(),
    cleared_at    timestamptz
);
CREATE INDEX halt_open ON halt (project) WHERE cleared_at IS NULL;

-- One request of a person, from `super-code start` on: the job folder
-- .super-code/jobs/<id>/ and what may start for it.
CREATE TABLE job (
    project        text        NOT NULL REFERENCES project (id),
    id             text        NOT NULL,
    dir            text        NOT NULL,
    status         text        NOT NULL,
    -- The hash of the screen that may start, when it was recorded, and the person's
    -- words, or that no approval was asked.
    confirmed_hash text,
    -- Dropped by the change after this file: nothing read it.
    confirmed_at   timestamptz,
    said           text,
    -- The commit the work started from, and the tree of the merged result.
    base           text,
    merged_tree    text,
    -- Why the request stopped, when it did.
    stop_reason    jsonb,
    made_at        timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (project, id)
);

-- The commit that marks a job's validation as met: made by `packets verify`
-- on the job's merged branch when every must passes on the merged tree.
CREATE TABLE validated_commit (
    project text        NOT NULL REFERENCES project (id),
    job     text        NOT NULL,
    hash    text        NOT NULL,
    branch  text        NOT NULL,
    at      timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (project, job)
);

-- One orchestrator's packet: its job, prompt and validation, and how it went.
CREATE TABLE packet (
    project         text    NOT NULL REFERENCES project (id),
    job             text    NOT NULL,
    id              text    NOT NULL,
    label           text    NOT NULL,
    dir             text    NOT NULL,
    status          text    NOT NULL,
    -- sha256 of job.md when it was last fitted, and the record of the fitting.
    job_hash        text,
    fit             jsonb,
    -- The pattern the orchestrator recorded, with its additions and reason.
    decision        jsonb,
    -- sha256 of validation.yaml as the person confirmed it.
    validation_hash text,
    run_id          bigint,
    tree            text,
    branch          text,
    step_up_told    boolean NOT NULL DEFAULT false,
    PRIMARY KEY (project, job, id)
);
CREATE INDEX packet_by_dir ON packet (project, dir);

-- Each result of a check, in order; the latest for a check is what counts.
CREATE TABLE check_record (
    id        bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project   text        NOT NULL REFERENCES project (id),
    job       text        NOT NULL,
    packet    text        NOT NULL,
    check_id  text        NOT NULL,
    result    text        NOT NULL CHECK (result IN ('pass', 'fail', 'blocked')),
    evidence  text        NOT NULL,
    -- cli: super-code ran the command; agent: an agent's judgement.
    source    text        NOT NULL CHECK (source IN ('cli', 'agent')),
    -- work: while the work goes on; done: at `check done`; verify: on the merged tree.
    phase     text        NOT NULL CHECK (phase IN ('work', 'done', 'verify')),
    by_run    bigint,
    -- The tree the check ran on, from `git write-tree`, when known.
    tree_hash text,
    -- The round of the loop this record ended; 0 when it ended none.
    counted   bigint      NOT NULL DEFAULT 0,
    at        timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX check_by_packet ON check_record (project, job, packet, id);

-- Each step of a job's clean-up, in order: the plan, each change kept or discarded,
-- each concern's outcome, the orchestrator's run, the push and the apply.
CREATE TABLE clean_step (
    project     text        NOT NULL REFERENCES project (id),
    job         text        NOT NULL,
    step        text        NOT NULL,
    position    bigint      NOT NULL,
    -- How the step ended, such as committed, discarded, done, pushed or applied.
    status      text        NOT NULL,
    -- The concern the step belongs to, when it has one.
    purpose     text,
    -- The runs of the step.
    runs        jsonb       NOT NULL,
    -- Dropped by the change after this file: nothing read it.
    commit_hash text,
    -- What the report says of the step.
    detail      text        NOT NULL,
    at          timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (project, job, step)
);
