// In the "room" project, after "dev" (playwright.config.ts): it pins and launches issues 940 and
// 941, which the map tests must not see. Two people: the page is m0x6A's, the dev user; alice is
// a second browser context.
import { type Browser, type Page, expect, test } from "@playwright/test";
import WebSocket from "ws";
import { openSection, switchWorkspace } from "./shell.ts";

const base = process.env["RUBATO_E2E_URL"] ?? "http://127.0.0.1:18090";
const REPO = "m0x6A/rubato";
/** With RUBATO_E2E_SHOTS=<dir>, each view these tests reach is saved there, for a UX review. */
const shots = process.env["RUBATO_E2E_SHOTS"];

async function shot(page: Page, name: string) {
  if (!shots) {
    return;
  }
  for (const [width, scheme] of [[1280, "dark"], [400, "light"]] as const) {
    await page.setViewportSize({ width, height: 900 });
    await page.emulateMedia({ colorScheme: scheme });
    await page.waitForTimeout(400);
    await page.screenshot({ path: `${shots}/${name}-${width}-${scheme}.png` });
  }
  await page.setViewportSize({ width: 1280, height: 720 });
}

const now = () => new Date().toISOString();
const at = (path: string) => `${base}/api/t/default/w/default${path}`;

async function send(method: string, url: string, body: unknown, user = "m0x6A") {
  const r = await fetch(url, { method, headers: { "content-type": "application/json", "x-rubato-dev-user": user }, body: JSON.stringify(body) });
  expect(r.ok, `${method} ${url}: ${r.status}`).toBe(true);
  return r;
}

async function asAlice(browser: Browser): Promise<Page> {
  return (await browser.newContext({ extraHTTPHeaders: { "x-rubato-dev-user": "alice" } })).newPage();
}

/** m0x6A's companion, with a session launched on `number`: what it was sent, and a way to say things. */
async function launchedSession(number: number) {
  const issue = { repo: REPO, number };
  await send("POST", at("/pins"), { issue, target: { kind: "node", id: "web" } });
  const companion_id = crypto.randomUUID();
  const start = await (await send("POST", `${base}/api/pair/start`, { companion_id, hostname: "topics-box", companion_version: "e2e" })).json();
  await send("POST", `${base}/api/pair/approve`, { user_code: start.user_code });
  const poll = await (await send("POST", `${base}/api/pair/poll`, { device_code: start.device_code })).json();
  const ws = new WebSocket(`${base.replace(/^http/, "ws")}/ws/companion`, { headers: { authorization: `Bearer ${poll.token}` } });
  await new Promise<void>((ok, fail) => {
    ws.once("open", () => ok());
    ws.once("error", fail);
  });
  const got: Record<string, unknown>[] = [];
  ws.on("message", (d) => got.push(JSON.parse(String(d)).message));
  let seq = 0;
  const say = (message: Record<string, unknown>) => ws.send(JSON.stringify({ seq: (seq += 1), sent_at: now(), message }));
  const received = async (type: string) => {
    await expect.poll(() => got.some((m) => m["type"] === type), { timeout: 20_000 }).toBe(true);
    return got.find((m) => m["type"] === type) as Record<string, string>;
  };
  say({ type: "hello", companion_id, user: "m0x6A", companion_version: "e2e", protocol_version: 1, last_seen_server_seq: 0, capabilities: ["agent_mcp", "topics", "session_input", "draft_mirror"] });
  await received("welcome");
  await send("POST", at("/launch"), { issue, slug: "topics", companion_id });
  const cmd = await received("launch");
  const session = (status: string) => say({ type: "sessions", sessions: [{ companion_id, user: "m0x6A", cwd: `/w/${number}`, branch: cmd["branch"], repo: REPO, issue, status, source: "hook", last_seen: now(), launch_id: cmd["id"], session_id: cmd["session_id"] }] });
  session("idle");
  const draft = (body: string) => {
    const path = `docs/plans/${number}.md`;
    const text = `---\nissue: ${REPO}#${number}\ntitle: "Topics"\nspend_cap_usd: 5\nattempt_limit: 1\n---\n\n# Topics\n\n## What the change does\n\n${body}\n\n## Affected parts\n\n| Node | Status | What changes | Seams |\n| --- | --- | --- | --- |\n| web | affected | draws it | |\n`;
    say({ type: "draft", launch_id: cmd["id"], issue, branch: cmd["branch"], files: [{ path, text }], bundle_hash: crypto.randomUUID(), at: now() });
  };
  return { ws, say, received, draft, launch_id: cmd["id"] as string };
}

test("an agent asks, a teammate answers, and the owner sends the answer to their agent", { tag: ["@topics.agent-asks-a-person", "@topics.needs-you"] }, async ({ page, browser }) => {
  const s = await launchedSession(940);
  const id = crypto.randomUUID();
  s.say({ type: "agent_question", id, launch_id: s.launch_id, text: "Does a reply count as an answer?", why: "The plan's second table depends on it.", options: ["No, only a chosen answer", "Yes, the newest reply"], part: "web", at: now() });

  // It waits for the agent's owner, who sees it wherever they are.
  await page.goto("/");
  await expect(page.getByTestId("place-needs-you")).toContainText(/[1-9]/, { timeout: 20_000 });
  await expect(page).toHaveTitle(/^\(\d+\) Rubato$/);
  await page.getByTestId("place-needs-you").click();
  const card = page.getByTestId(`topic-${id}`);
  await expect(card).toContainText("Does a reply count as an answer?");
  await shot(page, "needs-you-question");

  // alice answers it in the issue's room: one press.
  const alice = await asAlice(browser);
  await alice.goto(`/#/issues/${REPO}/940/room`);
  await alice.getByTestId(`topic-${id}`).getByRole("button", { name: "No, only a chosen answer" }).click();
  await expect(alice.getByTestId("topics-settled")).toContainText("Answered (1)");

  // Her words reach the agent only when its owner sends them (ADR 0050).
  await expect(card).toContainText("alice answered your agent.");
  await shot(page, "needs-you-pass-on");
  await card.getByRole("button", { name: "Send the answer to your agent" }).click();
  const message = await s.received("session_message");
  expect(JSON.stringify(message)).toContain("No, only a chosen answer");
  await expect(page.getByTestId(`topic-${id}`)).toHaveCount(0);
  s.ws.close();
});

test("changes asked of a draft go to its owner, and back to whoever asked once the draft moved", { tag: ["@topics.ask-for-changes"] }, async ({ page, browser }) => {
  const s = await launchedSession(941);
  s.draft("It keeps one table.");
  const alice = await asAlice(browser);
  await alice.goto(`/#/issues/${REPO}/941/plan`);
  await alice.getByRole("button", { name: "Ask for changes…" }).click({ timeout: 30_000 });
  await alice.getByLabel("What should change").fill("Say what happens to the old rows.");
  await alice.getByLabel("About").selectOption("What the change does");
  await shot(alice, "ask-for-changes");
  await alice.getByRole("button", { name: "Ask for changes", exact: true }).click();
  await expect(alice.getByTestId("topics")).toContainText("Waits for m0x6A");
  await shot(alice, "plan-with-changes");

  await page.goto("/#/needs-you");
  const card = page.locator('[data-kind="changes"]').filter({ hasText: "Say what happens to the old rows." });
  await expect(card).toContainText("alice asks for changes to your draft.");
  await card.getByRole("button", { name: "Send to your agent" }).click();
  expect(JSON.stringify(await s.received("session_message"))).toContain("Say what happens to the old rows.");

  s.draft("It keeps one table. The old rows move into it.");
  await expect(card).toHaveCount(0, { timeout: 20_000 });
  await alice.goto("/#/needs-you");
  const hers = alice.locator('[data-kind="changes"]').filter({ hasText: "Say what happens to the old rows." });
  await expect(hers).toContainText("The draft changed since you asked for this.");
  await hers.getByRole("button", { name: "The changes are made" }).click();
  await expect(hers).toHaveCount(0);
  s.ws.close();
});

test("an issue has a room before there is a plan, and what one has not read waits for them", { tag: ["@room.before-there-is-a-plan", "@topics.needs-you"] }, async ({ page, browser }) => {
  // #902 is open and nobody planned it.
  await send("POST", at("/pins"), { issue: { repo: REPO, number: 902 }, target: { kind: "node", id: "web" } });
  await page.goto(`/#/issues/${REPO}/902/room`);
  await page.getByLabel("Message to the room").fill("Is this one issue or two?");
  await page.getByRole("button", { name: "Post", exact: true }).click();
  await expect(page.getByRole("list", { name: "Messages in the room" })).toContainText("Is this one issue or two?");
  await shot(page, "issue-room");
  await page.goto("/#/status");

  const alice = await asAlice(browser);
  await alice.goto(`/#/issues/${REPO}/902/room`);
  await expect(alice.getByRole("list", { name: "Messages in the room" })).toContainText("Is this one issue or two?");
  await alice.getByLabel("Message to the room").fill("Two: the list and the page.");
  await alice.getByRole("button", { name: "Post", exact: true }).click();

  await page.getByTestId("place-needs-you").click();
  const unread = page.getByTestId("needs-you").locator("li").filter({ hasText: "1 new message in the room, the last from alice." });
  await expect(unread).toBeVisible({ timeout: 20_000 });
  await unread.getByRole("button", { name: "Read" }).click();
  await expect(page.getByRole("list", { name: "Messages in the room" })).toContainText("Two: the list and the page.");
  await page.getByRole("button", { name: "← needs you" }).click();
  await expect(unread).toHaveCount(0, { timeout: 20_000 });
});

test("two plans on a seam get one agreement, kept on the seam", { tag: ["@topics.agree-on-a-seam"] }, async ({ page, browser }) => {
  // The seeded plans of #914 and #915 both touch companion-server.
  const id = crypto.randomUUID();
  const text = `A replayed envelope is taken once (${id.slice(0, 4)}).`;
  await page.goto("/#/map?sel=seam:companion-server");
  await expect(page.getByTestId("ask-here")).toHaveText("Agree on this seam…");
  await page.getByTestId("ask-here").click();
  await expect(page.getByLabel("What both sides hold to")).toBeFocused();
  await shot(page, "agree-on-a-seam");
  await page.getByRole("button", { name: "Cancel" }).click();
  // alice proposes it to m0x6A by name; the test server has no member list to choose from.
  await send("POST", at("/topics"), { id, kind: "agreement", text, part: "companion-server", issues: [{ repo: REPO, number: 914 }, { repo: REPO, number: 915 }], asked_of: ["m0x6A"] }, "alice");
  await page.getByTestId("place-needs-you").click();
  const card = page.getByTestId(`topic-${id}`);
  await card.getByRole("button", { name: "Agree", exact: true }).click();
  await expect(card).toHaveCount(0);
  const alice = await asAlice(browser);
  await alice.goto("/#/map?sel=seam:companion-server");
  await alice.getByTestId("topics-settled").locator("summary").first().click();
  await expect(alice.getByTestId(`topic-${id}`)).toContainText("Agreed by you, m0x6A");
  await shot(alice, "seam-agreed");
});

test("a person sees whom they wait for, and hears the answer once", { tag: ["@topics.hear-back"] }, async ({ page, browser }) => {
  const id = crypto.randomUUID();
  const text = `Does the web keep its own list (${id.slice(0, 4)})?`;
  await send("POST", at("/topics"), { id, kind: "question", text, part: "web", asked_of: ["alice"] }, "m0x6A");
  await page.goto("/#/needs-you");
  const card = page.getByTestId(`topic-${id}`);
  await page.getByTestId("needs-others").locator("summary").first().click();
  await expect(card).toBeVisible();
  await expect(page.getByTestId(`need-others:${id}`)).toContainText("Waits for alice.");
  await shot(page, "needs-you-others");

  const alice = await asAlice(browser);
  await alice.goto("/#/needs-you");
  const hers = alice.getByTestId(`topic-${id}`);
  await hers.getByRole("button", { name: "Answer…" }).click();
  await hers.getByLabel("Your answer").fill("No, it reads the server's.");
  await hers.getByRole("button", { name: "Answer", exact: true }).click();
  await expect(hers).toHaveCount(0);

  await expect(page.locator(`[data-testid^="need-news:${id}"]`)).toContainText("alice answered your question.");
  await expect(card).toContainText("No, it reads the server's.");
  await shot(page, "needs-you-answered");
  await card.getByRole("button", { name: "Got it" }).click();
  await expect(card).toHaveCount(0);
});

test("a goal gathers issues, and each says what it is part of", { tag: ["@topics.goal"] }, async ({ page }) => {
  await send("POST", at("/pins"), { issue: { repo: REPO, number: 903 }, target: { kind: "node", id: "web" } });
  await page.goto("/#/issues/goals");
  await page.getByTestId("new-goal").click();
  await page.getByLabel(/The goal/).fill("Plan as a team\nTwo plans keep meeting on the same seam.");
  await page.getByRole("button", { name: "Add goal" }).click();
  const goal = page.getByTestId("goals").locator("details").filter({ hasText: "Plan as a team" });
  await expect(goal).toContainText("no issues yet");
  await goal.getByLabel("Add an issue to Plan as a team").selectOption(`${REPO}#903`);
  await expect(goal).toContainText("0 of 1 done");
  await shot(page, "goals");
  await goal.getByRole("button", { name: "Backlog: another unpinned issue" }).click();
  await expect(page.getByTestId("goal-line")).toContainText("Part of Plan as a team");
  await shot(page, "issue-with-goal");
});

test("a part says who to ask", { tag: ["@map.people-of-a-part"] }, async ({ page }) => {
  await page.goto("/");
  await switchWorkspace(page, "shop");
  await page.goto(`${new URL(page.url()).pathname}#/map?sel=part:checkout`);
  await expect(page.getByTestId("part-people")).toHaveText("Ask alice");
  await shot(page, "part-people");
});
