import { expect, test } from "@playwright/test";

// Issue #373 on the dev server: two seeded pull requests carry workflow runs (fixtures/pulls.json,
// RUBATO_DEV_PULLS). #931's run `e2e` failed at job `playwright`, step `Run tests`; #932's run `ci`
// is on step 3 of 4 of job `test`. #915 is a seeded issue with a plan and no pull request.
const OVERVIEW = "/api/t/default/w/default/overview";

async function open(page: import("@playwright/test").Page) {
  await page.goto("/");
  // The listing and its checks arrive with poll ticks: wait until #931 reads red.
  await expect
    .poll(
      async () => {
        const pulls = ((await (await page.request.get(OVERVIEW)).json()).pulls ?? []).flatMap((r: { pulls?: { number: number; checks?: string }[] }) => r.pulls ?? []);
        return pulls.find((p: { number: number }) => p.number === 931)?.checks ?? null;
      },
      { timeout: 30_000 },
    )
    .toBe("red");
  await page.getByTestId("tab-status").click();
  await expect(page).toHaveURL(/#\/status$/);
  await expect(page.getByTestId("status-view")).toBeVisible();
}

test("a failed run is first and names its step; a running one says the step it is on", { tag: ["@status.failed-step-first", "@status.running-step"] }, async ({ page }) => {
  await open(page);
  const rows = page.getByTestId("status-rows").locator("> li");
  await expect(rows.first()).toHaveAttribute("data-mark", "failed");
  const failed = page.getByTestId("status-pull-931");
  await expect(failed).toContainText("failed");
  await expect(failed).toContainText("e2e failed at playwright › Run tests");
  // The entry counts what failed, and says so to a screen reader.
  await expect(page.getByTestId("tab-status")).toHaveAccessibleName(/Status \(1 failed\)/);
  const running = page.getByTestId("status-pull-932");
  await expect(running).toContainText("ci: test, step 3 of 4 cargo test");
  await expect(running).toContainText(/read \d+[sm] ago/);
  // Failed before running.
  const marks = await rows.evaluateAll((els) => els.map((e) => e.getAttribute("data-mark")));
  expect(marks.indexOf("failed")).toBeLessThan(marks.indexOf("running"));
});

test("issues with no pull request fold behind one line", { tag: ["@status.issue-without-pull"] }, async ({ page }) => {
  await open(page);
  const rest = page.getByTestId("status-without-pull");
  await expect(rest.locator("summary")).toContainText(/\d+ issues? with no pull request/);
  // Folded: the issue is not on screen until the line is opened.
  await expect(rest.getByTestId("status-row-915")).toBeHidden();
  await rest.locator("summary").click();
  await expect(rest.getByTestId("status-row-915")).toContainText("m0x6A/rubato#915");
  await expect(rest.getByTestId("status-row-915").locator(".badge")).toBeVisible();
});

test("without Actions read the rows name the checks and the view says why there are no steps", { tag: ["@status.steps-not-readable"] }, async ({ page }) => {
  // The stand-in may always read Actions; the server's fallback has its own test. Here the web
  // is given the answer the server sends when it may not.
  await page.route("**/pulls/m0x6A/rubato/931/runs", async (route) => {
    const real = await (await route.fetch()).json();
    await route.fulfill({ json: { ...real, source: "checks", runs: [{ name: "playwright", status: "completed", conclusion: "failure", url: "", attempt: 1 }] } });
  });
  await open(page);
  await expect(page.getByTestId("status-pull-931")).toContainText("playwright failed");
  await expect(page.getByTestId("status-pull-931")).not.toContainText("Run tests");
  await expect(page.getByTestId("status-no-steps")).toHaveCount(1);
  await expect(page.getByTestId("status-no-steps")).toHaveText("Steps are not readable: the GitHub App lacks Actions: read.");
});

test("a row opens its issue and its pull request, and both come back to Status", { tag: ["@status.opens-issue-and-pull"] }, async ({ page }) => {
  await open(page);
  await page.getByTestId("status-without-pull").locator("summary").click();
  await page.getByTestId("status-row-915").getByRole("button", { name: "m0x6A/rubato#915" }).click();
  await expect(page).toHaveURL(/#\/issues\/m0x6A\/rubato\/915\?from=status$/);
  await expect(page.getByTestId("issue-detail")).toContainText("m0x6A/rubato#915");
  await expect(page.getByTestId("tab-status")).toHaveClass(/active/);
  await page.getByRole("button", { name: "← status" }).click();
  await expect(page).toHaveURL(/#\/status$/);

  await page.getByTestId("status-pull-931").getByRole("button", { name: "PR #931" }).click();
  await expect(page).toHaveURL(/#\/pulls\/m0x6A\/rubato\/931\?from=status$/);
  await expect(page.getByTestId("pull-view")).toContainText("A change whose tests fail");
  await expect(page.getByTestId("tab-status")).toHaveClass(/active/);
  // Escape goes up, as everywhere: to Status, not to the repo.
  await page.keyboard.press("Escape");
  await expect(page).toHaveURL(/#\/status$/);
  await expect(page.getByTestId("status-view")).toBeVisible();
  // And Back walks the same way.
  await page.goBack();
  await expect(page.getByTestId("pull-view")).toBeVisible();
});

test("the five entries of the nav fit on one row in the narrow panel", { tag: ["@status.failed-step-first"] }, async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await open(page);
  // Nothing scrolls out of sight: the entries, the failed count and the size button all show.
  const nav = await page.locator("nav.tabs").evaluate((n) => ({ width: n.clientWidth, needs: n.scrollWidth }));
  expect(nav.needs, `the nav needs ${nav.needs}px of ${nav.width}px`).toBeLessThanOrEqual(nav.width);
  await expect(page.getByTestId("panel-size")).toBeInViewport();
});
