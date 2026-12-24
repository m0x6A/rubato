import { Fragment, type ReactNode, useEffect, useRef, useState } from "react";
import { SpendGauge, SpendSparkline, StageRail } from "./visuals.tsx";
import { SessionChat } from "../chat/index.ts";
import { AgentLineView, agentLineFor } from "../companions/index.ts";
import { PinMenu } from "../pins/index.ts";
import { DraftSection, PlanFileNote, WhereItFits } from "../plans/index.ts";
import { RoomSection, type VoiceHeld, roomLimit } from "../room/index.ts";
import { AskForm, GoalLine, TopicList, useTopics } from "../topics/index.ts";
import type { IssueDetail, IssueRef, IssueSummary, MapRef, Me, Overview, PinRequest } from "../../protocol.ts";
import { isFinished } from "../../shared/finished.ts";
import { BackLink } from "../../shared/BackLink.tsx";
import { STATE_LABEL, issueKey, relative } from "../../shared/format.ts";
import { isRetired, partsOf, peopleOf } from "../../shared/map.ts";
import type { IssueSection } from "../../shared/route.ts";
import { IssueActions } from "./IssueActions.tsx";
import { IssueDescription } from "./IssueDescription.tsx";
import { nextAction } from "./next.ts";
import { ownConnectedCompanions } from "./own.ts";
import { PlanSignals } from "./PlanSignals.tsx";

interface Props {
  overview: Overview;
  me: Me | null;
  /** The issue shown. */
  selected: IssueSummary;
  /** Which part of the issue shows; the others stay as they were left. */
  section: IssueSection;
  onSection: (section: IssueSection) => void;
  /** Back to the list, or to the board the issue was opened from; `backLabel` says which. */
  onClose: () => void;
  backLabel?: string;
  /** Open another issue: the other plan a room's seam notice names. */
  onOpenIssue: (issue: IssueRef) => void;
  /** `branch` resumes one of the caller's drafts on it (ADR 0053). */
  onLaunch: (issue: IssueRef, branch?: string) => void;
  /** Adds a pin; an issue may have several. The keyboard twin of dropping a row on the map. */
  onPin: (issue: IssueRef, target: MapRef) => void;
  onUnpin: (req: PinRequest) => void;
  /** Says what *Accept plan* did. */
  onNotice?: ((text: string) => void) | undefined;
  /** Show a seam on the map, from a room's seam notice. */
  onShowSeam?: ((seam: string) => void) | undefined;
  /** Start your own lead agent on the issue (ADR 0072): offered only with the orchestrator on. */
  onLaunchLead?: ((issue: IssueRef, companionId: string) => void) | undefined;
  /** Opens Companions, where a companion is paired: the way to "Start session". */
  onPairCompanion?: (() => void) | undefined;
  /** Opens the goals (ADR 0093), from the line that names this issue's. */
  onOpenGoals?: (() => void) | undefined;
  /** What the plan says in the map's terms, drawn by the map's own feature; shown with the plan. */
  planOnMap?: ReactNode;
}

const SECTIONS: { id: IssueSection; label: string }[] = [
  { id: "overview", label: "Overview" },
  { id: "description", label: "Description" },
  { id: "plan", label: "Plan" },
  { id: "room", label: "Room" },
  { id: "sessions", label: "Sessions" },
];

/**
 * One issue (issue #357): a header that says where it stands and offers the one next step, then
 * its parts, one at a time: Overview, Description (read from GitHub when first shown, issue #384),
 * Plan, Room, Sessions. The parts not showing stay mounted, so
 * what a person typed in the room or to a session is there when they come back, and a voice
 * channel they joined stays joined until the issue closes. Pull request leads to the pull
 * request's page (issue #382), where it is read from GitHub (ADR 0034).
 */
export function IssuePanel({ overview, me, selected, section, onSection, onClose, backLabel = "all issues", onOpenIssue, onLaunch, onPin, onUnpin, onNotice, onShowSeam, onLaunchLead, onPairCompanion, onOpenGoals, planOnMap }: Props) {
  const own = ownConnectedCompanions(overview, me);
  // A lead only with the server's flag on, on a companion of yours that runs leads (ADR 0072).
  const leadOn = overview.orchestrator ? own.find((c) => c.can_lead) : undefined;
  // The list gives way to the issue, and a row that was just pinned leaves "Not pinned" with the
  // button that had focus: put focus on the issue's heading when it opens.
  const heading = useRef<HTMLHeadingElement>(null);
  const key = issueKey(selected.issue);
  useEffect(() => {
    heading.current?.focus();
  }, [key]);
  // The room's voice channel, when this person is in it: said in the header on every section.
  const [voice, setVoice] = useState<VoiceHeld | null>(null);

  // The issue as GitHub last answered it here: read with the description, or left by an action.
  const [detail, setDetail] = useState<IssueDetail | null>(null);
  // What an action here did to its state, until the overview says the same.
  const [acted, setActed] = useState<boolean | null>(null);
  useEffect(() => {
    setDetail(null);
    setActed(null);
  }, [key]);
  const closedInOverview = Boolean(selected.closed);
  useEffect(() => {
    if (acted === closedInOverview) {
      setActed(null);
    }
  }, [acted, closedInOverview]);

  const finished = isFinished(selected);
  const { view } = useTopics();
  const mine = (view?.topics ?? []).filter((t) => t.issue && issueKey(t.issue) === key);
  // About a draft: beside the draft. The rest is talked over in the room.
  const aboutDraft = mine.filter((t) => t.draft);
  const questions = mine.filter((t) => !t.draft);
  const unread = (view?.unread ?? []).filter((u) => u.room.repo === selected.issue.repo && u.room.number === selected.issue.number).reduce((n, u) => n + u.count, 0);
  const [asking, setAsking] = useState(false);
  const next = nextAction(selected, overview, me, mine);
  const sessions = selected.sessions ?? [];
  const pr = selected.pull_request;
  // `pr` is the pull request's page, not a part shown here: the overview stays under it.
  const at = SECTIONS.some((s) => s.id === section) ? section : "overview";
  const count: Partial<Record<IssueSection, number>> = { sessions: sessions.length, room: unread + questions.filter((t) => t.state === "open").length };

  return (
    <section data-testid="issue-detail" className="issue-view">
      <header className="issue-head">
        {/* The way back, and what is rarely wanted: one quiet row above what the issue is. */}
        <div className="issue-bar">
          <BackLink to={backLabel} onBack={onClose} />
          {/* What a person does to the issue itself, as themselves: one quiet menu, on every state. */}
          <IssueActions
            issue={selected.issue}
            closed={acted ?? closedInOverview}
            pinned={selected.pins.length > 0}
            offer={detail?.offer}
            baseUpdatedAt={detail?.updated_at}
            onChanged={(r, did) => {
              setDetail(r.detail);
              setActed(r.detail.state === "closed");
              if (did === "remove" && !r.still_pinned) {
                // Its pins are gone, so it may be in no list: back to where the person came from.
                onNotice?.(`${key} removed: closed as not planned on GitHub, unpinned here.`);
                onClose();
              } else {
                onNotice?.(`${key} ${did === "reopen" ? "reopened" : "closed"} on GitHub.`);
              }
            }}
          />
        </div>
        <h2 ref={heading} tabIndex={-1}>
          {selected.title ?? key}
        </h2>
        <p className="issue-meta">
          {selected.url ? (
            <a href={selected.url} target="_blank" rel="noreferrer" title="Open on GitHub">
              {key}
              <span aria-hidden="true"> ↗</span>
            </a>
          ) : (
            selected.title && <span>{key}</span>
          )}
          {/* It leads to a page of its own (issue #382), so it is a link here and not one of the parts below. */}
          {pr && (
            <button type="button" className="link" data-testid="open-pull-view" onClick={() => onSection("pr")}>
              Pull request #{pr.number}
            </button>
          )}
        </p>
        <StageRail state={selected.progress.state} blockedFrom={selected.progress.blocked_from} />
        {/* One line: where it stands, when that was last heard, and what it waits for; the step beside it. */}
        {finished ? (
          <p className="issue-state">
            <span className={`badge ${selected.progress.state}`}>{STATE_LABEL[selected.progress.state]}</span>{" "}
            {selected.closed && (
              <span className="badge closed" data-testid="closed-badge" title="Closed on GitHub">
                closed
              </span>
            )}{" "}
            <span className="muted" data-testid="finished-note">
              {selected.progress.state === "done" ? "Merged." : "Closed on GitHub."} Finished: nothing starts from here.
            </span>
          </p>
        ) : (
          <div className="issue-next" data-testid="issue-next" data-next={next.kind}>
            <span className="issue-state">
              {/* The rail above names the stage; a state it has no station for (blocked, unknown) is said here. */}
              {(selected.progress.state === "blocked" || selected.progress.state === "unknown") && (
                <span className={`badge ${selected.progress.state}`} title={selected.progress.reason ?? undefined}>
                  {STATE_LABEL[selected.progress.state]}
                </span>
              )}{" "}
              {selected.closed && (
                <span className="badge closed" data-testid="closed-badge" title="Closed on GitHub">
                  closed
                </span>
              )}{" "}
              <span className="muted" data-testid={next.kind === "pair" || (next.kind === "none" && own.length === 0) ? "no-companion" : "next-says"}>
                {/* Every signal carries when it was last heard. */}
                {next.says ? `${next.says} · ${relative(selected.progress.last_seen)}` : `last signal ${relative(selected.progress.last_seen)}`}
              </span>
            </span>
            {next.kind === "section" && (
              <button type="button" className="primary" data-testid="next-step" onClick={() => onSection(next.section)}>
                {next.label}
              </button>
            )}
            {next.kind === "pin" && (
              <span className="primary-menu" data-testid="next-step">
                <PinMenu map={overview.map.map} issue={selected.issue} pinned={selected.pins} onPin={onPin} />
              </span>
            )}
            {next.kind === "pair" && onPairCompanion && (
              <button type="button" className="primary" data-testid="next-step" onClick={onPairCompanion}>
                Pair a companion
              </button>
            )}
            {next.kind === "resume" && (
              <button type="button" className="primary" data-testid="next-step" onClick={() => onLaunch(selected.issue, next.branch)} title={`start a session in your companion ${own[0]?.hostname ?? ""} on the draft's branch`}>
                Resume on {next.branch}
              </button>
            )}
            {next.kind === "start" && (
              <>
                <button type="button" className="primary" data-testid="start-session" onClick={() => onLaunch(selected.issue)} title={`start in your companion ${own[0]?.hostname ?? ""}`}>
                  Start session
                </button>
                {leadOn && onLaunchLead && (
                  <button
                    type="button"
                    className="link"
                    data-testid="start-lead"
                    onClick={() => onLaunchLead(selected.issue, leadOn.companion_id)}
                    title={`a lead agent on ${leadOn.hostname}: it starts, messages and stops only the workers it launches for you; plans still wait for a person`}
                  >
                    or start as lead agent
                  </button>
                )}
              </>
            )}
          </div>
        )}
        {voice && (
          <p className="in-voice" data-testid="in-voice">
            <span className="dot live" aria-hidden="true" /> In voice{voice.via ? ` · speech via ${voice.via}` : ""}{" "}
            <button type="button" onClick={voice.leave}>
              Leave
            </button>
          </p>
        )}
      </header>

      <nav className="tabs sections" aria-label="Parts of this issue">
        {SECTIONS.map((s) => (
          <button key={s.id} type="button" className={at === s.id ? "active" : ""} aria-current={at === s.id ? "page" : undefined} data-testid={`section-${s.id}`} onClick={() => onSection(s.id)}>
            {s.label}
            {(count[s.id] ?? 0) > 0 && (
              <span className="tab-count" aria-label={`${count[s.id]}`}>
                {count[s.id]}
              </span>
            )}
          </button>
        ))}
      </nav>

      <div className="issue-section" data-section="overview" hidden={at !== "overview"}>
        {/* The gauge once something was spent or a session ran; before that, one line says the cap. */}
        <div className="instruments">
          {(selected.spend_usd ?? 0) > 0 || sessions.length > 0 || (selected.spend_history ?? []).length > 0 ? (
            <SpendGauge spend={selected.spend_usd ?? 0} cap={selected.plan?.spend_cap_usd} />
          ) : selected.plan?.spend_cap_usd ? (
            <span className="muted spend-cap-note">spend cap ${selected.plan.spend_cap_usd.toFixed(0)} · nothing spent yet</span>
          ) : null}
          <SpendSparkline points={selected.spend_history ?? []} />
        </div>
        <GoalLine issue={selected.issue} onOpenGoals={() => onOpenGoals?.()} />
        <h3 className="with-action">
          Pinned to
          {/* With no pin, pinning is the header's next step; here it adds another. */}
          {selected.pins.length > 0 && <PinMenu map={overview.map.map} issue={selected.issue} pinned={selected.pins} onPin={onPin} />}
        </h3>
        <ul className="plain">
          {selected.pins.map((p) => (
            <li key={`${p.kind}:${p.id}`} className="issue-row">
              <span>
                <span className="muted">{p.kind}</span> {p.id}
                {/* Still pinned, but the part is drawn and offered nowhere (ADR 0077). */}
                {isRetired(overview.map.map, p.id) && <span className="muted"> (retired)</span>}
              </span>
              <button onClick={() => onUnpin({ issue: selected.issue, target: p })}>unpin</button>
            </li>
          ))}
          {selected.pins.length === 0 && <li className="muted">not pinned</li>}
        </ul>
        {(selected.plan || selected.review || selected.approval) && <PlanSignals issue={selected} />}
        {(selected.decisions ?? []).length > 0 && (
          <>
            <h3>Decisions</h3>
            <ul className="plain">
              {(selected.decisions ?? []).map((d) => (
                <li key={d.comment_id}>
                  <a href={d.url} target="_blank" rel="noreferrer">
                    {d.title}
                  </a>{" "}
                  <span className="muted">
                    {d.author} · {relative(d.created_at)}
                  </span>
                  {d.chosen && <div className="muted">chosen: {d.chosen}</div>}
                </li>
              ))}
            </ul>
          </>
        )}
      </div>

      <div className="issue-section" data-section="description" hidden={at !== "description"}>
        {/* Read again when GitHub's side of the issue changed: its state or its title. */}
        <IssueDescription issue={selected.issue} active={at === "description"} refreshKey={`${selected.closed ? "closed" : "open"}:${selected.title ?? ""}`} fresh={detail} onRead={setDetail} onNotice={onNotice} />
      </div>

      <div className="issue-section" data-section="plan" hidden={at !== "plan"}>
        <TopicList topics={aboutDraft} />
        {selected.draft && (
          <DraftSection issue={selected} me={me} map={overview.map.map} approvalsInRubato={Boolean(overview.comment_approvals_until)} onResume={own.length > 0 ? (branch) => onLaunch(selected.issue, branch) : undefined} readOnly={finished} />
        )}
        {(selected.plan || selected.fit) && (
          <>
            {!selected.plan && <h3>Plan · does not parse</h3>}
            <WhereItFits issue={selected} map={overview.map.map} me={me} partsTable={!selected.plan} onNotice={(t) => onNotice?.(t)} approvalsInRubato={Boolean(overview.comment_approvals_until)} readOnly={finished} />
            {/* The questions themselves are listed with the plan on the map; without it, their count is said here. */}
            {!planOnMap && selected.plan?.assumed && selected.plan.assumed.some((a) => a.scope === "seam") && (
              <p className="warn">⚠ {selected.plan.assumed.filter((a) => a.scope === "seam").length} seam-level question(s) wait for a human.</p>
            )}
          </>
        )}
        {planOnMap}
        <PlanFileNote issue={selected} />
        {!selected.draft && !selected.plan && !selected.fit && (
          <p className="muted" data-testid="no-plan">
            No plan yet. A session on this issue writes it, and it shows here as it is drafted.
          </p>
        )}
      </div>

      <div className="issue-section" data-section="room" hidden={at !== "room"}>
        {/* What someone has to answer comes before the talk around it (ADR 0093). */}
        <TopicList topics={questions} settled="Answered" />
        {view && me && !finished && (asking ? <AskForm kind="question" issue={selected.issue} suggested={peopleOf(overview.map.map, partsOf(selected))} onDone={() => setAsking(false)} /> : (
          <p className="room-ask">
            <button type="button" data-testid="ask-question" onClick={() => setAsking(true)}>
              Ask a question…
            </button>
          </p>
        ))}
        {/* The plan's room: the draft's branch, else the plan's; before either, the issue's own. */}
        <RoomSection
          active={at === "room"}
          issue={selected}
          me={me}
          maxChars={roomLimit(overview)}
          onOpenIssue={onOpenIssue}
          canOpen={(i) => overview.issues.some((x) => x.issue.repo === i.repo && x.issue.number === i.number)}
          onShowSeam={onShowSeam}
          onVoice={setVoice}
        />
      </div>

      <div className="issue-section" data-section="sessions" hidden={at !== "sessions"}>
        {sessions.length > 0 ? (
          <table className="mini">
            <tbody>
              {sessions.map((s, i) => (
                <Fragment key={s.session_id ?? i}>
                  <tr>
                    <td>
                      <span className={`badge ${s.status}`} title={`reported by ${s.source}`}>
                        {s.status}
                      </span>
                    </td>
                    <td>{s.tmux?.session ?? s.cwd}</td>
                    <td className="muted">{relative(s.last_seen)}</td>
                    <td>{s.spend_usd !== undefined && s.spend_usd !== null ? `$${s.spend_usd.toFixed(2)}` : ""}</td>
                  </tr>
                  {/* What its agent says it is doing (ADR 0071): a signal with its age, never a state. */}
                  {(() => {
                    const line = agentLineFor(overview.agent_lines, s);
                    return (
                      line && (
                        <tr className="agent-line-row">
                          <td colSpan={4}>
                            <AgentLineView line={line} session={s} />
                          </td>
                        </tr>
                      )
                    );
                  })()}
                  {/* A session Rubato launched can be messaged by its owner and read by everyone (ADR 0051). */}
                  {s.launch_id && (
                    <tr className="chat-row">
                      <td colSpan={4}>
                        <SessionChat session={s} me={me} />
                      </td>
                    </tr>
                  )}
                </Fragment>
              ))}
            </tbody>
          </table>
        ) : (
          <p className="muted" data-testid="no-sessions">
            No session yet.{finished ? "" : " One starts from the top of this issue, in your own companion."}
          </p>
        )}
      </div>

    </section>
  );
}
