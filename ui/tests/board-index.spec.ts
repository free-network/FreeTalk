import { test, expect, Page } from "@playwright/test";
import { panicsOf } from "./example-room";

// FreeTalk's board index (ui/src/board_index): categories the room pruned
// still show, and the admin view's Index panel lists what the index ignores.
//
// Two boards carry an example index (freetalk_index_core's fixture):
// - the example data's "Team Chat Room" (every build with example-data):
//   its index categories are all index-only ("General chat", "News", and
//   "Off-topic" under General chat, holding a room post);
// - the sample board (debug builds only, "Inject sample board"): the index
//   also overrides the room's own General and Announcements.

const PRUNED_POST = "An old thread in Off-topic";

function category(page: Page, name: string) {
  return page.getByTestId("category-list").locator('[data-testid^="category-item-"]', { hasText: name });
}

function post(page: Page, title: string) {
  return page.getByTestId("post-list").locator('[data-testid^="forum-post-item-"]', { hasText: title });
}

async function openFrontPage(page: Page) {
  await page.goto("/");
  await expect(page.getByTestId("forum-home")).toBeVisible({ timeout: 30_000 });
}

async function openBoard(page: Page, name: string): Promise<string> {
  await openFrontPage(page);
  const item = page.getByTestId("front-page-board-list").locator('[data-testid^="board-item-"]', { hasText: name });
  await expect(item).toHaveCount(1);
  const testid = (await item.getAttribute("data-testid"))!;
  await item.click();
  await expect(page.getByTestId("forum-posts-view")).toBeVisible();
  return testid.slice("board-item-".length);
}

async function expectIgnoredBackdatedRecord(page: Page, board: string, signer: RegExp) {
  await page.goto(`/#/board/${board}/admin`);
  const panel = page.getByTestId("index-panel");
  await expect(panel).toBeVisible();
  await expect(panel.getByTestId("index-panel-status")).toBeVisible();
  const ignored = panel.getByTestId("index-ignored-list").locator('[data-testid^="index-ignored-item-"]', {
    hasText: "Backdated spam",
  });
  await expect(ignored).toHaveCount(1);
  await expect(ignored).toContainText(signer);
  await expect(ignored.getByTestId("index-ignored-reason")).toContainText("Revoked");
  await expect(panel.getByTestId("index-pending-list").locator('[data-testid^="index-pending-item-"]')).toHaveCount(1);
  await expect(panel.getByTestId("index-group-list")).toContainText("Moderators");
  await expect(panel.getByTestId("index-grant-list")).toContainText("the whole board");
}

test.describe("Board index", () => {
  test.use({ viewport: { width: 1280, height: 900 } });

  test("an index-only category renders with its post, and the Index panel lists the ignored record", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await openBoard(page, "Team Chat Room");

    // The room's own categories are untouched.
    await expect(category(page, "Announcements")).toHaveCount(1);
    await expect(category(page, "Development")).toHaveCount(1);
    // Index-only categories: the edited one shows its latest name.
    await expect(category(page, "News (example)")).toHaveCount(1);
    await expect(category(page, "General chat")).toHaveCount(1);
    // (Its parent's row links it, so match the rows' names.)
    await expect(
      page.getByTestId("category-list").locator('[data-testid^="category-item-"] h3', { hasText: /^Off-topic$/ }),
      "a subcategory is not at the root",
    ).toHaveCount(0);
    await expect(post(page, PRUNED_POST), "filed under the index-only category").toHaveCount(0);

    await category(page, "General chat").click();
    await expect(category(page, "Off-topic")).toHaveCount(1);
    await category(page, "Off-topic").click();
    await expect(page.getByTestId("forum-breadcrumbs")).toContainText("General chat");
    await expect(page.getByTestId("forum-breadcrumbs")).toContainText("Off-topic");
    await expect(post(page, PRUNED_POST)).toHaveCount(1);

    await expectIgnoredBackdatedRecord(page, board, /key \w+/);
    expect(panics).toEqual([]);
  });

  test("the sample board's index overrides room categories and adds a pruned one", async ({ page }) => {
    const panics = panicsOf(page);
    await openFrontPage(page);
    const inject = page.getByTestId("inject-sample-board-button");
    // Release builds (the suite's default) have no sample board.
    test.skip((await inject.count()) === 0, "debug builds only");
    await inject.click();
    await expect(page.getByTestId("forum-posts-view")).toBeVisible();
    const board = /#\/board\/([^/]+)$/.exec(page.url())![1];

    // The index's versions win: the helper's rename and the admin's edit.
    await expect(category(page, "General chat")).toHaveCount(1);
    await expect(category(page, "News (example)")).toHaveCount(1);
    await expect(category(page, "General discussion"), "the room's version is replaced").toHaveCount(0);
    await expect(category(page, "Backdated spam"), "the backdated record is ignored").toHaveCount(0);

    await category(page, "General chat").click();
    await expect(category(page, "Help"), "the room's subcategory stays").toHaveCount(1);
    await category(page, "Off-topic").click();
    await expect(post(page, PRUNED_POST)).toHaveCount(1);

    await expectIgnoredBackdatedRecord(page, board, /Rita Revoked/);
    await expect(page.getByTestId("index-panel-status")).toContainText("never synced");
    expect(panics).toEqual([]);
  });
});
