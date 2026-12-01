-- Issue #384, ADR 0092: a comment posted from Rubato as the person is sent at most once per
-- request id. The row is claimed before anything is sent; `opening` is a comment GitHub did
-- not answer for, which may be there and is never sent again. Pruned after a day.
-- Rollback: DROP TABLE issue_comments_sent.
CREATE TABLE issue_comments_sent (
    tenant_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    repo TEXT NOT NULL,
    number INTEGER NOT NULL,
    login TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('opening', 'posted')),
    comment_url TEXT,
    created_at TEXT NOT NULL,
    PRIMARY KEY (tenant_id, request_id)
);
CREATE INDEX issue_comments_sent_created_at ON issue_comments_sent (created_at);
