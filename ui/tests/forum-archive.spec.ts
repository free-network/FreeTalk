import { test, expect, Page, Locator } from "@playwright/test";
import { panicsOf } from "./example-room";

// FreeTalk phase 6 (freetalk/archive-core, ui/src/archive,
// forum/archive_view.rs): before the board prunes a thread, the owner's or an
// archivist's client copies its signed messages into archive contracts (an
// index and numbered segments per category), and readers see them beside the
// board.
//
// Runs on the sample board (debug builds only: "Inject sample board"), whose
// local archives carry archive::example: Off-topic's 22 archived threads over
// three segments (two sealed) beside its one room post and Rita's kept
// thread, so its list pages; a purged archived thread; Rita's batch after the
// owner revoked her archivist grant, ignored; the Staff room's sealed
// segment; and the Vault's empty index.

function category(page: Page, name: string): Locator {
  return page
    .getByTestId("category-list")
    .locator('[data-testid^="category-item-"]', { has: page.locator("h3", { hasText: new RegExp(`^${name}$`) }) });
}

function thread(page: Page, title: string): Locator {
  return page.getByTestId("post-list").locator('[data-testid^="forum-post-item-"]', { hasText: title });
}

async function injectSampleBoard(page: Page): Promise<string> {
  await page.goto("/");
  await expect(page.getByTestId("forum-home")).toBeVisible({ timeout: 30_000 });
  const inject = page.getByTestId("inject-sample-board-button");
  test.skip((await inject.count()) === 0, "debug builds only");
  await inject.click();
  await expect(page.getByTestId("forum-posts-view")).toBeVisible();
  return /#\/board\/([^/]+)$/.exec(page.url())![1];
}

async function go(page: Page, hash: string) {
  await page.evaluate((h) => {
    location.hash = h;
  }, hash);
}

async function openOffTopic(page: Page, board: string) {
  await go(page, `#/board/${board}`);
  await expect(page.getByTestId("forum-posts-view")).toBeVisible();
  await category(page, "General chat").click();
  await category(page, "Off-topic").click();
  await expect(page.getByTestId("forum-category-header")).toContainText("Off-topic");
}

/// Every title of the category's list, page by page.
async function allTitles(page: Page): Promise<string[]> {
  const titles: string[] = [];
  for (let p = 1; p <= 5; p++) {
    if (p > 1) {
      const link = page.getByTestId(`forum-pager-page-${p}`);
      if ((await link.count()) === 0) break;
      await link.click();
      await expect(page.getByTestId(`forum-pager-page-${p}`)).toHaveAttribute("aria-current", "page");
    }
    titles.push(...(await page.getByTestId("forum-thread-title").allTextContents()));
  }
  return titles;
}

test.describe("Forum archive", () => {
  test("a category lists its archived threads beyond what the room holds", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await openOffTopic(page, board);
    await expect(page.getByTestId("archive-notice")).toHaveAttribute("data-state", "loaded");
    await expect(page.getByTestId("archive-notice")).toContainText("23 threads from the board's archive");
    // The room's one post and the archive's 23: two pages.
    await expect(page.getByTestId("forum-pager-page-2")).toBeVisible();
    const titles = await allTitles(page);
    expect(titles).toContain("Archived thread 01");
    expect(titles).toContain("Archived thread 22");
    expect(titles).toContain("Kept: archived by Rita");
    // The purged thread and Rita's batch after her revocation never show.
    expect(titles).not.toContain("Spam from the old days");
    expect(titles).not.toContain("Ignored: archived by Rita after her revocation");
    expect(titles.filter((t) => t.startsWith("Archived thread"))).toHaveLength(22);
    expect(panics).toEqual([]);
  });

  test("an archived thread opens from its permalink, by an author the room pruned", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await openOffTopic(page, board);
    await allTitles(page);
    const row = thread(page, "Archived thread 01");
    await expect(row.getByTestId("forum-thread-archived-badge")).toBeVisible();
    const id = (await row.getAttribute("data-testid"))!.replace("forum-post-item-", "");
    // The permalink, typed in.
    await go(page, `#/board/${board}/post/${id}`);
    await expect(page.getByTestId("forum-post-view")).toBeVisible();
    await expect(page.getByTestId("forum-thread-archived")).toBeVisible();
    await expect(page.getByTestId("forum-post-view")).toContainText("Zoe Former");
    await expect(page.getByTestId("forum-post-view")).toContainText("A reply from the archive.");
    // The Staff room (a private category room) reads its sealed archive.
    await go(page, `#/board/${board}`);
    await category(page, "Staff room").click();
    await expect(thread(page, "Old staff minutes")).toHaveCount(1);
    await expect(thread(page, "Old staff minutes").getByTestId("forum-thread-archived-badge")).toBeVisible();
    expect(panics).toEqual([]);
  });

  test("the admin view shows every archive, the revoked archivist and Archive now", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await go(page, `#/board/${board}/admin`);
    const section = page.getByTestId("archive-admin");
    await expect(section).toBeVisible();
    // Rita's grant is revoked; her later batch is ignored for it.
    await expect(
      section.getByTestId("archive-archivist-item").filter({ hasText: "Rita Revoked" }),
    ).toHaveAttribute("data-revoked", "true");
    await expect(section.locator('[data-testid="archive-ignored-item"][data-reason="Revoked"]').first()).toBeVisible();
    // Rollover: Off-topic's first two segments are sealed.
    const details = section.getByTestId("archive-slot-detail");
    await expect(details.filter({ hasText: "sealed, continues in segment 2" })).toHaveCount(1);
    await expect(details.filter({ hasText: "sealed, continues in segment 3" })).toHaveCount(1);
    await expect(details.filter({ hasText: "tombstoned" }).first()).toBeVisible();
    // The Staff room's segment is ciphertext, and the Vault's index empty.
    await expect(details.filter({ hasText: "sealed with the room's secret" })).toHaveCount(1);
    await expect(
      section.locator('[data-testid^="archive-slot-"]', { hasText: "Vault: index" }).getByTestId("archive-slot-detail"),
    ).toContainText("empty");
    // Archive now copies the room's threads into the local archives.
    await section.getByTestId("archive-now-button").click();
    await expect(section.getByTestId("archive-status")).toContainText(/Last run archived \d+ threads/);
    await expect(section.locator('[data-testid^="archive-slot-"]', { hasText: "General chat: segment 1" })).toBeVisible();
    expect(panics).toEqual([]);
  });
});
