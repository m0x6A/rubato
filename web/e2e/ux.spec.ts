import { type Page, expect, test } from "@playwright/test";
import { routeOverview } from "./fixtures/traffic.ts";
import { openSection, showNotPinned } from "./shell.ts";

// The UX walkthrough of 2026-11-26: what a person new to Rubato tripped over, made plain.
// #915 has a plan on issue/915-voice and no test pins it, so it stays tracked and not pinned.

test("an issue with a plan but no pin is listed once, and counted once", { tag: ["@issues.listed-once"] }, async ({ page }) => {
  await page.goto("/");
  await expect(page.getByTestId("issue-row-915")).toContainText("not pinned");
  await showNotPinned(page);
  await expect(page.getByTestId("backlog-row-915")).toHaveCount(0);
  // The repo's folded list lists and counts every open issue once. (Its count is not compared with
  // the rack's: an issue just created through Rubato is tracked before the next GitHub poll lists
  // it, and other tests create issues in parallel.)
  await page.getByTestId("tab-repos").click();
  const work = page.getByTestId("repo-work-m0x6A/rubato");
  await page.getByTestId("repo-open-m0x6A/rubato").click();
  await expect(work.getByTestId("repo-issue-915")).toHaveCount(1);
  const ids = await work.getByTestId("repo-issues").locator("li").evaluateAll((rows) => rows.map((r) => r.getAttribute("data-testid")));
  expect(new Set(ids).size).toBe(ids.length);
  await expect(work.getByTestId("repo-work-issues")).toContainText(`${ids.length} open issue`);
});

test("Escape closes the issue, then the selection; not while typing", { tag: ["@map.escape-closes"] }, async ({ page }) => {
  // Typing in a field and pressing Escape leaves everything as it is: the list, and the seam selected.
  await page.goto("/#/issues/not-pinned?sel=seam:companion-server");
  await page.getByRole("searchbox", { name: "Filter not-pinned issues" }).fill("x");
  await page.keyboard.press("Escape");
  // (A search field clears itself on Escape; what must not happen is the view or the selection going.)
  await expect(page).toHaveURL(/#\/issues\/not-pinned\?sel=seam:companion-server$/);
  await expect(page.getByTestId("backlog")).toBeVisible();

  await page.goto("/");
  await page.getByTestId("seam-companion-server").click();
  // The inspector is the view: the issue list is not under it, and it offers the new issue.
  await expect(page.getByTestId("inspector")).toBeVisible();
  await expect(page.getByTestId("issue-list")).toHaveCount(0);
  await expect(page.getByTestId("new-issue-here")).toBeVisible();
  await expect(page.getByTestId("new-issue-start")).toHaveCount(0);
  // An issue opened from the seam closes first, and the seam stays selected.
  await page.getByTestId("inspector").getByRole("button", { name: /#912/ }).first().click();
  await expect(page.getByTestId("issue-detail")).toBeVisible();
  await page.getByTestId("issue-detail").getByRole("heading", { level: 2 }).press("Escape");
  await expect(page.getByTestId("issue-detail")).toHaveCount(0);
  await expect(page.getByTestId("inspector")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("inspector")).toHaveCount(0);
  await expect(page.getByTestId("new-issue-start")).toBeVisible();
});

test("a new issue started with nothing selected asks where it fits", { tag: ["@new-issue.choose-place"] }, async ({ page }) => {
  await page.goto("/");
  await page.getByTestId("new-issue-start").click();
  const form = page.getByTestId("new-issue");
  const where = form.getByLabel("Where it fits");
  await expect(where).toHaveValue("");
  await expect(where.locator("option:checked")).toHaveText("Choose a part or seam…");
  await form.getByLabel("Title").fill("A title");
  await form.getByLabel("Summary").fill("A summary.");
  await form.getByLabel("What the change does").fill("Does a thing");
  await form.getByLabel("How we'll know it works").fill("It shows");
  await form.getByLabel("What it must not break").fill("Nothing else");
  await expect(form).toContainText("Still needed: a part or seam under Where it fits.");
  await expect(form.getByRole("button", { name: /^Create in/ })).toBeDisabled();
  await where.selectOption({ label: "plan-check" });
  await expect(form).not.toContainText("Still needed");
  await form.getByRole("button", { name: "Cancel" }).click();
});

test("pairing says how, step by step, from an issue that cannot start yet", { tag: ["@companions.pairing-steps"] }, async ({ page, baseURL }) => {
  await page.goto("/");
  await page.getByTestId("issue-row-915").click();
  await expect(page.getByTestId("issue-detail")).toBeVisible();
  // map.spec.ts connects a companion as this user for a moment; while it is connected the issue
  // offers Start session instead, so the way to Companions is then its tab.
  // (#915 has no pin, so its own next step is Pin to…; #912 is pinned.)
  await page.goto("/#/issues/m0x6A/rubato/912");
  const next = page.getByTestId("issue-next");
  if ((await next.getAttribute("data-next")) === "pair") {
    await expect(next).toContainText("a companion on your machine starts sessions");
    await next.getByRole("button", { name: "Pair a companion" }).click();
    // Pairing is a view of its own, with its address.
    await expect(page).toHaveURL(/#\/companions\/pair$/);
  } else {
    await page.goto("/#/companions/pair");
  }
  const panel = page.getByTestId("companions");
  await expect(panel).toContainText(`rubato-companion pair --server ${baseURL}`);
  await expect(panel.getByLabel("Code from rubato-companion pair")).toBeVisible();
  await expect(panel).toContainText("rubato-companion run");
});

test("edit mode says how to edit the map", { tag: ["@map.edit-hint"] }, async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Edit map" }).click();
  const hint = page.getByTestId("edit-hint");
  await expect(hint).toContainText("Double-click the canvas to add a part");
  await expect(hint).toContainText("draw a seam");
  await page.getByRole("button", { name: "Edit map" }).click();
  await expect(hint).toHaveCount(0);
});

test("Plans from another tab shows the board; Back returns to the open issue", { tag: ["@plans.board-from-another-tab"] }, async ({ page }) => {
  await page.goto("/");
  await page.getByTestId("issue-row-915").click();
  await expect(page.getByTestId("issue-detail")).toBeVisible();
  await page.getByTestId("tab-plans").click();
  await expect(page.getByTestId("plan-columns")).toBeVisible();
  await expect(page.getByTestId("issue-detail")).toHaveCount(0);
  // One view at a time (issue #357): the board took the issue's place, and Back returns to it.
  await page.goBack();
  await expect(page.getByTestId("issue-detail")).toBeVisible();
});

test("Accept plan gives the comment to post when Rubato cannot post it", { tag: ["@plans.approve-by-comment"] }, async ({ page }) => {
  // The dev server is not a GitHub App, so it cannot comment as the person.
  await page.goto("/");
  await page.getByTestId("issue-row-914").click();
  await openSection(page, "plan");
  const why = page.getByTestId("issue-detail").getByTestId("accept-why");
  await expect(why).toContainText("cannot comment as you");
  await expect(why).toContainText(/Instead, comment Approved: plan [0-9a-f]{10} on issue\/914-voice on the issue yourself/);
  await expect(page.getByTestId("plan-approval")).toContainText("Accept plan above, or a team member comments");
});

test("two seams between the same parts keep their chips apart", { tag: ["@map.labels-apart"] }, async ({ page }) => {
  await page.goto("/");
  // companion-claude-code and companion-mcp both join rubato-companion and claude-code.
  await expect(page.getByTestId("seam-companion-mcp")).toBeVisible();
  // Labels are placed once the cards are measured: poll until the two chips sit apart.
  await expect
    .poll(async () => {
      const a = await page.getByTestId("seam-companion-claude-code").boundingBox();
      const b = await page.getByTestId("seam-companion-mcp").boundingBox();
      return Boolean(a && b) && (a!.x + a!.width <= b!.x || b!.x + b!.width <= a!.x || a!.y + a!.height <= b!.y || b!.y + b!.height <= a!.y);
    })
    .toBe(true);
});

test("the issue list is three lists, one at a time, each with its address", { tag: ["@issues.three-lists"] }, async ({ page }) => {
  await page.goto("/");
  const open = page.getByTestId("issues-view-open");
  const notPinned = page.getByTestId("issues-view-not-pinned");
  await expect(open).toHaveAttribute("aria-pressed", "true");
  await expect(notPinned).toHaveText(/^Not pinned \(\d+\)$/);
  await expect(page.getByTestId("issues-view-done")).toHaveText(/^Done \(\d+\)$/);
  await expect(page.getByTestId("issues-open")).toBeVisible();
  await expect(page.getByTestId("backlog")).toHaveCount(0);

  await notPinned.click();
  await expect(page).toHaveURL(/#\/issues\/not-pinned$/);
  await expect(page.getByTestId("backlog")).toBeVisible();
  await expect(page.getByTestId("issues-open")).toHaveCount(0);
  // Every row there offers its next step in sight.
  const row = page.locator('[data-testid^="backlog-row-"]').first();
  await expect(row.getByRole("button", { name: /^Pin .* to…$/ })).toBeVisible();

  // A tracked row keeps its other actions out of the way until it is pointed at or focused.
  await page.goto("/");
  const tracked = page.getByTestId("issue-912");
  const actions = tracked.locator(".row-actions");
  await page.mouse.move(0, 0);
  await expect(actions).toHaveCSS("opacity", "0");
  await tracked.hover();
  await expect(actions).toHaveCSS("opacity", "1");
  // An issue with no pin keeps Pin to… in sight: it is its next step.
  await page.mouse.move(0, 0);
  await expect(page.getByTestId("issue-915").locator(".row-actions")).toHaveCSS("opacity", "1");

  await page.getByTestId("issues-view-done").click();
  await expect(page).toHaveURL(/#\/issues\/done$/);
  await page.keyboard.press("Escape");
  await expect(page).toHaveURL(/#\/issues$/);
});

test("a flow says what it carries only on the seams of what is selected or pointed at", { tag: ["@map.flow-labels-on-demand"] }, async ({ page }) => {
  await page.goto("/");
  await expect(page.getByTestId("node-web")).toBeVisible();
  await page.getByRole("radio", { name: /^Data flow/ }).click();
  const all = page.locator(".flow-label");
  const said = page.locator(".flow-label:not(.quiet)");
  // Nothing selected: every flow is drawn, as dots, none with its words.
  await expect.poll(() => all.count()).toBeGreaterThan(10);
  await expect(said).toHaveCount(0);
  const total = await all.count();

  // Pointing at a seam's chip says that seam's flows; leaving takes the words away.
  await page.getByTestId("seam-web-server").hover();
  await expect.poll(() => said.count()).toBeGreaterThan(0);
  const pointed = await said.evaluateAll((els) => [...new Set(els.map((e) => (e.getAttribute("data-testid") ?? "").replace(/^flow-/, "").split("#")[0]))]);
  expect(pointed).toEqual(["web-server"]);
  await expect(said.first()).toBeVisible();
  await page.mouse.move(2, 400);
  await expect(said).toHaveCount(0);

  // A part selected: the flows of its seams, and of no other.
  await page.getByTestId("node-web").click();
  await expect.poll(() => said.count()).toBeGreaterThan(0);
  const seams = await said.evaluateAll((els) => [...new Set(els.map((e) => (e.getAttribute("data-testid") ?? "").replace(/^flow-/, "").split("#")[0]))]);
  for (const s of seams) {
    expect(s, s).toMatch(/^web-/);
  }
  const n = await said.count();
  expect(n).toBeLessThan(total);
  console.log(`flow labels: ${total} drawn, 0 said with nothing selected, ${n} with web selected`);

  // A plan's flows are few and are what its lens is for: always said.
  await page.goto("/#/issues/m0x6A/rubato/901");
  await expect(page.locator('.flow-label:not(.quiet)')).toHaveCount(2);
});

// UX review 2026-12-23 (docs/design/ux-review-2026-12-23.md).

/** Every pair of visible seam chips, and every chip against every part: what covers what. */
async function coveredChips(page: Page): Promise<{ chips: number; pairs: number; covered: string[] }> {
  return page.evaluate(() => {
    const box = (e: Element) => ({ id: e.getAttribute("data-testid") ?? "", r: e.getBoundingClientRect() });
    const chips = [...document.querySelectorAll(".seam-chip")].map(box);
    const parts = [...document.querySelectorAll('[data-testid^="node-"]')].map(box);
    const covered: string[] = [];
    let pairs = 0;
    chips.forEach((a, i) => {
      for (const b of [...chips.slice(i + 1), ...parts]) {
        pairs += 1;
        if (a.r.right > b.r.left + 1 && b.r.right > a.r.left + 1 && a.r.bottom > b.r.top + 1 && b.r.bottom > a.r.top + 1) {
          covered.push(`${a.id} and ${b.id}`);
        }
      }
    });
    return { chips: chips.length, pairs, covered };
  });
}

test("no chip covers another chip or a part, in any lens", { tag: ["@map.labels-apart"] }, async ({ page }) => {
  await page.setViewportSize({ width: 1600, height: 1000 });
  await page.goto("/");
  await expect(page.getByTestId("seam-companion-mcp")).toBeVisible();
  for (const lens of ["Structure", "Data flow", "Control flow"]) {
    await page.getByRole("radio", { name: lens }).click();
    await expect.poll(async () => (await coveredChips(page)).covered, { message: lens }).toEqual([]);
    const { chips, pairs } = await coveredChips(page);
    console.log(`${lens}: checked ${chips} chips in ${pairs} pairs`);
    expect(chips).toBeGreaterThan(10);
  }
});

test("must fail: a chip moved onto another is caught", { tag: ["@map.labels-apart", "@selftest"] }, async ({ page }) => {
  await page.goto("/");
  await expect(page.getByTestId("seam-companion-mcp")).toBeVisible();
  await page.evaluate(() => {
    const [a, b] = [...document.querySelectorAll<HTMLElement>(".seam-label")];
    a!.style.transform = b!.style.transform;
  });
  expect((await coveredChips(page)).covered.length).toBeGreaterThan(0);
});

test("a seam two plans touch has one mark, and the inspector says what it is", { tag: ["@map.one-warning-mark", "@findings.leads-to-it"] }, async ({ page }) => {
  await page.goto("/");
  const chip = page.getByTestId("seam-companion-server");
  await expect(chip.locator(".chip-warn")).toHaveText(/^\s*⚠ \d+$/, { timeout: 20_000 });
  await expect(chip.locator(".count")).toHaveCount(0);
  await chip.click();
  await expect(page.getByTestId("inspector-warnings")).toContainText("two open plans touch this seam: m0x6A/rubato#914, m0x6A/rubato#915");
  // The same thing among the findings leads to both issues and to the seam.
  await page.goto("/#/findings");
  const finding = page.getByTestId("findings").getByRole("listitem").filter({ hasText: "companion-server" }).first();
  await expect(finding.getByRole("button", { name: "Open #915" })).toBeVisible();
  await finding.getByRole("button", { name: "Show companion-server" }).click();
  await expect(page.getByTestId("inspector")).toContainText("companion-server");
  await page.goto("/#/findings");
  await finding.getByRole("button", { name: "Open #914" }).click();
  await expect(page.getByTestId("issue-detail")).toContainText("m0x6A/rubato#914");
});

test("the player says one step's flow, and the map stays inside the canvas under it", { tag: ["@map.play-journey"] }, async ({ page }) => {
  await page.setViewportSize({ width: 1600, height: 1000 });
  await page.goto("/");
  await expect(page.getByTestId("seam-web-server")).toBeVisible();
  await page.getByRole("radio", { name: "Scenarios" }).click();
  await expect(page.locator(".flow-label:not(.quiet)")).toHaveCount(1);
  await expect
    .poll(() =>
      page.evaluate(() => {
        const canvas = document.querySelector(".map-canvas")!.getBoundingClientRect();
        const parts = [...document.querySelectorAll('[data-testid^="node-"]')];
        return parts.length > 5 && parts.every((p) => p.getBoundingClientRect().bottom <= canvas.bottom && p.getBoundingClientRect().top >= canvas.top);
      }),
    )
    .toBe(true);
});

test("a list names an issue by its title, its key quiet under it", { tag: ["@issues.named-by-title"] }, async ({ page }) => {
  await page.goto("/");
  const row = page.getByTestId("issue-row-914");
  await expect(row.locator(".issue-link")).toHaveText(/^Voice: plans show where they fit/);
  await expect(row.locator(".issue-meta")).toContainText("m0x6A/rubato#914");
  await page.getByTestId("tab-plans").click();
  await expect(page.getByTestId("plan-row-914").locator(".issue-link")).toHaveText(/^Voice: plans show where they fit/);
  await page.getByTestId("plan-row-914").locator(".issue-link").click();
  await expect(page.getByTestId("issue-detail").getByRole("heading", { level: 2 })).toHaveText("Voice: plans show where they fit");
});

test("a lane says only what is needed to use it; its details say headless, billing and revoke", { tag: ["@companions.headless-badge"] }, async ({ page }) => {
  const at = new Date().toISOString();
  await routeOverview(page, (o) => ({
    ...o,
    companions: [
      { companion_id: "c-mine", hostname: "my-desk", user: "m0x6A", connected: true, created_at: at, last_seen: at },
      { companion_id: "c-bot", hostname: "ci-runner", user: "alice", connected: true, created_at: at, last_seen: at, client: "headless", claude_auth: "api_key" },
    ],
  }));
  await page.goto("/#/companions");
  const bot = page.getByTestId("lane-c-bot");
  await expect(bot).toContainText("ci-runner");
  await expect(bot).not.toContainText(/headless/i);
  await bot.getByRole("button", { name: "Details of ci-runner" }).click();
  await expect(bot).toContainText("Headless: an agent-only client owned by alice");
  await expect(bot).toContainText("billed through API key");
  await expect(bot.getByRole("button", { name: /revoke/i })).toHaveCount(0);
  // Yours: revoke is among the details, asked once, with the focus on the way out.
  const mine = page.getByTestId("lane-c-mine");
  await mine.getByRole("button", { name: "Details of my-desk" }).click();
  await mine.getByRole("button", { name: "Revoke my-desk" }).click();
  await expect(mine.getByRole("button", { name: "Keep it" })).toBeFocused();
  await page.unrouteAll({ behavior: "ignoreErrors" });
});
