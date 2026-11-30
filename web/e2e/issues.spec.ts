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
