import { test, expect, Page, Locator } from "@playwright/test";
import { panicsOf } from "./example-room";

// FreeTalk phase 1c, the forum layout (ui/src/components/forum/layout.rs,
// category_admin.rs): breadcrumbs on every board route, a sticky header,
// compact rows, paging in the URL (a reply's permalink lands on its page),
// home-page groups and nesting from the board index, and the admin view's
// category editor.
//
// It runs on the "Forum Layout Board", an example board you own that only
// `?forum-layout=1` adds (example_data.rs): General and Announcements, which
// the example index renames to "General chat" and "News" and puts in the
// group "Community" (News first by order); an empty group "Archive"; Off-topic
// and Retro computing nested three deep under General chat; "Orphaned", whose
// parent never existed, at the top level; and "Long threads", 26 threads, one
// of them with 25 replies (plus a nested answer to reply 22).

const QUERY = "/?forum-layout=1";
const BOARD = "Forum Layout Board";
const LONG_THREAD = "A thread with many replies";

async function openBoard(page: Page): Promise<string> {
  await page.goto(QUERY);
  await expect(page.getByTestId("forum-home")).toBeVisible({ timeout: 30_000 });
  const item = page.getByTestId("front-page-board-list").locator('[data-testid^="board-item-"]', { hasText: BOARD });
  await expect(item).toHaveCount(1);
  const testid = (await item.getAttribute("data-testid"))!;
  await item.click();
  await expect(page.getByTestId("forum-posts-view")).toBeVisible();
  return testid.slice("board-item-".length);
}

async function go(page: Page, hash: string) {
  await page.evaluate((h) => {
    location.hash = h;
  }, hash);
}

function category(page: Page, name: string): Locator {
  return page.getByTestId("category-list").locator('[data-testid^="category-item-"]', { hasText: name });
}

function threads(page: Page): Locator {
  return page.getByTestId("post-list").locator('[data-testid^="forum-post-item-"]');
}

function crumbs(page: Page): Locator {
  return page.getByTestId("forum-breadcrumbs");
}

async function openLongThreads(page: Page) {
  await category(page, "Long threads").click();
  await expect(page.getByTestId("forum-category-header")).toContainText("Long threads");
}

test.describe("Forum layout: groups, nesting, rows, paging, breadcrumbs", () => {
  test("home-page groups, order, an empty group, the ungrouped and the orphan", async ({ page }) => {
    const panics = panicsOf(page);
    await openBoard(page);
    const list = page.getByTestId("category-list");
    const titles = list.getByTestId("category-group-title");
    await expect(titles).toHaveText(["Community", "Archive", "Other categories"]);
    // Ordered inside Community: News (order 1), then General chat (order 2).
    const community = list.locator("section").filter({ has: page.getByText("Community", { exact: true }) });
    await expect(community.locator('[data-testid^="category-item-"] h3')).toHaveText(["News", "General chat"]);
    // An empty group still shows, and says so.
    const archive = list.locator("section").filter({ has: page.getByText("Archive", { exact: true }) });
    await expect(archive.getByTestId("category-group-empty")).toBeVisible();
    // In no group: the room's Long threads and the orphaned category.
    const other = list.locator("section").filter({ has: page.getByText("Other categories", { exact: true }) });
    await expect(other.locator('[data-testid^="category-item-"]', { hasText: "Long threads" })).toHaveCount(1);
    await expect(other.locator('[data-testid^="category-item-"]', { hasText: "Orphaned" })).toHaveCount(1);
    // A subcategory is not at the top level, but is linked in its parent's row.
    await expect(list.locator('[data-testid^="category-item-"] h3', { hasText: /^Off-topic$/ })).toHaveCount(0);
    await expect(category(page, "General chat").getByTestId("category-subcategories")).toContainText("Off-topic");
    // Inline descriptions and counts.
    await expect(category(page, "Long threads").getByTestId("category-description")).toHaveText(
      "More threads than fit on one page",
    );
    expect(panics).toEqual([]);
  });

  test("nested three deep, with breadcrumbs on every board route", async ({ page }) => {
    const panics = panicsOf(page);
    const id = await openBoard(page);
    await expect(crumbs(page).getByTestId("forum-breadcrumb-board")).toHaveText(`🏠 ${BOARD}`);
    await category(page, "General chat").click();
    await category(page, "Off-topic").click();
    await category(page, "Retro computing").click();
    await expect(crumbs(page)).toContainText("General chat");
    await expect(crumbs(page)).toContainText("Off-topic");
    await expect(crumbs(page)).toContainText("Retro computing");
    // The middle crumb is a link back up.
    await crumbs(page).getByRole("link", { name: /Off-topic/ }).click();
    await expect(page.getByTestId("forum-category-header")).toContainText("Off-topic");
    await crumbs(page).getByTestId("forum-breadcrumb-board").click();
    await expect(page).toHaveURL(new RegExp(`#/board/${id}$`));

    // A thread: board › category › thread.
    await openLongThreads(page);
    await threads(page).filter({ hasText: LONG_THREAD }).click();
    await expect(page.getByTestId("forum-post-view")).toBeVisible();
    await expect(crumbs(page)).toContainText("Long threads");
    await expect(crumbs(page)).toContainText(LONG_THREAD);

    // The board's other routes.
    for (const [route, label] of [
      ["members", "Members"],
      ["admin", "Administration"],
      ["search", "Search"],
      ["events", "Latest events"],
    ]) {
      await go(page, `#/board/${id}/${route}`);
      await expect(page.getByTestId("forum-page-header"), route).toBeVisible();
      await expect(crumbs(page), route).toContainText(BOARD);
      await expect(crumbs(page), route).toContainText(label);
    }
    expect(panics).toEqual([]);
  });

  test("a long list pages in the URL, and a reload keeps the page", async ({ page }) => {
    const panics = panicsOf(page);
    const id = await openBoard(page);
    await openLongThreads(page);
    await expect(threads(page)).toHaveCount(20);
    // Newest first: the long thread, then Thread 25 …
    await expect(threads(page).first()).toContainText(LONG_THREAD);
    await expect(threads(page).first().getByTestId("forum-thread-replies")).toHaveText(/26 replies/);
    await page.getByTestId("forum-pager-next").click();
    await expect(page).toHaveURL(new RegExp(`#/board/${id}/category/[^/]+/page/2$`));
    await expect(threads(page)).toHaveCount(6);
    await expect(threads(page).last()).toContainText("Thread 01");
    await expect(page.getByTestId("forum-pager-page-2")).toHaveAttribute("aria-current", "page");
    await page.reload();
    await expect(threads(page)).toHaveCount(6, { timeout: 30_000 });
    await page.getByTestId("forum-pager-prev").click();
    await expect(threads(page)).toHaveCount(20);
    expect(panics).toEqual([]);
  });

  test("replies page, and a permalink to a reply on page 2 opens page 2", async ({ page }) => {
    const panics = panicsOf(page);
    const id = await openBoard(page);
    await openLongThreads(page);
    await threads(page).filter({ hasText: LONG_THREAD }).click();
    const view = page.getByTestId("forum-post-view");
    const reply = (text: string) => view.locator('[data-testid^="forum-reply-item-"]', { hasText: text });
    await expect(reply("Reply 01")).toHaveCount(1);
    await expect(reply("Reply 22")).toHaveCount(0);
    await page.getByTestId("forum-reply-pager-next").click();
    await expect(page).toHaveURL(/\/post\/[^/]+\/page\/2$/);
    await expect(reply("Reply 21").first()).toBeVisible();
    // The nested answer stays with reply 22, on its page (inside its item).
    await expect(reply("A nested answer to reply 22").last()).toBeVisible();
    const testid = (await reply("A nested answer to reply 22").last().getAttribute("data-testid"))!;
    const nested = testid.slice("forum-reply-item-".length);
    const url = page.url();
    const post = /\/post\/([^/]+)\/page\/2$/.exec(url)![1];

    // From page 1, the nested reply's permalink lands on page 2, highlighted.
    await go(page, `#/board/${id}/post/${post}`);
    await expect(reply("Reply 01")).toHaveCount(1);
    await go(page, `#/board/${id}/post/${post}/reply/${nested}`);
    await expect(view.locator('[data-permalink-target="true"]')).toContainText("A nested answer to reply 22");
    await expect(page.getByTestId("forum-reply-pager-page-2")).toHaveAttribute("aria-current", "page");
    await expect(reply("Reply 01")).toHaveCount(0);
    await expect(crumbs(page)).toContainText("page 2 of 2");
    expect(panics).toEqual([]);
  });

  test("the header stays while a long list scrolls", async ({ page }) => {
    const panics = panicsOf(page);
    await openBoard(page);
    await openLongThreads(page);
    const header = page.getByTestId("forum-sticky-header");
    const scroller = page.getByTestId("forum-posts-view");
    const before = (await header.boundingBox())!;
    await scroller.evaluate((el) => el.scrollTo(0, el.scrollHeight));
    await expect.poll(() => scroller.evaluate((el) => el.scrollTop)).toBeGreaterThan(200);
    await expect(header).toBeInViewport();
    const after = (await header.boundingBox())!;
    expect(Math.abs(after.y - before.y)).toBeLessThan(2);
    await expect(header.getByTestId("forum-category-header")).toContainText("Long threads");
    expect(panics).toEqual([]);
  });

  test("the admin view's editor orders categories and adds a group", async ({ page }) => {
    const panics = panicsOf(page);
    const id = await openBoard(page);
    await go(page, `#/board/${id}/admin`);
    const editor = page.getByTestId("category-layout-editor");
    await expect(editor).toBeVisible();
    const row = editor
      .locator('[data-testid^="category-layout-row-"]')
      .filter({ has: page.getByTestId("category-layout-name").filter({ hasText: /^Long threads$/ }) });
    await row.getByTestId("category-layout-order").fill("-5");
    await row.getByTestId("category-layout-save").click();
    await editor.getByTestId("group-new-name").fill("Help desk");
    await editor.getByTestId("group-new-order").fill("3");
    await editor.getByTestId("group-new-create").click();
    await expect(editor.locator('[data-testid^="group-editor-row-"]')).toHaveCount(3);

    await go(page, `#/board/${id}`);
    const list = page.getByTestId("category-list");
    await expect(list.getByTestId("category-group-title")).toHaveText([
      "Community",
      "Archive",
      "Help desk",
      "Other categories",
    ]);
    const other = list.locator("section").filter({ has: page.getByText("Other categories", { exact: true }) });
    await expect(other.locator('[data-testid^="category-item-"] h3').first()).toHaveText("Long threads");

    // Moving it under News puts it in News' row, out of the top level.
    await go(page, `#/board/${id}/admin`);
    await row.getByTestId("category-layout-parent").selectOption({ label: "News" });
    await row.getByTestId("category-layout-save").click();
    await go(page, `#/board/${id}`);
    await expect(category(page, "News").getByTestId("category-subcategories")).toContainText("Long threads");
    expect(panics).toEqual([]);
  });

  test("a draft survives a reload", async ({ page }) => {
    const panics = panicsOf(page);
    await openBoard(page);
    await openLongThreads(page);
    await page.getByTestId("compose-post-button").click();
    await page.getByTestId("compose-title-input").fill("Layout draft");
    await page.getByTestId("compose-text-input").fill("Kept across a reload");
    await expect(page.getByTestId("compose-draft-status")).toBeVisible();
    await page.getByTestId("compose-cancel-button").click();
    await page.reload();
    await expect(page.getByTestId("forum-posts-view")).toBeVisible({ timeout: 30_000 });
    await go(page, "#/drafts");
    const mine = page.locator('[data-testid^="draft-item-"]', { hasText: "Layout draft" });
    await expect(mine).toHaveCount(1);
    await expect(mine).toContainText("Kept across a reload");
    expect(panics).toEqual([]);
  });
});
