import { execFileSync } from "node:child_process";
import { expect, test } from "@playwright/test";

// Issue #82 on the dev server: the seeded pull request #917 (RUBATO_DEV_PULLS) from issue/917-pull
// into e2e/pull-base lists on the Repos tab, opens its view, and merges into the bare repository
// as the dev user. Its base is a branch of its own, so main (where the map is read) never moves.
const repo = process.env["RUBATO_E2E_REPO"] ?? "";
const head = (branch: string) => execFileSync("git", ["-C", repo, "rev-parse", branch], { encoding: "utf8" }).trim();

test("a pull request lists on the Repos tab, opens, and merges into the repository", { tag: ["@pulls.listed-per-repo", "@pulls.view", "@pulls.merge-as-yourself", "@pulls.merge-refused-says-why"] }, async ({ page }) => {
  const before = head("e2e/pull-base");
  const pullHead = head("issue/917-pull");
  await page.goto("/");
  // The listing arrives with a poll tick.
  await expect.poll(async () => JSON.stringify((await (await page.request.get("/api/t/default/w/default/overview")).json()).pulls ?? []), { timeout: 20_000 }).toContain('"number":917');
  await page.getByTestId("tab-repos").click();
  const work = page.getByTestId("repo-work-m0x6A/rubato");
  await page.getByTestId("repo-open-m0x6A/rubato").click();
  await expect(work).toContainText("open pull request");
  await work.getByTestId("pull-row-917").getByRole("button").click();
  // A pull request has a view and an address of its own; its way back is its repo.
  await expect(page).toHaveURL(/#\/pulls\/m0x6A\/rubato\/917$/);
  await expect(page.getByRole("button", { name: "← m0x6A/rubato" })).toBeVisible();
  const view = page.getByTestId("pull-view");
  await expect(view).toContainText("A change to merge from Rubato");
  await expect(view.getByTestId("pull-files")).toContainText("1 file");
  await expect(view).toContainText("no checks");
  const merge = view.getByRole("button", { name: "Merge" });
  await expect(merge).toBeEnabled();
  await view.getByRole("combobox").selectOption("merge");
  await merge.click();
  await expect(view.getByTestId("merge-result")).toHaveText("Merged by m0x6A.");
  // A merge commit on the base, with the pull request's head as its second parent.
  const after = head("e2e/pull-base");
  expect(after).not.toBe(before);
  expect(execFileSync("git", ["-C", repo, "rev-parse", `${after}^2`], { encoding: "utf8" }).trim()).toBe(pullHead);
  expect(head("main")).not.toBe(after);
  // The view reads again and says it merged; Merge is off.
  await expect(view).toContainText("merged");
  await expect(view.getByTestId("merge-why-not")).toHaveText("It is not open.");
});

// Issue #382: an issue's pull request reads on a page of its own, its description as Markdown.
// No seeded issue has a pull request, so #915 is given the seeded #917 here, with a description.
test("an issue's pull request opens as a page, its description rendered; Back returns to the issue", { tag: ["@pulls.page-from-issue", "@issues.parts"] }, async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const BODY = "## What changed\n\n- the **approval** crosses the seam\n- one new table\n\n| File | Why |\n| --- | --- |\n| app.rs | the route |\n\n<img src=\"https://example.invalid/x.png\"><b>not markup</b>";
  await page.route("**/api/t/default/w/default/overview", async (route) => {
    const res = await route.fetch();
    const o = await res.json();
    for (const issue of o.issues ?? []) {
      if (issue.issue.number === 915) {
        issue.pull_request = { repo: "m0x6A/rubato", number: 917, branch: "issue/917-pull", open: true, draft: false, head_sha: "h", checks: "none", url: "https://github.com/m0x6A/rubato/pull/917", updated_at: new Date().toISOString() };
      }
    }
    await route.fulfill({ response: res, json: o });
  });
  await page.route("**/pulls/m0x6A/rubato/917", async (route) => {
    const res = await route.fetch();
    await route.fulfill({ response: res, json: { ...(await res.json()), body: BODY } });
  });
  await page.goto("/#/issues/m0x6A/rubato/915");
  await page.getByTestId("issue-detail").getByTestId("open-pull-view").click();
  await expect(page).toHaveURL(/#\/issues\/m0x6A\/rubato\/915\/pr$/);
  await expect(page.locator("main.page[data-view=\"issue\"]")).toBeVisible();
  await expect(page.locator("section.map")).toBeHidden();
  await expect(page.locator("aside.panel")).toHaveCount(0);
  const view = page.getByTestId("pull-view");
  const body = view.getByTestId("pull-body");
  await expect(body.getByRole("heading", { name: "What changed" })).toBeVisible({ timeout: 30_000 });
  await expect(body.getByRole("listitem")).toHaveCount(2);
  await expect(body.getByRole("table")).toContainText("the route");
  // Untrusted text (ADR 0079): no image is asked for, its HTML is text.
  await expect(body.locator("img, b")).toHaveCount(0);
  await expect(body).toContainText("<b>not markup</b>");
  const width = (await view.boundingBox())!.width;
  expect(width, `the pull request is ${width}px wide`).toBeGreaterThan(900);
  // Back is one step: the issue, beside the map.
  await page.goBack();
  await expect(page).toHaveURL(/#\/issues\/m0x6A\/rubato\/915$/);
  await expect(page.getByTestId("issue-detail")).toBeVisible();
  await expect(page.locator("section.map")).toBeVisible();
  // And the page's own way back, and Escape, lead there too.
  await page.goForward();
  await page.getByRole("button", { name: "← m0x6A/rubato#915" }).click();
  await expect(page).toHaveURL(/#\/issues\/m0x6A\/rubato\/915$/);
  // An overview still on its way when the test ends is not a failure.
  await page.unrouteAll({ behavior: "ignoreErrors" });
});
