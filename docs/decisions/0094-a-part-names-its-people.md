# 0094. A map part may name the people who answer for it

- **Status:** accepted
- **Date:** 2026-12-23
- **Decided by:** drafted by agent (Claude Code, claude-opus-5-6, issue #400); go-ahead to build given by Mattias Jonsson in the session 2026-12-23; accepted by Mattias Jonsson (m0x6A) in the Claude Code session 2026-12-24 ("All is ok. Merge")
- **Seam:** server-system-map, skill-system-map, web-server
- **Issue:** m0x6A/rubato#400

## Context

A question about a part, or an agreement on a seam (ADR 0093), has to go to someone. The map says
which side of a seam is woken (`owner`, a part), never which people. Rubato would otherwise guess
from who touched it last.

## Decision

A node in `system-map.yml` may carry `people`: a list of GitHub logins. It is optional
and says who to **ask**, nothing more: it grants no right, blocks no approval, and is not checked
against the plan. A seam's people are those of both its ends. Rubato suggests them when a question
or an agreement is raised, and asks them when nobody was chosen. A login that is not a member of
the tenant is shown on the map and asked nothing. People edit the list in the shared map draft,
like the rest of the map (ADR 0018).

## Alternatives considered

- **CODEOWNERS**: per path in one repository, and a map part is not a path; an external part has
  none.
- **Whoever launched or approved there last**: a guess that turns one helpful act into a duty.
- **People on seams too**: two places to keep in step; the ends already say it.

## Consequences

An old map file stays valid. The list goes stale when people move; it is shown on the part, so it
is seen. If a plan should need the agreement of a part's people, that is another decision.

## Supersedes

None.
