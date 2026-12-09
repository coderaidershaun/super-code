-- The third change: what each job was orchestrated by, and one row for each
-- orchestrator's packet with how it went.

-- sha256 of the policy and of config-orchestration.yaml when the job's
-- orchestrators started.
ALTER TABLE job ADD COLUMN policy_hash text, ADD COLUMN table_hash text;

-- Each policy text a job of the project started under, kept once by its
-- sha256, so two policies can be compared.
CREATE TABLE policy (
    project    text        NOT NULL REFERENCES project (id),
    hash       text        NOT NULL,
    text       text        NOT NULL,
    first_seen timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (project, hash)
);

-- A run names its packet by id, such as o1, the key of `packet` with the job,
-- where it named the packet's folder before.
UPDATE run SET packet = p.id, job = p.job
FROM packet p
WHERE p.project = run.project AND p.dir = run.packet;

-- One row for each orchestrator's packet: the pattern it recorded, by which step
-- of the policy's `## Choose`, and how the packet went under it: the rounds that
-- failed (0 = it passed on the first), the agents it started, what they cost
-- (cost_known = every run reported its cost) and the time from its first run's
-- start to its last run's end.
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
       p.step_up_told,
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
