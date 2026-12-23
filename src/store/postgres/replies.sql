-- Each note belongs to a run or a job's lead. Replies stay in the same project.
ALTER TABLE agent_message
    ALTER COLUMN recipient DROP NOT NULL,
    ADD COLUMN lead_job text,
    ADD COLUMN in_reply_to bigint,
    ADD COLUMN peer boolean NOT NULL DEFAULT false,
    ADD CHECK ((recipient IS NULL) <> (lead_job IS NULL)),
    ADD CHECK (sender IS NOT NULL OR recipient IS NOT NULL),
    ADD UNIQUE (project, id),
    ADD FOREIGN KEY (project, lead_job) REFERENCES job (project, id),
    ADD FOREIGN KEY (project, in_reply_to) REFERENCES agent_message (project, id);
CREATE INDEX lead_inbox ON agent_message (project, lead_job, read_at, id) WHERE lead_job IS NOT NULL;
