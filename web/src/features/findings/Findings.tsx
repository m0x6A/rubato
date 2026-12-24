import type { Finding, IssueRef, MapRef } from "../../protocol.ts";
import { issueKey } from "../../shared/format.ts";
import { useTopics } from "../topics/index.ts";

/** A report window in the largest whole unit: "1 h", "30 min", "90 s", "1 d". */
export function windowText(secs: number): string {
  for (const [unit, n] of [["d", 86_400], ["h", 3600], ["min", 60]] as const) {
    if (secs % n === 0) {
      return `${secs / n} ${unit}`;
    }
  }
  return `${secs} s`;
}

export function findingText(f: Finding): string {
  switch (f.kind) {
    case "flow_off_seam":
      return `${issueKey(f.issue)} plans a flow from ${f.from} to ${f.to} over ${f.seam}, which does not join them`;
    case "unknown_ids":
      return `${issueKey(f.issue)} names ids the map does not have: ${f.ids.join(", ")}`;
    case "draft_owner_conflict":
      return `${issueKey(f.issue)}: ${f.other}'s session wrote a plan on ${f.branch}, whose draft ${f.owner} owns; it was not stored (taking a draft over is Import)`;
    case "seam_collision":
      return `two open plans touch ${f.seam}: ${f.issues.map(issueKey).join(", ")}`;
    case "plan_parse_error":
      return `${issueKey(f.issue)}: ${f.path} does not parse: ${f.error}`;
    case "map_version_mismatch":
      return `${issueKey(f.issue)} was launched with map ${f.launched_with}; the server holds ${f.current}`;
    case "approval_stale":
      return `${issueKey(f.issue)}: the plan changed after it was approved (approved ${f.approved_sha.slice(0, 7)}, now ${f.current_sha.slice(0, 7)})`;
    case "repo_not_covered":
      return `${f.repo} is not covered by the GitHub App installation; its branches, plans and pull requests cannot be read`;
    case "approved_without_fit":
      return `${issueKey(f.issue)} was approved, but its plan does not fit the map, so the approval does not count`;
    case "comment_approval_ignored":
      return `${issueKey(f.issue)}: ${f.author}'s Approved: comment was posted after the cutover, so it does not count; plans are approved in Rubato`;
    case "unattributed_session":
      return `a session${f.repo ? ` in ${f.repo}` : ""} on ${f.branch ? `branch ${f.branch}` : "no branch"} is not tied to an issue; name its branch issue/<n>-…`;
    case "seam_quiet":
      return `no calls observed on ${f.seam} in the last ${windowText(f.window_secs)}, though its two parts both show traffic`;
    case "undeclared_traffic":
      return `${f.from} calls ${f.to} (${f.calls} call${f.calls === 1 ? "" : "s"} in the last window), but no seam on the map joins them`;
    case "observed_only_part": {
      const s = f.service.namespace ? `${f.service.namespace}/${f.service.name}` : f.service.name;
      return `${s} is running (${f.calls} call${f.calls === 1 ? "" : "s"} in the last window), but no part on the map says it is this service`;
    }
    case "plan_path_conflict":
      return `the maps of ${f.workspaces.join(" and ")} give ${f.repo} different plan paths; the first one is used`;
    case "id_collision":
      return `${f.id} names different parts in ${f.workspaces.join(" and ")}; plans that name it may mean either`;
    case "approval_record_mismatch":
      return `${issueKey(f.issue)}: the plan on ${f.branch} carries an approval record Rubato did not make (${f.reason}); no link comment is posted`;
    case "link_comment_waiting":
      return `${issueKey(f.issue)}: the link comment for the handoff has not been found on the issue for 30 minutes; it may be posted again`;
    case "link_waiting_for_approver":
      return `${issueKey(f.issue)}: the link comment waits for ${f.approver} to log in to Rubato again`;
    case "adrs_not_accepted":
      return `${issueKey(f.issue)}: the approval covers ${f.adrs.join(", ")}, which live in the map repo and stay proposed until accepted there`;
  }
}

/** What a finding names that Rubato can show: its issues, and its part or seam. */
export function findingPlaces(f: Finding): { issues: IssueRef[]; at: MapRef | null } {
  const issues = "issues" in f ? f.issues : "issue" in f && f.issue ? [f.issue] : [];
  return { issues, at: "seam" in f ? { kind: "seam", id: f.seam } : null };
}

interface Props {
  findings: Finding[];
  /** Open an issue; `canOpen` says whether Rubato has it here. */
  onOpenIssue?: ((issue: IssueRef) => void) | undefined;
  canOpen?: ((issue: IssueRef) => boolean) | undefined;
  /** Show a seam on the map. */
  onShow?: ((at: MapRef) => void) | undefined;
}

/** What the plans on a seam settled between them (ADR 0093): the finding stays, and so does its answer. */
function Agreed({ seam, issues }: { seam: string; issues: IssueRef[] }) {
  const { view } = useTopics();
  const agreed = (view?.topics ?? []).filter((t) => t.kind === "agreement" && t.state === "settled" && t.part === seam && issues.every((i) => (t.issues ?? []).some((x) => issueKey(x) === issueKey(i))));
  return agreed.map((t) => (
    <span key={t.id} className="finding-agreed">
      Agreed by {(t.agreed ?? []).join(", ")}: {t.text}
    </span>
  ));
}

/** The findings, each with the way to what it is about: reading one is never a dead end. */
export function Findings({ findings, onOpenIssue, canOpen = () => true, onShow }: Props) {
  if (findings.length === 0) {
    return null;
  }
  return (
    <ul className="plain findings" data-testid="findings" aria-label={`${findings.length} finding${findings.length === 1 ? "" : "s"}`}>
      {findings.map((f, i) => {
        const { issues, at } = findingPlaces(f);
        const open = onOpenIssue ? issues.filter(canOpen) : [];
        return (
          <li key={i}>
            <span>{findingText(f)}</span>
            {f.kind === "seam_collision" && <Agreed seam={f.seam} issues={f.issues} />}
            {(open.length > 0 || (at && onShow)) && (
              <span className="finding-ways">
                {open.map((r) => (
                  <button key={issueKey(r)} type="button" onClick={() => onOpenIssue?.(r)}>
                    Open #{r.number}
                  </button>
                ))}
                {at && onShow && (
                  <button type="button" onClick={() => onShow(at)}>
                    Show {at.id}
                  </button>
                )}
              </span>
            )}
          </li>
        );
      })}
    </ul>
  );
}
