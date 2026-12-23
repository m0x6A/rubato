import type { ConnectedRepo, GraphOverview, GraphSourceStatus, IssueRef, MapRef, Overview } from "../../protocol.ts";
import { BackLink } from "../../shared/BackLink.tsx";
import { graphLine, graphOf } from "./graph.ts";
import { RepoWork } from "./RepoWork.tsx";
import { type RepoFeatures, repoFeatures } from "./provides.ts";

/** One repo: its name, how much is open in it, and what is wrong with the connection, if anything is. */
export function RackUnit({ repo: r, provides, graph, regenSecs, now, onOpen }: { repo: ConnectedRepo; provides?: RepoFeatures | undefined; graph?: GraphSourceStatus | undefined; regenSecs?: number | undefined; now?: number | undefined; /** Open the repo's own view; without it the name is only a name. */ onOpen?: (() => void) | undefined }) {
  const pulls = r.open_pulls ?? 0;
  const counts: [string, number, string][] = [
    ["open_issues", r.open_issues, r.open_issues === 1 ? "open issue" : "open issues"],
    ["plans", r.plans, r.plans === 1 ? "plan" : "plans"],
    ["open_pulls", pulls, pulls === 1 ? "open pull request" : "open pull requests"],
    ["sessions", r.sessions, r.sessions === 1 ? "session" : "sessions"],
  ];
  const some = counts.filter(([, n]) => n > 0);
  return (
    <div className="rack" data-testid={`repo-${r.repo}`}>
      <div className="rack-head">
        {onOpen ? (
          <button type="button" className="link rack-name" data-testid={`repo-open-${r.repo}`} onClick={onOpen}>
            {r.repo}
          </button>
        ) : (
          <span className="rack-name">{r.repo}</span>
        )}
      </div>
      {/* Connected is the normal case and says nothing; what is missing is said, with what it costs. */}
      {!r.in_map && <p className="warn">Not in the map: no part names it.</p>}
      {!r.covered && <p className="warn">Not covered by the GitHub App: its branches, plans and pull requests cannot be read.</p>}
      <p className="repo-counts" data-testid={`repo-counts-${r.repo}`}>
        {some.length === 0
          ? "Nothing open."
          : some.map(([key, n, label]) => (
              <span key={key}>
                <strong>{n}</strong> {label}
              </span>
            ))}
      </p>
      {r.unattributed > 0 && <span className="badge approval-stale">{r.unattributed} not tied to an issue</span>}
      {graph && <GraphLine name={r.repo} source={graph} regenSecs={regenSecs ?? 900} now={now} />}
      {provides && <Provides repo={r.repo} f={provides} />}
    </div>
  );
}

/** How one context graph source stands (ADR 0084): its head, when a tick last found it current,
 * its size; or that it is failing, stale or not built yet. Said in words, not only in colour. */
export function GraphLine({ name, source, regenSecs, now, label = "context graph" }: { name: string; source: GraphSourceStatus; regenSecs: number; now?: number | undefined; label?: string }) {
  const line = graphLine(source, regenSecs, now);
  return (
    <p className={`graph-line ${line.state}`} data-testid={`graph-${name}`} data-state={line.state}>
      {label}: {line.text}
    </p>
  );
}

/** The sources that belong to no one repository: this workspace's map and pins, and the team's
 * shared facts. Shown once, above the repositories. Nothing with the flag off. */
export function SharedGraphLines({ graph, workspace, now }: { graph: GraphOverview | null | undefined; workspace: string; now?: number | undefined }) {
  const sources = graph?.sources ?? [];
  // The server lists only this tenant's sources: its workspaces as `workspace/<tenant>/<id>` and
  // its shared facts as `team/<tenant>` (ADR 0087).
  const ws = sources.find((s) => s.kind === "workspace" && s.source.endsWith(`/${workspace}`));
  const team = sources.find((s) => s.kind === "team");
  if (!graph || (!ws && !team)) {
    return null;
  }
  // One quiet line while both are current; open, and said, when one is not.
  const states = [ws, team].flatMap((s) => (s ? [graphLine(s, graph.regen_secs, now).state] : []));
  const fine = states.every((s) => s === "current");
  return (
    <details className="graph-shared" data-testid="graph-shared" open={!fine}>
      <summary className={fine ? "muted" : "warn"}>{fine ? "Context graph: current" : "Context graph: needs a look"}</summary>
      {ws && <GraphLine name={ws.source} source={ws} regenSecs={graph.regen_secs} now={now} label="this workspace's map and pins" />}
      {team && <GraphLine name="team" source={team} regenSecs={graph.regen_secs} now={now} label="the team's issues, plans and pull requests" />}
    </details>
  );
}

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** What the repo provides to the whole application, from the map (issue #89): folded to one line of counts. */
function Provides({ repo, f, open = false }: { repo: string; f: RepoFeatures; open?: boolean }) {
  if (f.parts.length === 0) {
    return (
      <p className="muted provides" data-testid={`provides-${repo}`}>
        No part of the map lives in this repo.
      </p>
    );
  }
  return (
    <details className="provides" data-testid={`provides-${repo}`} open={open}>
      <summary>
        {plural(f.parts.length, "part", "parts")} · owns {plural(f.owns.length, "seam", "seams")} · uses {f.uses.length} · in {plural(f.scenarios.length, "journey", "journeys")}
      </summary>
      <ul className="plain">
        {f.parts.map((p) => (
          <li key={p.id}>
            <code>{p.id}</code>
            {p.description ? ` — ${p.description}` : ""}
          </li>
        ))}
      </ul>
      {f.owns.length > 0 && (
        <p>
          Owns {f.owns.map((s, i) => (
            <span key={s.id}>
              {i > 0 && ", "}
              <code>{s.id}</code>
            </span>
          ))}
        </p>
      )}
      {f.uses.length > 0 && (
        <p>
          Uses {f.uses.map((s, i) => (
            <span key={s.id}>
              {i > 0 && ", "}
              <code>{s.id}</code>
            </span>
          ))}
        </p>
      )}
      {f.scenarios.length > 0 && <p>In {f.scenarios.map((s) => s.name).join(", ")}</p>}
    </details>
  );
}

/**
 * One repository (issue #357): what is open in it, what it provides to the application, and how
 * fresh Rubato's copy of it is. Its pull requests and issues were folded under its rack before.
 */
export function RepoView({ overview, repo, onBack, onOpenIssue, onOpenPull, onPin }: { overview: Overview; repo: string; onBack: () => void; onOpenIssue?: ((i: IssueRef) => void) | undefined; onOpenPull: (number: number) => void; onPin?: ((i: IssueRef, t: MapRef) => void) | undefined }) {
  const repos = overview.repos ?? [];
  const r = repos.find((x) => x.repo.toLowerCase() === repo.toLowerCase());
  return (
    <section data-testid="repo-view" aria-label={`Repository ${repo}`}>
      <BackLink to="all repos" onBack={onBack} />
      {r ? (
        <>
          <RackUnit repo={r} provides={repoFeatures(overview.map.map, r.repo)} graph={graphOf(overview.graph, r.repo)} regenSecs={overview.graph?.regen_secs} />
          {r.in_map ? <RepoWork overview={overview} repo={r.repo} onOpenIssue={onOpenIssue} onOpenPull={onOpenPull} onPin={onPin} /> : <p className="muted">The map names no part in this repo, so Rubato lists nothing of it.</p>}
        </>
      ) : (
        <p className="warn" data-testid="repo-missing">
          {repo} is not a repo this workspace's map names.
        </p>
      )}
    </section>
  );
}

/** Connected repos (issue #80): each repo the map names, whether the App covers it, and its
 * open issues, plans and sessions; and the sessions Rubato cannot tie to an issue. A repo's
 * name opens its view. */
export function ConnectedRepos({ overview, onOpenRepo }: { overview: Overview; onOpenRepo: (repo: string) => void }) {
  const repos = overview.repos ?? [];
  const loose = (overview.unpinned_sessions ?? []).filter((s) => s.status !== "ended");
  return (
    <section data-testid="connected-repos">
      <p className="muted view-purpose">The code behind the map. Open one for its issues and pull requests.</p>
      <ul className="plain racks">
        {repos.map((r) => (
          <li key={r.repo}>
            <RackUnit repo={r} onOpen={() => onOpenRepo(r.repo)} />
          </li>
        ))}
        {repos.length === 0 && <li className="muted">The map names no repos.</li>}
      </ul>
      {loose.length > 0 && (
        <>
          <h4>Sessions not tied to an issue</h4>
          <ul className="plain" data-testid="unattributed">
            {loose.map((s, i) => (
              <li key={s.session_id ?? i}>
                <code>{s.repo ?? "no repo"}</code> on <code>{s.branch ?? "no branch"}</code> <span className="muted">· {s.tmux?.session ?? s.cwd}</span>
                <div className="muted">Name the branch issue/&lt;n&gt;-… and it shows on that issue.</div>
              </li>
            ))}
          </ul>
        </>
      )}
      <SharedGraphLines graph={overview.graph} workspace={overview.workspace ?? "default"} />
    </section>
  );
}
