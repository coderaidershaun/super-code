-- The fourth change: the facts super-code records by itself of each decision:
-- where a run's skills came from, which run's work a check judged, the lines of
-- a kept change, and each step-up with the round it came at and the run that took it.

-- Where the skills came from: 'config' (the purpose's own), 'concern' (all
-- listed by a clean-up concern) or 'caller' (named by --skills otherwise).
ALTER TABLE run ADD COLUMN skills_from text;

-- The part the caller gave the agent with --role ('critic', 'challenger',
-- 'reader' or 'candidate'), and its reason for the run, from --why.
ALTER TABLE run ADD COLUMN role text, ADD COLUMN why text;

-- The packet's newest agent that had ended when the result was recorded: the
-- run whose work the check judged.
ALTER TABLE check_record ADD COLUMN after_run bigint;

-- The lines a kept change added and removed.
ALTER TABLE clean_step ADD COLUMN added bigint, ADD COLUMN removed bigint;

-- Each step-up super-code told an orchestrator: when a must failed
-- loop.step_up_after counted rounds in a row; and the packet's first agent
-- started after it, which took it.
CREATE TABLE step_up (
    id       bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project  text        NOT NULL REFERENCES project (id),
    job      text        NOT NULL,
    packet   text        NOT NULL,
    round    bigint,
    check_id text,
    told_at  timestamptz NOT NULL DEFAULT now(),
    taken_by bigint
);
CREATE INDEX step_up_by_packet ON step_up (project, job, packet, id);

-- A packet marked a step-up only as told; it becomes a row of its own.
INSERT INTO step_up (project, job, packet)
SELECT project, job, id FROM packet WHERE step_up_told;
DROP VIEW packet_outcome;
ALTER TABLE packet DROP COLUMN step_up_told;

-- One row for each orchestrator's packet: the pattern it recorded, by which step
-- of the policy's `## Choose`, and how the packet went under it: the rounds that
-- failed (0 = it passed on the first), the step-ups told and taken, the agents it
-- started, what they cost (cost_known = every run reported its cost) and the time
-- from its first run's start to its last run's end.
CREATE VIEW packet_outcome AS
SELECT pr.repo,
       pr.host,
       p.project,
       p.job,
       p.id AS packet,
       p.label,
       p.status,
       j.policy_hash,
       j.table_hash,
       p.decision #>> '{pattern,pattern}' AS pattern,
       (p.decision #>> '{pattern,step}')::integer AS step,
       COALESCE(p.decision #> '{pattern,adds}', '[]'::jsonb) AS adds,
       COALESCE(c.rounds, 0) AS rounds,
       p.status IN ('done', 'done_with_shortfalls') AND COALESCE(c.rounds, 0) = 0 AS first_pass,
       COALESCE(s.told, 0) AS step_ups,
       COALESCE(s.taken, 0) AS step_ups_taken,
       COALESCE(r.orchestrators, 0) AS orchestrators,
       COALESCE(r.agents, 0) AS agents,
       COALESCE(r.resumes, 0) AS resumes,
       r.cost_usd,
       COALESCE(r.unpriced, 1) = 0 AS cost_known,
       r.started_at,
       (extract(epoch FROM r.ended_at - r.started_at) * 1000)::bigint AS wall_ms
FROM packet p
JOIN job j ON j.project = p.project AND j.id = p.job
JOIN project pr ON pr.id = p.project
LEFT JOIN (SELECT project, job, packet, max(counted) AS rounds
           FROM check_record GROUP BY project, job, packet) c
       ON c.project = p.project AND c.job = p.job AND c.packet = p.id
LEFT JOIN (SELECT project, job, packet, count(*) AS told, count(taken_by) AS taken
           FROM step_up GROUP BY project, job, packet) s
       ON s.project = p.project AND s.job = p.job AND s.packet = p.id
LEFT JOIN (SELECT project, job, packet,
                  count(*) FILTER (WHERE purpose = 'code-orchestration') AS orchestrators,
                  count(*) FILTER (WHERE purpose <> 'code-orchestration' AND step IS NULL
                                   AND resumed_from IS NULL) AS agents,
                  count(*) FILTER (WHERE resumed_from IS NOT NULL) AS resumes,
                  sum(cost_usd) AS cost_usd,
                  count(*) FILTER (WHERE cost_usd IS NULL) AS unpriced,
                  min(started_at) AS started_at,
                  max(COALESCE(ended_at, now())) AS ended_at
           FROM run WHERE packet IS NOT NULL GROUP BY project, job, packet) r
       ON r.project = p.project AND r.job = p.job AND r.packet = p.id;

-- `runs` was made with the columns `run` had then; it takes the new ones.
CREATE OR REPLACE VIEW runs AS
    SELECT project.repo, project.host, run.*
    FROM run JOIN project ON project.id = run.project;
