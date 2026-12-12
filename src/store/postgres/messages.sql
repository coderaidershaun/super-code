-- Mail stays in the project whose run received it. A null sender is the interactive lead.
CREATE TABLE agent_message (
    project   text NOT NULL,
    id        bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    recipient bigint NOT NULL,
    sender    bigint,
    body      text NOT NULL,
    sent_at   timestamptz NOT NULL DEFAULT now(),
    read_at   timestamptz,
    FOREIGN KEY (project, recipient) REFERENCES run (project, id),
    FOREIGN KEY (project, sender) REFERENCES run (project, id)
);
CREATE INDEX inbox ON agent_message (project, recipient, read_at, id);
