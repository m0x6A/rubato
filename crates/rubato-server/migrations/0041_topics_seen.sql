-- Issue #400, second pass: how far whoever raised a topic has read what came back (ADR 0093), and
-- unread rooms read by age instead of over a team's whole history.
-- Rollback: DROP INDEX room_messages_by_age; ALTER TABLE topics DROP COLUMN seen_at.
ALTER TABLE topics ADD COLUMN seen_at TEXT;
CREATE INDEX room_messages_by_age ON room_messages (tenant_id, at);
