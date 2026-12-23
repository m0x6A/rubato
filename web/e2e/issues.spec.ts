import { expect, test } from "@playwright/test";

// Issue #384: an issue is read where it is triaged. #912 is a seeded issue (fixtures/issues.json)
// pinned by its Map: line, whose description is Markdown.
const ISSUE_912 = "#/issues/m0x6A/rubato/912";

test("an issue's description is read from GitHub when its part is opened, and shows rendered", { tag: ["@issues.read-description", "@issues.parts"] }, async ({ page }) => {
  const reads: string[] = [];
  page.on("request", (r) => {
    if (/\/issues\/m0x6A\/rubato\/912$/.test(new URL(r.url()).pathname)) {
      reads.push(r.method());
    }
  });
  await page.goto(`/${ISSUE_912}`);
  const detail = page.getByTestId("issue-detail");
  await expect(detail.locator('[data-section="overview"]')).toBeVisible();
  // Opening the issue reads nothing from GitHub; choosing the part does, once.
  expect(reads).toEqual([]);

  await detail.getByTestId("section-description").click();
  await expect(page).toHaveURL(/#\/issues\/m0x6A\/rubato\/912\/description$/);
  const body = detail.getByTestId("issue-body");
  await expect(body.locator("h2")).toHaveText("Summary");
  await expect(body).toContainText("Hooks wait behind a slow launch.");
  await expect(detail.getByTestId("issue-github-state")).toHaveText("open");
  await expect(detail.getByTestId("issue-description")).toContainText("m0x6A");
  await expect(detail.getByRole("link", { name: /comments on GitHub/ })).toHaveAttribute("href", "https://github.com/m0x6A/rubato/issues/912");
  expect(reads).toEqual(["GET"]);

  // A link opens the part directly, and the address survives a reload.
  await page.reload();
  await expect(detail.getByTestId("section-description")).toHaveAttribute("aria-current", "page");
  await expect(body.locator("h2")).toHaveText("Summary");
});

// #920–#923 are seeded for these tests alone: closing them changes no other test's issue.
const issue = (n: number) => `#/issues/m0x6A/rubato/${n}`;

test("an issue is closed and reopened from its menu, and the lists follow", { tag: ["@issues.close-as-yourself", "@issues.reopen"] }, async ({ page }) => {
  await page.goto(`/${issue(920)}`);
  const detail = page.getByTestId("issue-detail");
  await expect(detail.getByTestId("closed-badge")).toHaveCount(0);

  await detail.getByTestId("issue-actions-menu").click();
  await expect(detail.getByTestId("issue-reopen")).toHaveCount(0);
  await detail.getByTestId("issue-close").click();
  // Said at once, from GitHub's answer.
  await expect(detail.getByTestId("issue-actions-result")).toContainText("m0x6A/rubato#920: closed on GitHub.");
  // And the overview follows when GitHub is read: closed, finished, out of the Open list.
  await expect(detail.getByTestId("closed-badge")).toBeVisible({ timeout: 30_000 });
  await expect(detail.getByTestId("finished-note")).toContainText("Closed on GitHub.");
  await detail.getByRole("button", { name: "← all issues" }).click();
  await expect(page.getByTestId("issue-row-920")).toHaveCount(0);
  await page.getByTestId("issues-view-done").click();
  await expect(page.getByTestId("issue-row-920")).toBeVisible();

  // Reopen, from the finished issue: it is open again and back in the list.
  await page.getByTestId("issue-row-920").getByRole("button", { name: "m0x6A/rubato#920" }).click();
  await detail.getByTestId("issue-actions-menu").click();
  await expect(detail.getByTestId("issue-close")).toHaveCount(0);
  await detail.getByTestId("issue-reopen").click();
  await expect(detail.getByTestId("issue-actions-result")).toContainText("reopened on GitHub");
  await expect(detail.getByTestId("closed-badge")).toHaveCount(0, { timeout: 30_000 });
  await page.goto("/#/issues");
  await expect(page.getByTestId("issue-row-920")).toBeVisible();
});

test("Remove asks first, then closes the issue as not planned and takes it out of the lists", { tag: ["@issues.remove-is-close-not-planned"] }, async ({ page }) => {
  await page.goto("/#/issues");
  await expect(page.getByTestId("issue-row-921")).toContainText("web");
  await page.goto(`/${issue(921)}`);
  const detail = page.getByTestId("issue-detail");
  await detail.getByTestId("issue-actions-menu").click();
  await detail.getByTestId("issue-remove").click();
  const ask = detail.getByTestId("issue-remove-confirm");
  await expect(ask).toContainText("closed on GitHub as not planned");
  // The way out has focus, and takes it: nothing was sent.
  await expect(ask.getByRole("button", { name: "Keep it" })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(ask).toHaveCount(0);
  await expect(detail).toBeVisible();

  await detail.getByTestId("issue-actions-menu").click();
  await detail.getByTestId("issue-remove").click();
  const answered = page.waitForResponse((r) => r.request().method() === "PATCH" && /\/issues\/m0x6A\/rubato\/921$/.test(new URL(r.url()).pathname));
  await ask.getByRole("button", { name: "Remove #921" }).click();
  // GitHub's side, as it answered: closed as not planned, not deleted; and no pin is left.
  const left = (await (await answered).json()) as { detail: { state: string; state_reason?: string; pinned: boolean }; still_pinned: boolean };
  expect([left.detail.state, left.detail.state_reason, left.detail.pinned, left.still_pinned]).toEqual(["closed", "not_planned", false, false]);
  // Back at the list, told what happened; the issue is in neither Open nor Not pinned.
  await expect(page).toHaveURL(/#\/issues$/);
  await expect(page.locator(".banner.notice")).toContainText("m0x6A/rubato#921 removed: closed as not planned on GitHub, unpinned here.");
  await expect(page.getByTestId("issue-row-921")).toHaveCount(0);
  await page.getByTestId("issues-view-not-pinned").click();
  await expect(page.getByTestId("backlog")).toBeVisible();
  await expect(page.getByTestId("backlog-row-921")).toHaveCount(0, { timeout: 30_000 });
});

test("a not-pinned issue is closed from its row", { tag: ["@issues.close-from-not-pinned"] }, async ({ page }) => {
  await page.goto("/#/issues/not-pinned");
  const row = page.getByTestId("backlog-row-922");
  await expect(row).toContainText("Manage: a not-pinned issue to close");
  await row.getByTestId("issue-actions-menu").click();
  await row.getByTestId("issue-close-not-planned").click();
  await expect(page.locator(".banner.notice")).toContainText("m0x6A/rubato#922 closed on GitHub as not planned.");
  await expect(row).toHaveCount(0);
  // Still gone once GitHub has been listed again.
  await page.reload();
  await expect(page.getByTestId("backlog")).toBeVisible();
  await expect(page.getByTestId("backlog-row-922")).toHaveCount(0, { timeout: 30_000 });
});

test("a refused change says why where the person acted, and changes nothing", { tag: ["@issues.change-refused-says-why"] }, async ({ page }) => {
  // GitHub's refusal, as the server passes it on.
  await page.route(/\/issues\/m0x6A\/rubato\/923$/, async (route) => {
    if (route.request().method() === "PATCH") {
      await route.fulfill({ status: 409, contentType: "application/json", body: JSON.stringify({ reason: "no_permission" }) });
    } else {
      await route.fallback();
    }
  });
  await page.goto(`/${issue(923)}`);
  const detail = page.getByTestId("issue-detail");
  await detail.getByTestId("issue-actions-menu").click();
  await detail.getByTestId("issue-close").click();
  await expect(detail.getByTestId("issue-actions-result")).toContainText("m0x6A/rubato#923 was not changed: Your access to this repo does not cover that.");
  await expect(detail.getByTestId("closed-badge")).toHaveCount(0);
  await page.unrouteAll({ behavior: "ignoreErrors" });
});

test("an issue's title, description and labels are edited from its description", { tag: ["@issues.edit"] }, async ({ page }) => {
  await page.goto(`/${issue(924)}/description`);
  const detail = page.getByTestId("issue-detail");
  await expect(detail.getByTestId("issue-body")).toContainText("Edited from Rubato");
  await detail.getByTestId("issue-edit-open").click();
  const form = detail.getByTestId("issue-edit");
  // Nothing changed yet: nothing to save. Cancel leaves the issue as it was.
  await expect(form.getByTestId("issue-edit-save")).toBeDisabled();
  await form.getByLabel("Title").fill("Manage: an issue, edited");
  await form.getByRole("button", { name: "Cancel" }).click();
  await expect(detail.getByTestId("issue-body")).toContainText("Edited from Rubato");

  await detail.getByTestId("issue-edit-open").click();
  await form.getByLabel("Title").fill("Manage: an issue, edited");
  await form.getByLabel(/^Description/).fill("## Now\n\nWith a heading.\n\nMap: node web\n");
  await form.getByLabel("bug", { exact: true }).check();
  const sent = page.waitForRequest((r) => r.method() === "PATCH");
  await form.getByTestId("issue-edit-save").click();
  // Only what changed was sent, with the updated_at the person saw.
  const body = (await sent).postDataJSON() as Record<string, unknown>;
  expect(Object.keys(body).sort()).toEqual(["base_updated_at", "body", "labels", "leave_rubato", "title"]);
  await expect(page.locator(".banner.notice")).toContainText("m0x6A/rubato#924 saved on GitHub.");
  await expect(form).toHaveCount(0);
  await expect(detail.getByTestId("issue-body").locator("h2")).toHaveText("Now");
  await expect(detail.getByTestId("issue-labels")).toContainText("bug");
  // The header's title follows when GitHub is next read.
  await expect(detail.locator(".issue-head h2")).toHaveText("Manage: an issue, edited", { timeout: 30_000 });
});

test("a comment is posted as yourself, once per press", { tag: ["@issues.comment-once"] }, async ({ page }) => {
  await page.goto(`/${issue(924)}/description`);
  const detail = page.getByTestId("issue-detail");
  const box = detail.getByTestId("issue-comment");
  await box.locator("summary").click();
  await box.getByLabel("Comment on m0x6A/rubato#924").fill("Checked from Rubato.");
  const posts: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "POST" && r.url().endsWith("/issues/m0x6A/rubato/924/comments")) {
      posts.push((r.postDataJSON() as { request_id: string }).request_id);
    }
  });
  await box.getByTestId("issue-comment-send").click();
  await expect(box.getByTestId("issue-comment-said")).toContainText("Posted on GitHub.");
  // The same press sent again, as a retry would: answered from the record, nothing posted twice.
  const again = await page.request.post("/api/t/default/w/default/issues/m0x6A/rubato/924/comments", { data: { request_id: posts[0], body: "Checked from Rubato." } });
  expect(again.status()).toBe(200);
  expect(((await again.json()) as { state: string }).state).toBe("posted");
  expect(posts).toHaveLength(1);
});
