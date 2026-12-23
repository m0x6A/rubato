import { expect, test } from "@playwright/test";
import type { Me, Overview } from "../src/protocol.ts";
import { routeOverview } from "./fixtures/traffic.ts";

// Issue #80: plans of voice-note issues nobody pinned are found by their `issue/` branch
// (ADR 0032), listed under Plans with where they fit, and a plan that does not fit cannot be
// accepted (ADR 0029). The dev server keeps no tokens, so Accept says why it cannot post.
test("plans from voice-note issues show where they fit", { tag: ["@plans.found-by-branch", "@plans.unfit-cannot-be-accepted"] }, async ({ page }) => {
  await page.goto("/");
  await page.getByTestId("tab-plans").click();
  const fits = page.getByTestId("plan-row-914");
  await expect(fits).toBeVisible({ timeout: 30_000 });
  // A row says so only when something is wrong: the one that fits carries no badge for it.
  await expect(fits).not.toContainText("does not fit");
  await expect(fits).toContainText("2 data models");
  await expect(fits).toContainText("found by its branch");
  const unfit = page.getByTestId("plan-row-915");
  await expect(unfit).toContainText("does not fit");
  // A plan that does not fit cannot be accepted: its plan says why, where Accept is.
  await unfit.getByRole("button", { name: "m0x6A/rubato#915" }).click();
  const where = page.getByTestId("where-it-fits");
  await expect(where.getByTestId("fit-verdict")).toHaveText("does not fit the map");
  await expect(where.getByRole("button", { name: "Accept plan" })).toBeDisabled();
  await page.getByRole("button", { name: "← all plans" }).click();

  await fits.getByRole("button", { name: "m0x6A/rubato#914" }).click();
  await expect(where.getByTestId("fit-verdict")).toHaveText("fits the map");
  await expect(where.getByTestId("data-models")).toContainText("voice_notes");
  await expect(where.getByTestId("data-models")).toContainText("crosses companion-server");
  await expect(where.getByTestId("accept-why")).toContainText("cannot comment as you");
  // Not pinned, it still shows on the parts its plan names.
  await expect(page.getByTestId("node-rubato-companion")).toContainText(/\d+ plans? names? it/);
});

// Issue #265: the plans are a board. Its columns sit side by side once the panel is wide, a row
// opens the plan as a part of its issue (issue #357; the map still paints it, and the way back is
// the board), and the finished plan of #930 is only under Done.
test("the plans board: columns in a wide panel, a plan opened from a row, finished plans on request", { tag: ["@plans.board", "@plans.done-view"] }, async ({ page, baseURL }) => {
  await page.request.post(`${baseURL}/api/t/default/w/default/pins`, { data: { issue: { repo: "m0x6A/rubato", number: 930 }, target: { kind: "node", id: "plan-check" } } });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/");
  await page.getByTestId("tab-plans").click();
  await expect(page.getByTestId("plan-row-914")).toBeVisible({ timeout: 30_000 });
  const tops = () =>
    page.evaluate(() => ["plans-proposed", "plans-open"].map((id) => Math.round(document.querySelector(`[data-testid="${id}"]`)!.closest(".plan-column")!.getBoundingClientRect().left)));
  const [narrowProposed, narrowOpen] = await tops();
  expect(narrowOpen).toBe(narrowProposed);
  await page.getByTestId("panel-size").click();
  await expect(page.getByTestId("body")).toHaveAttribute("data-panel", "wide");
  const [wideProposed, wideOpen] = await tops();
  console.log(`plan columns: stacked at ${narrowProposed}/${narrowOpen}, side by side at ${wideProposed}/${wideOpen}`);
  expect(wideOpen!).toBeGreaterThan(wideProposed! + 200);

  // No row accepts, and nothing repeats the columns' counts above them.
  await expect(page.getByTestId("plans-panel").getByRole("button", { name: "Accept plan" })).toHaveCount(0);
  await expect(page.locator(".big-counts")).toHaveCount(0);

  // A row opens the plan, in its issue; Plans stays the place, and the map paints the plan.
  await page.getByTestId("plan-row-914").getByRole("button", { name: "m0x6A/rubato#914" }).click();
  const detail = page.getByTestId("issue-detail");
  await expect(page).toHaveURL(/#\/issues\/m0x6A\/rubato\/914\/plan\?from=plans$/);
  await expect(detail.getByTestId("section-plan")).toHaveAttribute("aria-current", "page");
  await expect(detail.getByTestId("where-it-fits")).toBeVisible();
  // The plan is accepted where it is read.
  await expect(detail.getByTestId("accept-plan")).toBeVisible();
  await expect(page.getByTestId("tab-plans")).toHaveClass(/active/);
  await expect(page.getByTestId("node-rubato-companion")).toHaveClass(/paint-affected/);
  await detail.getByRole("button", { name: "← all plans" }).click();
  await expect(page.getByTestId("plan-columns")).toBeVisible();

  // The finished plan is not on the board until Done is asked for, and has nothing to accept.
  await expect(page.getByTestId("plan-row-930")).toHaveCount(0);
  await page.getByTestId("plans-view-done").click();
  const done = page.getByTestId("plan-row-930");
  await expect(done).toBeVisible({ timeout: 30_000 });
  await expect(done).toContainText("closed");
  await expect(done.getByTestId("accept-plan")).toHaveCount(0);
  await expect(page).toHaveURL(/#\/plans\/done$/);
  await done.getByRole("button", { name: "m0x6A/rubato#930" }).click();
  await expect(detail.getByTestId("finished-note")).toBeVisible();
  await expect(detail.getByTestId("where-it-fits")).toBeVisible();
  await expect(detail.getByTestId("accept-plan")).toHaveCount(0);
  // Escape goes up: to the finished plans, where it was opened from.
  await detail.getByRole("heading", { level: 2 }).first().press("Escape");
  await expect(done).toBeVisible();
  await expect(page.getByTestId("plans-view-done")).toHaveAttribute("aria-pressed", "true");
});

test("connected repos list the map's repo", { tag: "@repos.lists-map-repo" }, async ({ page }) => {
  await page.goto("/");
  await page.getByTestId("tab-repos").click();
  const row = page.getByTestId("repo-m0x6A/rubato");
  await expect(row).toBeVisible();
  await expect(row).toContainText(/\d+ open issues?/);
  await expect(row).not.toContainText("Not in the map");
});

// Issue #333 (ADR 0084): the e2e server runs with RUBATO_CONTEXT_GRAPH=1 and builds the graph of
// the seeded repository at start, from a real `git archive`. The Repos tab says where that graph
// stands: the head it was built at, when a tick last found it current, and its size.
test("Repos says how fresh each context graph source is: one line while current, each source one press away", { tag: "@repos.context-graph-age" }, async ({ page }) => {
  await page.goto("/");
  await page.getByTestId("tab-repos").click();
  // The workspace's map and pins, and the team's shared facts: one quiet line above the repositories
  // while both are current (the first build runs right after start), each with its age when opened.
  const shared = page.getByTestId("graph-shared");
  await expect(shared.locator("summary")).toHaveText("Context graph: current", { timeout: 60_000 });
  await shared.locator("summary").click();
  await expect(page.getByTestId("graph-workspace/default/default")).toContainText(/map [0-9a-f]{7} · checked/);
  await expect(page.getByTestId("graph-team")).toContainText(/checked \d+[smh] ago/);
  // A repository's own source is in the repository's view.
  await expect(page.getByTestId("graph-m0x6A/rubato")).toHaveCount(0);
  await page.getByTestId("repo-open-m0x6A/rubato").click();
  const line = page.getByTestId("graph-m0x6A/rubato");
  await expect(line).toHaveAttribute("data-state", "current", { timeout: 60_000 });
  await expect(line).toHaveText(/^context graph: [0-9a-f]{7} · checked \d+[smh] ago · [\d,]+ nodes$/);
});

// Issue #283: Accept plan says what it did, on the row. The dev server keeps no tokens and has no
// GitHub to post to, so the page is told it may act, the post is answered here after a moment,
// and the overview then counts the approval, as it does once the comment is on the issue.
test("Accept plan reads Accepting… while it posts; the plan keeps the sentence and its row moves to Open", { tag: "@plans.accept-says-so" }, async ({ page }) => {
  let accepted = false;
  await page.route("**/api/me", async (route) => {
    const res = await route.fetch();
    await route.fulfill({ response: res, json: { ...((await res.json()) as Me), can_act_on_github: true } });
  });
  await routeOverview(page, (o: Overview) => ({
    ...o,
    issues: o.issues.map((i) =>
      accepted && i.issue.number === 914 ? { ...i, approval: { version: "current" as const, record: { issue: i.issue, comment_id: 1, author: "dev", sha: i.plan_sha ?? null, created_at: new Date().toISOString(), url: "https://github.invalid/c/1" } } } : i,
    ),
  }));
  let release: () => void = () => {};
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/api/t/default/w/default/plans/approve", async (route) => {
    await held;
    accepted = true;
    await route.fulfill({ json: { state: "posted", body: "Approved: plan" } });
  });
  await page.goto("/");
  await page.getByTestId("tab-plans").click();
  const row = page.getByTestId("plan-row-914");
  await expect(page.getByTestId("plans-proposed").getByTestId("plan-row-914")).toBeVisible({ timeout: 30_000 });
  // A plan is accepted where it is read: in its issue's Plan part.
  await row.getByRole("button", { name: "m0x6A/rubato#914" }).click();
  const plan = page.getByTestId("where-it-fits");
  await plan.getByRole("button", { name: "Accept plan" }).click();
  await expect(plan.getByRole("button", { name: "Accepting…" })).toBeDisabled();
  release();
  await expect(plan.getByTestId("plan-accepted")).toContainText("Accepted: posted");
  await expect(plan.getByRole("button", { name: "Accept plan" })).toHaveCount(0);
  // Back on the board, the plan is under Open.
  await page.getByRole("button", { name: "← all plans" }).click();
  await expect(page.getByTestId("plans-open").getByTestId("plan-row-914")).toBeVisible();
});

// Issue #380: the agent's Review: reply is a document, read on a page of its own. The dev server
// has no launched session, so the overview gains one and its log is served here.
const REVIEW = "Review: full — passed\n\n## Risk map\n\n| Rank | Where | Why |\n| --- | --- | --- |\n| 1 | web-server | the approval crosses it |\n| 2 | rubato-server | a new table |\n\n## Findings\n\n1. **Blocker**: none.\n2. *Should fix*: the O-row names no dashboard panel.\n\n```text\nchecked 11 rows\n```\n\n<img src=\"https://example.invalid/x.png\" onerror=\"alert(1)\">";
async function withReview(page: import("@playwright/test").Page) {
  await page.route("**/api/t/default/w/default/overview", async (route) => {
    const res = await route.fetch();
    const o = (await res.json()) as Overview;
    for (const issue of o.issues ?? []) {
      if (issue.issue.number === 915) {
        issue.sessions = [{ companion_id: "c-desk", user: "m0x6A", cwd: "/work/rubato-915", branch: "issue/915-voice", issue: issue.issue, repo: issue.issue.repo, source: "hook", status: "idle", last_seen: new Date().toISOString(), launch_id: "l-915" }];
      }
    }
    await route.fulfill({ response: res, json: o });
  });
  await page.route("**/api/t/default/launches/l-915/log", (route) =>
    route.fulfill({ json: { launch_id: "l-915", entries: [{ session_id: "s1", prompt_id: "p1", role: "assistant", kind: "review", text: REVIEW, at: new Date(Date.now() - 120_000).toISOString() }] } }),
  );
}

test("the agent's review is a page of its own, rendered as Markdown; back leads to the plan", { tag: ["@plans.review-page"] }, async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await withReview(page);
  await page.goto("/#/issues/m0x6A/rubato/915/review");
  const review = page.getByTestId("review-page");
  await expect(review.getByRole("heading", { name: "Risk map" })).toBeVisible({ timeout: 30_000 });
  await expect(page.locator("main.page[data-view=\"review\"]")).toBeVisible();
  await expect(page.locator("section.map")).toBeHidden();
  await expect(page.locator("aside.panel")).toHaveCount(0);
  await expect(review.getByRole("table")).toContainText("the approval crosses it");
  await expect(review.getByTestId("review-by")).toContainText("By m0x6A's agent");
  // A document's width, not the panel's 400 px.
  const width = (await review.getByTestId("md-body").boundingBox())!.width;
  expect(width, `the review is ${width}px wide`).toBeGreaterThan(700);
  // Untrusted text: no image is asked for, no element from its HTML (ADR 0079).
  await expect(review.locator("img")).toHaveCount(0);
  await review.getByTestId("plan-text-raw").click();
  await expect(review.locator("pre.draft-text")).toContainText("## Risk map");
  await page.keyboard.press("Escape");
  await expect(page).toHaveURL(/#\/issues\/m0x6A\/rubato\/915\/plan$/);
  await expect(page.locator("section.map")).toBeVisible();
  await page.goBack();
  await expect(review).toBeVisible();
  await review.getByRole("button", { name: "← the plan" }).click();
  await expect(page).toHaveURL(/#\/issues\/m0x6A\/rubato\/915\/plan$/);
  // An overview still on its way when the test ends is not a failure.
  await page.unrouteAll({ behavior: "ignoreErrors" });
});
