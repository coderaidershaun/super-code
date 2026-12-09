-- The views over the tables, made again with each change of the schema, after
-- every table has its columns.

-- One row for each orchestrator's packet: the pattern it recorded, by which step
-- of the policy's `## Choose`, and how the packet went under it: the rounds that
-- failed (0 = it passed on the first), the step-ups told and taken, the agents it started, what they cost
-- (cost_known = every run reported its cost) and the time from its first run's
-- start to its last run's end.
DROP VIEW IF EXISTS packet_outcome;
CREATE VIEW packet_outcome AS
SELECT p.job,
       p.id AS packet,
       p.label,
       p.status,
       j.policy_hash,
       j.table_hash,
       json_extract(p.decision, '$.pattern.pattern') AS pattern,
       json_extract(p.decision, '$.pattern.step') AS step,
       COALESCE(json_extract(p.decision, '$.pattern.adds'), '[]') AS adds,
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
       r.wall_ms
FROM packet p
JOIN job j ON j.id = p.job
LEFT JOIN (SELECT job, packet, MAX(counted) AS rounds
           FROM check_record GROUP BY job, packet) c
       ON c.job = p.job AND c.packet = p.id
LEFT JOIN (SELECT job, packet, COUNT(*) AS told, COUNT(taken_by) AS taken
           FROM step_up GROUP BY job, packet) s
       ON s.job = p.job AND s.packet = p.id
LEFT JOIN (SELECT job, packet,
                  SUM(purpose = 'code-orchestration') AS orchestrators,
                  SUM(purpose <> 'code-orchestration' AND step IS NULL
                      AND resumed_from IS NULL) AS agents,
                  SUM(resumed_from IS NOT NULL) AS resumes,
                  SUM(cost_usd) AS cost_usd,
                  SUM(cost_usd IS NULL) AS unpriced,
                  MIN(started_at) AS started_at,
                  CAST((julianday(MAX(COALESCE(ended_at, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))))
                        - julianday(MIN(started_at))) * 86400000 AS INTEGER) AS wall_ms
           FROM run WHERE packet IS NOT NULL GROUP BY job, packet) r
       ON r.job = p.job AND r.packet = p.id;
