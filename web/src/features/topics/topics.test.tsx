import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { companion, issue, minutesAgo, overview } from "../../../test/fixtures.ts";
import type { Me, Topic, TopicsView } from "../../protocol.ts";
import { emitWebEvent } from "../live/index.ts";
import { AskForm, Goals, NeedsYou, TopicCard, TopicList, type Topics, TopicsContext, needsOf, placeOf, useTold, useTopicsSource } from "./index.ts";

const me: Me = { login: "bob" };
const REPO = "m0x6A/rubato";
const ref = { repo: REPO, number: 122 };
const topic = (id: string, extra: Partial<Topic> = {}): Topic => ({ id, kind: "question", text: `text ${id}`, asked_by: "alice", asked_of: ["bob"], waits_for: ["bob"], issue: ref, at: minutesAgo(5), state: "open", ...extra });
const view = (topics: Topic[] = [], extra: Partial<TopicsView> = {}): TopicsView => ({ topics, members: ["alice", "bob"], ...extra });

function within_(value: Partial<Topics>, ui: React.ReactNode) {
  const ctx: Topics = { view: view(), me, raise: vi.fn(async () => topic("new")), act: vi.fn(async (id) => ({ topic: topic(id) })), ...value };
  render(<TopicsContext.Provider value={ctx}>{ui}</TopicsContext.Provider>);
  return ctx;
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  document.title = "Rubato";
});

describe("what needs a person (ADR 0093)", () => {
  it("is empty before the topics, the overview or the person are known", () => {
    expect(needsOf(null, overview(), me)).toEqual({ you: [], anyone: [], others: [] });
    expect(needsOf(view([topic("a")]), null, me).you).toEqual([]);
    expect(needsOf(view([topic("a")]), overview(), null).you).toEqual([]);
  });

  it("holds only what waits for this person, whatever the case of the login, longest wait first", () => {
    const ov = overview({ issues: [issue(122, "web", { title: "Plan together" })] });
    const needs = needsOf(view([topic("new", { at: minutesAgo(1), waits_for: ["BOB"] }), topic("old", { at: minutesAgo(90) }), topic("not mine", { waits_for: ["carol"] })]), ov, me);
    expect(needs.you.map((n) => n.key)).toEqual(["topic:old", "topic:new"]);
    expect(needs.you[0]?.about).toBe("Plan together");
  });

  it("an answer nobody passed on waits for the agent's owner", () => {
    const t = topic("a", { state: "settled", waits_for: [], asked_by: "bob", launch_id: "l1", pass_by: "bob", outcome: { by: "alice", at: minutesAgo(2), option: "SQLite" } });
    expect(needsOf(view([t]), overview(), me).you[0]?.says).toBe("alice answered your agent. It has not been told yet.");
    expect(needsOf(view([t]), overview(), { login: "alice" }).you).toEqual([]);
  });

  it("changes wait for the owner until sent on, then for nobody until there is something to check", () => {
    const c = topic("c", { kind: "changes", asked_by: "alice", asked_of: ["bob"], waits_for: ["bob"], pass_by: "bob", draft: { branch: "b", rev: 1 } });
    const says = (t: typeof c, who: string) => needsOf(view([t]), overview(), { login: who }).you.map((n) => n.says);
    expect(says(c, "bob")).toEqual(["alice asks for changes to your draft."]);
    expect(says({ ...c, pass_by: null, passed_at: minutesAgo(1) }, "bob")).toEqual([]);
    const back = { ...c, pass_by: null, waits_for: ["alice"], to_check: true };
    expect(says(back, "alice")).toEqual(["The draft changed since you asked for this. Look again."]);
    expect(says({ ...back, made_at: minutesAgo(1) }, "alice")).toEqual(["bob says these changes are made. Look again."]);
  });

  it("an answer to one's own question can be sent on, and asks for nothing", () => {
    const t = topic("a", { state: "settled", waits_for: [], asked_by: "bob", pass_by: "bob", outcome: { by: "alice", at: minutesAgo(2), option: "SQLite" } });
    expect(needsOf(view([t]), overview(), me).you).toEqual([]);
    within_({}, <TopicCard topic={t} />);
    expect(screen.getByRole("button", { name: "Send the answer to your agent" })).toBeInTheDocument();
  });

  it("what came back is there until it was seen, and what waits for others is apart", () => {
    const at = minutesAgo(2);
    const answered = topic("a", { state: "settled", waits_for: [], asked_by: "bob", news_at: at, outcome: { by: "alice", at, option: "SQLite" } });
    const replied = topic("r", { asked_by: "bob", waits_for: ["alice"], news_at: at, replies: [{ id: "x", author: "carol", text: "Which one?", at }] });
    const waiting = topic("w", { asked_by: "bob", waits_for: ["alice"] });
    const needs = needsOf(view([answered, replied, waiting]), overview(), me);
    expect(needs.you.map((n) => n.says)).toEqual(["alice answered your question.", "carol replied to you."]);
    expect(needs.others.map((n) => [n.key, n.says])).toEqual([["others:w", "Waits for alice."]]);
    // Nobody else hears of it, and once seen it is gone.
    expect(needsOf(view([answered]), overview(), { login: "alice" }).you).toEqual([]);
    expect(needsOf(view([{ ...answered, news_at: null }]), overview(), me).you).toEqual([]);
  });

  it("changes whose asker has left the team are the draft owner's to end", () => {
    const t = topic("c", { kind: "changes", asked_by: "zoe", asked_of: ["bob"], waits_for: ["bob"], to_check: true, draft: { branch: "b", rev: 1 } });
    expect(needsOf(view([t]), overview(), me).you[0]?.says).toBe("zoe asked for these changes and has left the team. Are they made?");
    within_({}, <TopicCard topic={t} />);
    expect(screen.getByRole("button", { name: "The changes are made" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Not yet…" })).toBeNull();
  });

  it("unread rooms and calls for one's agent lead to the room", () => {
    const room = { repo: REPO, number: 122, branch: "" };
    const v = view([], {
      unread: [{ room, count: 2, last_author: "alice", last_at: minutesAgo(3) }],
      calls: [{ room, request: { id: "r1", owner: "bob", launch_id: "l1", requested_by: "alice", at: minutesAgo(9), state: "pending" } }],
    });
    const needs = needsOf(v, overview(), me);
    expect(needs.you.map((n) => n.says)).toEqual(["alice asks you to call your agent into the room.", "2 new messages in the room, the last from alice."]);
    expect(needs.you[1]?.to).toEqual({ view: "issue", issue: ref, section: "room", from: "needs-you" });
  });

  it("a reviewed plan is anyone's to approve, one's own when alone, and nobody's while changes are asked for", () => {
    const draft = { draft_id: "d1", branch: "issue/122-x", owner: "alice", rev: 2, at: minutesAgo(9), plan_sha: "p", bundle_hash: "h", live: true };
    const review = { issue: ref, author: "alice", comment_id: 1, track: "full", outcome: "passed", created_at: minutesAgo(8), url: "" };
    const ov = overview({ issues: [issue(122, "web", { draft, review })] });
    expect(needsOf(view(), ov, me)).toMatchObject({ you: [], anyone: [{ says: "alice's plan is reviewed and waits for approval." }] });
    expect(needsOf(view([], { members: ["bob"] }), ov, me)).toMatchObject({ you: [{ action: "Review plan" }], anyone: [] });
    const changes = topic("c", { kind: "changes", waits_for: ["alice"], draft: { branch: draft.branch, rev: 2 } });
    expect(needsOf(view([changes]), ov, me)).toEqual({ you: [], anyone: [], others: [] });
  });

  it("one's own blocked session, unless its question is already there", () => {
    const s = { session_id: "s1", launch_id: "l1", companion_id: "c1", user: "bob", cwd: "/w", source: "hook" as const, status: "blocked" as const, last_seen: minutesAgo(4) };
    const ov = overview({ companions: [companion("bob", true)], issues: [issue(122, "web", { sessions: [s] })] });
    expect(needsOf(view(), ov, me).you.map((n) => n.key)).toEqual(["session:l1"]);
    expect(needsOf(view(), ov, { login: "alice" }).you).toEqual([]);
    expect(needsOf(view([topic("a", { asked_by: "bob", launch_id: "l1" })]), ov, me).you.map((n) => n.key)).toEqual(["topic:a"]);
  });

  it("each topic is read in its place", () => {
    expect(placeOf(topic("a"))).toMatchObject({ view: "issue", section: "room" });
    expect(placeOf(topic("a", { draft: { branch: "b", rev: 1 } }))).toMatchObject({ view: "issue", section: "plan" });
    expect(placeOf(topic("a", { issue: null, part: "web-server", kind: "agreement" }))).toEqual({ view: "map" });
    expect(placeOf(topic("a", { issue: null, kind: "goal" }))).toEqual({ view: "issues", list: "goals" });
  });
});

describe("a topic's card", () => {
  it("says it was seen up to what was shown, and sends changes on as they were read", async () => {
    const act_ = vi.fn(async () => ({ topic: topic("a") }));
    const at = minutesAgo(2);
    within_({ act: act_ }, <TopicCard topic={topic("a", { state: "settled", waits_for: [], asked_by: "bob", news_at: at, outcome: { by: "alice", at, option: "SQLite" } })} />);
    fireEvent.click(screen.getByRole("button", { name: "Got it" }));
    expect(act_).toHaveBeenCalledWith("a", { act: "seen", up_to: at });
    const replies = [{ id: "r1", author: "alice", text: "The index too.", at }, { id: "r2", author: "carol", text: "Yes.", at }];
    within_({ act: act_ }, <TopicCard topic={topic("c", { kind: "changes", pass_by: "bob", replies })} />);
    fireEvent.click(screen.getByRole("button", { name: "Send to your agent" }));
    expect(act_).toHaveBeenCalledWith("c", { act: "pass_on", read: "r1" });
  });

  it("offers the answers of a question alike, says which its asker would pick, and answers with one press", async () => {
    const act_ = vi.fn(async () => ({ topic: topic("a"), delivered: true }));
    within_({ act: act_ }, <TopicCard topic={topic("a", { launch_id: "l1", options: ["SQLite", "Postgres"] })} lead />);
    expect(screen.getByRole("button", { name: "SQLite" })).not.toHaveClass("primary");
    expect(screen.getByText("alice's agent would pick the first.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Postgres" })).not.toHaveClass("primary");
    fireEvent.click(screen.getByRole("button", { name: "Postgres" }));
    expect(act_).toHaveBeenCalledWith("a", { act: "answer", option: "Postgres" });
    expect(await screen.findByText("Sent to your agent.")).toBeInTheDocument();
  });

  it("answers in one's own words, and says why it could not", async () => {
    const act_ = vi.fn(async () => Promise.reject(new Error("no network")));
    within_({ act: act_ }, <TopicCard topic={topic("a")} />);
    fireEvent.click(screen.getByRole("button", { name: "Answer…" }));
    const box = screen.getByLabelText("Your answer");
    expect(box).toHaveFocus();
    fireEvent.change(box, { target: { value: "Neither" } });
    fireEvent.click(screen.getByRole("button", { name: "Answer" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not reach the server");
    // What was typed is still there to send again.
    expect(screen.getByLabelText("Your answer")).toHaveValue("Neither");
  });

  it("only who asked for changes says they are made; only who is asked agrees", () => {
    const changes = topic("c", { kind: "changes", waits_for: ["alice"], asked_of: ["alice"] });
    const agreement = topic("g", { kind: "agreement", asked_of: ["alice", "carol"], waits_for: ["alice"], agreed: ["carol"], part: "web-server", issue: null });
    within_({}, <TopicList topics={[changes, agreement]} />);
    expect(screen.queryByRole("button", { name: "The changes are made" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Agree" })).toBeNull();
  });

  it("the owner says changes are made; who asked says not yet, with what is missing", async () => {
    const c = { kind: "changes" as const, asked_by: "alice", asked_of: ["bob"], waits_for: ["bob"], pass_by: "bob" };
    const owner = within_({}, <TopicCard topic={topic("c", c)} />);
    fireEvent.click(screen.getByRole("button", { name: "I have made them" }));
    expect(owner.act).toHaveBeenCalledWith("c", { act: "made" });
    cleanup();
    const asker = within_({ me: { login: "alice" } }, <TopicCard topic={topic("c", { ...c, waits_for: ["alice"], pass_by: null, to_check: true })} lead />);
    expect(screen.getByRole("button", { name: "The changes are made" })).toHaveClass("primary");
    fireEvent.click(screen.getByRole("button", { name: "Not yet…" }));
    fireEvent.change(screen.getByLabelText("What is still missing"), { target: { value: "The index." } });
    fireEvent.click(screen.getByRole("button", { name: "Not yet" }));
    await waitFor(() => expect(asker.act).toHaveBeenCalledWith("c", { act: "not_yet", text: "The index." }));
  });

  it("agreeing sends the wording that was read", () => {
    const { act: act_ } = within_({}, <TopicCard topic={topic("g", { kind: "agreement", text: "Errors are { reason }" })} />);
    fireEvent.click(screen.getByRole("button", { name: "Agree" }));
    expect(act_).toHaveBeenCalledWith("g", { act: "agree", text: "Errors are { reason }" });
  });

  it("nobody logged in is offered nothing", () => {
    within_({ me: null }, <TopicCard topic={topic("a", { options: ["x"] })} />);
    expect(screen.queryAllByRole("button")).toHaveLength(0);
  });

  it("settled ones are behind one press, and what was taken back is not shown", () => {
    within_({}, <TopicList topics={[topic("s", { state: "settled", outcome: { by: "bob", at: minutesAgo(1), option: "SQLite", text: "for now" } }), topic("w", { state: "withdrawn" })]} />);
    expect(screen.getByTestId("topics-settled").querySelector("summary")).toHaveTextContent("Settled (1)");
    expect(screen.getByTestId("topic-outcome")).toHaveTextContent("SQLite. for now · you");
    expect(screen.queryByTestId("topic-w")).toBeNull();
  });
});

describe("asking", () => {
  it("changes name the draft, the section and the words marked, and nobody is chosen: the owner makes them", async () => {
    const onDone = vi.fn();
    const { raise } = within_({}, <AskForm kind="changes" issue={ref} draft={{ branch: "issue/122-x", rev: 3, quote: "one row each" }} sections={["Tasks", "O-rows"]} onDone={onDone} />);
    expect(screen.queryByRole("group", { name: "Ask" })).toBeNull();
    expect(screen.getByRole("button", { name: "Ask for changes" })).toBeDisabled();
    fireEvent.change(screen.getByLabelText("What should change"), { target: { value: "Say who is woken" } });
    fireEvent.change(screen.getByLabelText("About"), { target: { value: "O-rows" } });
    fireEvent.click(screen.getByRole("button", { name: "Ask for changes" }));
    await waitFor(() => expect(onDone).toHaveBeenCalled());
    expect(raise).toHaveBeenCalledWith({ kind: "changes", text: "Say who is woken", issue: ref, draft: { branch: "issue/122-x", rev: 3, quote: "one row each", section: "O-rows" } });
  });

  it("a review needs someone; the map's people are suggested, and one never asks oneself", () => {
    within_({ view: view([], { members: ["alice", "bob", "carol"] }) }, <AskForm kind="review" issue={ref} suggested={["Carol", "bob"]} onDone={() => {}} />);
    expect(screen.getByLabelText("carol")).toBeChecked();
    expect(screen.getByLabelText("alice")).not.toBeChecked();
    expect(screen.queryByLabelText("bob")).toBeNull();
    fireEvent.change(screen.getByLabelText("What should they look at"), { target: { value: "the seam" } });
    expect(screen.getByRole("button", { name: "Ask" })).toBeEnabled();
    fireEvent.click(screen.getByLabelText("carol"));
    expect(screen.getByRole("button", { name: "Ask" })).toBeDisabled();
  });
});

describe("the Needs you page", () => {
  it("says so when nobody waits, and no answer of a question stands out", () => {
    const { rerender } = render(<NeedsYou needs={{ you: [], anyone: [], others: [] }} loaded onGo={() => {}} />);
    expect(screen.getByTestId("needs-nothing")).toHaveTextContent("Nobody waits for you.");
    const needs = needsOf(view([topic("a", { options: ["x", "y"], at: minutesAgo(50) }), topic("b", { options: ["z"] })]), overview(), me);
    rerender(
      <TopicsContext.Provider value={{ view: view(), me, raise: vi.fn(), act: vi.fn() }}>
        <NeedsYou needs={needs} loaded onGo={() => {}} />
      </TopicsContext.Provider>,
    );
    expect(document.querySelectorAll("button.primary")).toHaveLength(0);
  });

  it("what waits for others is folded away, with whom it waits for", () => {
    const needs = needsOf(view([topic("w", { asked_by: "bob", waits_for: ["alice"] })]), overview(), me);
    within_({}, <NeedsYou needs={needs} loaded onGo={() => {}} />);
    expect(screen.getByTestId("needs-nothing")).toBeInTheDocument();
    const fold = screen.getByTestId("needs-others");
    expect(fold).not.toHaveAttribute("open");
    expect(fold).toHaveTextContent("You wait for others (1)");
    expect(fold).toHaveTextContent("Waits for alice.");
  });

  it("a topic about a part alone names the part once", () => {
    const needs = needsOf(view([topic("p", { issue: null, part: "web-app" })]), overview(), me);
    within_({}, <NeedsYou needs={needs} loaded onGo={() => {}} />);
    expect(screen.getAllByText(/web-app/)).toHaveLength(1);
  });

  it("a request about a draft leads to the draft", () => {
    const onGo = vi.fn();
    const needs = needsOf(view([topic("r", { kind: "review", draft: { branch: "b", rev: 1 } })]), overview(), me);
    within_({}, <NeedsYou needs={needs} loaded onGo={onGo} />);
    fireEvent.click(screen.getByRole("button", { name: "Open the draft" }));
    expect(onGo).toHaveBeenCalledWith({ view: "issue", issue: ref, section: "plan", from: "needs-you" }, needs.you[0]);
  });
});

describe("being told without the page open", () => {
  const need = (key: string) => ({ key, about: "Plan together", says: "alice asks you.", at: minutesAgo(1), action: "Open", to: { view: "map" as const } });
  let shown: string[];
  beforeEach(() => {
    shown = [];
    class Fake {
      static permission = "granted";
      onclick: (() => void) | null = null;
      constructor(title: string, o: { tag: string }) {
        shown.push(`${title} ${o.tag}`);
      }
    }
    vi.stubGlobal("Notification", Fake);
    vi.stubGlobal("isSecureContext", true);
    localStorage.setItem("rubato.notify", "on");
  });
  afterEach(() => localStorage.removeItem("rubato.notify"));

  it("counts in the title; notifies once per new thing, only while hidden, and never for what was there at the start", () => {
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    const { rerender } = renderHook(({ n, ready }) => useTold(n, ready), { initialProps: { n: [] as ReturnType<typeof need>[], ready: false } });
    rerender({ n: [need("a")], ready: true });
    expect(document.title).toBe("(1) Rubato");
    expect(shown).toEqual([]);
    rerender({ n: [need("a"), need("b")], ready: true });
    rerender({ n: [need("a"), need("b")], ready: true });
    expect(shown).toEqual(["Plan together b"]);
    hidden.mockReturnValue(false);
    rerender({ n: [need("a"), need("b"), need("c")], ready: true });
    expect(shown).toHaveLength(1);
    rerender({ n: [], ready: true });
    expect(document.title).toBe("Rubato");
  });

  it("says nothing when it was not turned on", () => {
    localStorage.setItem("rubato.notify", "off");
    vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    const { rerender } = renderHook(({ n }) => useTold(n, true), { initialProps: { n: [] as ReturnType<typeof need>[] } });
    rerender({ n: [need("a")] });
    expect(shown).toEqual([]);
  });
});

describe("reading the topics", () => {
  it("reads again when the server says they changed, and keeps nothing from a server without topics", async () => {
    let body: unknown = view([topic("a")]);
    const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(async () => new Response(JSON.stringify(body), { status: 200 }));
    const { result } = renderHook(() => useTopicsSource(me, "k", true));
    await waitFor(() => expect(result.current.view?.topics).toHaveLength(1));
    body = view([topic("a"), topic("b")]);
    act(() => emitWebEvent({ type: "updated", at: minutesAgo(0), resource: { kind: "topics" } }));
    await waitFor(() => expect(result.current.view?.topics).toHaveLength(2));
    fetch.mockRestore();
    vi.spyOn(globalThis, "fetch").mockImplementation(async () => new Response("{}", { status: 200 }));
    const old = renderHook(() => useTopicsSource(me, "k", true));
    await act(async () => {});
    expect(old.result.current.view).toBeNull();
  });
});

describe("goals", () => {
  it("says how far the issues are, and takes one in and out", () => {
    const issues = [issue(1, "web", { title: "One", progress: { issue: { repo: REPO, number: 1 }, state: "done", last_seen: minutesAgo(1) } }), issue(2, "web", { title: "Two" }), issue(3, "web", { title: "Three" })];
    const goal = topic("g", { kind: "goal", text: "Plan as a team", why: "We work alone today", issue: null, issues: [issues[0]!.issue, issues[1]!.issue], asked_by: "bob", waits_for: [] });
    const { act: act_ } = within_({ view: view([goal]) }, <Goals overview={overview({ issues })} onOpen={() => {}} />);
    const el = screen.getByTestId("goal-g");
    expect(el.querySelector("summary")).toHaveTextContent("Plan as a team 1 of 2 done");
    fireEvent.change(within(el).getByLabelText("Add an issue to Plan as a team"), { target: { value: `${REPO}#3` } });
    expect(act_).toHaveBeenCalledWith("g", { act: "set_issues", issues: [issues[0]!.issue, issues[1]!.issue, issues[2]!.issue] });
  });

  it("is closed for the team only after asking, and a reached one is still there to read", () => {
    const goal = topic("g", { kind: "goal", text: "Plan as a team", issue: null, issues: [], waits_for: [], asked_by: "bob" });
    const past = topic("p", { kind: "goal", text: "Ship the map", issue: null, issues: [], waits_for: [], state: "settled", outcome: { by: "alice", at: minutesAgo(9) } });
    const { act: act_ } = within_({ view: view([goal, past]) }, <Goals overview={overview()} onOpen={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: "Reached…" }));
    expect(act_).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Yes, reached" }));
    expect(act_).toHaveBeenCalledWith("g", { act: "done" });
    expect(screen.getByTestId("goals-reached")).toHaveTextContent("Ship the map · alice");
  });

  it("is talked about in its place", async () => {
    const goal = topic("g", { kind: "goal", text: "Plan as a team", issue: null, issues: [], waits_for: [], replies: [{ id: "r1", author: "alice", text: "Start with the room.", at: minutesAgo(2) }] });
    const { act: act_ } = within_({ view: view([goal]) }, <Goals overview={overview()} onOpen={() => {}} />);
    expect(screen.getByRole("list", { name: "Said about Plan as a team" })).toHaveTextContent("Start with the room.");
    fireEvent.click(screen.getByRole("button", { name: "Talk about it…" }));
    fireEvent.change(screen.getByLabelText("About this goal"), { target: { value: "Yes." } });
    fireEvent.click(screen.getByRole("button", { name: "Say it" }));
    await waitFor(() => expect(act_).toHaveBeenCalledWith("g", expect.objectContaining({ act: "reply", text: "Yes." })));
  });

  it("the first line is the goal, the rest why", async () => {
    const { raise } = within_({}, <Goals overview={overview()} onOpen={() => {}} />);
    fireEvent.click(screen.getByTestId("new-goal"));
    fireEvent.change(screen.getByLabelText(/The goal/), { target: { value: "Plan as a team\nWe work alone today" } });
    fireEvent.click(screen.getByRole("button", { name: "Add goal" }));
    await waitFor(() => expect(raise).toHaveBeenCalledWith({ kind: "goal", text: "Plan as a team", why: "We work alone today" }));
  });
});
