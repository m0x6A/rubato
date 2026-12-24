-- Issue #400, ADR 0093: what a team and its agents work out together. One row per topic; its
-- issues (a goal's, an agreement's), its replies and who agreed hang on it. Who a topic waits for
-- is derived on every read, never stored. `room_reads` is how far each person has read a room.
-- Rollback: DROP TABLE topic_replies, topic_agrees, topic_issues, topics, room_reads.
CREATE TABLE topics (
    tenant_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('question', 'changes', 'review', 'agreement', 'goal')),
    text TEXT NOT NULL,
    why TEXT,
    options TEXT NOT NULL DEFAULT '[]',
    repo TEXT,
    number INTEGER,
    branch TEXT,
    rev INTEGER,
    section TEXT,
    quote TEXT,
    part TEXT,
    asked_by TEXT NOT NULL,
    launch_id TEXT,
    asked_of TEXT NOT NULL DEFAULT '[]',
    at TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('open', 'settled', 'withdrawn')),
    outcome_option TEXT,
    outcome_text TEXT,
    outcome_by TEXT,
    outcome_at TEXT,
    passed_at TEXT,
    -- Changes: the draft's newest revision when they were passed on, and when its owner said they
    -- are made.
    passed_rev INTEGER,
    made_at TEXT,
    PRIMARY KEY (tenant_id, id)
);
CREATE INDEX topics_by_workspace ON topics (tenant_id, workspace_id, state, at);
CREATE INDEX topics_by_issue ON topics (tenant_id, repo, number);
CREATE TABLE topic_issues (
    tenant_id TEXT NOT NULL,
    topic_id TEXT NOT NULL,
    repo TEXT NOT NULL,
    number INTEGER NOT NULL,
    -- Who put the issue under the goal, and when: an agent reads a goal only when it was its
    -- issue's before the launch, or its owner put it there.
    added_by TEXT NOT NULL,
    added_at TEXT NOT NULL,
    PRIMARY KEY (tenant_id, topic_id, repo, number)
);
CREATE INDEX topic_issues_by_issue ON topic_issues (tenant_id, repo, number);
CREATE TABLE topic_agrees (
    tenant_id TEXT NOT NULL,
    topic_id TEXT NOT NULL,
    login TEXT NOT NULL COLLATE NOCASE,
    at TEXT NOT NULL,
    PRIMARY KEY (tenant_id, topic_id, login)
);
CREATE TABLE topic_replies (
    tenant_id TEXT NOT NULL,
    id TEXT NOT NULL,
    topic_id TEXT NOT NULL,
    author TEXT NOT NULL,
    text TEXT NOT NULL,
    at TEXT NOT NULL,
    PRIMARY KEY (tenant_id, id)
);
CREATE INDEX topic_replies_by_topic ON topic_replies (tenant_id, topic_id, at);
CREATE TABLE room_reads (
    tenant_id TEXT NOT NULL,
    login TEXT NOT NULL COLLATE NOCASE,
    repo TEXT NOT NULL,
    number INTEGER NOT NULL,
    branch TEXT NOT NULL,
    read_at TEXT NOT NULL,
    PRIMARY KEY (tenant_id, login, repo, number, branch)
);
