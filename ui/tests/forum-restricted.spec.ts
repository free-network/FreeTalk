import { test, expect, Page, Locator } from "@playwright/test";
import { panicsOf } from "./example-room";

// FreeTalk phase 5 (ui/src/category_rooms, forum/{restricted_admin,repost}.rs):
// restricted categories are their own private River rooms. The owner's
// client creates each with a key derived from the board owner's, and a sync
// job follows the board index's access and moderator groups.
//
// Most of it runs on the sample board (debug builds only: "Inject sample
// board"), whose local index and rooms carry category_rooms::example: you
// own it, so you hold the Staff room's and the Vault's rooms. The example
// data's "Team Chat Room", where you are a member, has a restricted
// category you are not in.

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

async function openCategory(page: Page, board: string, name: string) {
  await go(page, `#/board/${board}`);
  await expect(page.getByTestId("forum-posts-view")).toBeVisible();
  await category(page, name).click();
  await expect(page.getByTestId("forum-category-header")).toContainText(name);
}

async function admin(page: Page, board: string): Promise<Locator> {
  await go(page, `#/board/${board}/admin`);
  await expect(page.getByTestId("admin-view")).toBeVisible();
  const section = page.getByTestId("restricted-categories");
  await expect(section).toBeVisible();
  return section;
}

function restricted(section: Locator, name: string): Locator {
  return section.locator('[data-testid^="restricted-item-"]', {
    has: section.page().getByTestId("restricted-name").filter({ hasText: name }),
  });
}

test.describe("Forum restricted categories", () => {
  test("the owner reads a restricted category from its own room", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    // Only the board shows in the board list, not its category rooms.
    await expect(category(page, "Staff room").getByTestId("category-restricted-badge")).toHaveAttribute(
      "data-state",
      "readable",
    );
    await expect(category(page, "Vault").getByTestId("category-restricted-badge")).toBeVisible();
    await openCategory(page, board, "Staff room");
    await expect(page.getByTestId("restricted-notice")).toHaveAttribute("data-state", "readable");
    await expect(thread(page, "Staff meeting notes")).toHaveCount(1);
    await expect(thread(page, "Moderation rota")).toHaveCount(1);
    // Alice's repost of Carol's post: marked, credited, not Carol's signature.
    const moved = thread(page, "Draft budget for the meetup");
    await expect(moved.getByTestId("forum-thread-repost-badge")).toBeVisible();
    await moved.click();
    const credit = page.getByTestId("forum-repost-credit").first();
    await expect(credit).toContainText("originally posted by Carol Writer");
    await expect(credit).toContainText("signed by Alice Admin, not by Carol Writer");
    // The original is hidden in General chat.
    await openCategory(page, board, "General chat");
    await expect(thread(page, "Draft budget for the meetup")).toHaveCount(0);
    // A thread from the category's room, with Bob's reply.
    await openCategory(page, board, "Staff room");
    await thread(page, "Staff meeting notes").click();
    await expect(page.getByTestId("forum-reply-list")).toContainText("Noted. I'll take the weekend shift.");
    // The empty one.
    await openCategory(page, board, "Vault");
    await expect(page.getByTestId("restricted-notice")).toBeVisible();
    await expect(page.getByTestId("post-list")).toHaveCount(0);
    expect(panics).toEqual([]);
  });

  test("posting and replying in a restricted category stays in its room", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await openCategory(page, board, "Staff room");
    await page.getByTestId("compose-post-button").click();
    await page.getByTestId("compose-title-input").fill("Restricted thread (e2e)");
    await page.getByTestId("compose-text-input").fill("Posted by forum-restricted.spec.ts.");
    await page.getByTestId("compose-send-button").click();
    await expect(page.getByTestId("compose-modal")).toHaveCount(0);
    await expect(thread(page, "Restricted thread (e2e)")).toHaveCount(1);
    await thread(page, "Restricted thread (e2e)").click();
    const view = page.getByTestId("forum-post-view");
    await view.getByTestId("forum-compose-reply-button").click();
    await page.getByTestId("compose-text-input").fill("A reply in the restricted room (e2e)");
    await page.getByTestId("compose-send-button").click();
    await expect(page.getByTestId("forum-reply-list")).toContainText("A reply in the restricted room (e2e)");
    // Not in the board's own room: River's history of the board lacks it.
    await go(page, `#/board/${board}/events`);
    await expect(page.getByText("Posted by forum-restricted.spec.ts.")).toHaveCount(0);
    expect(panics).toEqual([]);
  });

  test("the admin view shows the groups, the pending sync and runs it", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    const section = await admin(page, board);
    const staff = restricted(section, "Staff room");
    await expect(staff.getByTestId("restricted-access-item")).toHaveCount(2);
    await expect(staff.getByTestId("restricted-access")).toContainText("Bob Builder");
    await expect(staff.getByTestId("restricted-access")).toContainText("Carol Writer");
    await expect(staff.getByTestId("restricted-moderators")).toContainText("Bob Builder");
    // Dave was removed from access: the room still holds him.
    await expect(staff.getByTestId("restricted-sync-pending-item")).toHaveText([
      "Remove Dave Newcomer (removed from access, waiting for sync)",
    ]);
    await expect(staff.getByTestId("restricted-sync-last-run")).toContainText("Not synced from this device yet.");
    const vault = restricted(section, "Vault");
    await expect(vault.getByTestId("restricted-access-item")).toHaveCount(0);
    await expect(vault.getByTestId("restricted-sync-pending-item").filter({ hasText: "Invite Alice Admin" })).toHaveCount(1);
    // Run it: the owner's client applies everything.
    await staff.getByTestId("restricted-sync-now").click();
    await expect(staff.getByTestId("restricted-sync-clean")).toBeVisible();
    await expect(vault.getByTestId("restricted-sync-clean")).toBeVisible();
    await expect(staff.getByTestId("restricted-sync-last-run")).toContainText("change(s) applied");
    // Give Dave access again: River has no unban, so it is blocked.
    await staff.getByTestId("restricted-access-add").selectOption({ label: "Dave Newcomer" });
    await staff.getByTestId("restricted-access-add-button").click();
    await expect(staff.getByTestId("restricted-access-item")).toHaveCount(3);
    await expect(staff.getByTestId("restricted-sync-blocked")).toContainText("Dave Newcomer");
    // Add Trent to the Vault's access: the sync invites him.
    await vault.getByTestId("restricted-access-add").selectOption({ label: "Trent Trashman" });
    await vault.getByTestId("restricted-access-add-button").click();
    await expect(vault.getByTestId("restricted-sync-pending-item").filter({ hasText: "Invite Trent Trashman" })).toHaveCount(1);
    await vault.getByTestId("restricted-sync-now").click();
    await expect(vault.getByTestId("restricted-sync-clean")).toBeVisible();
    // The ignored CategoryRoom record by the admin (only the owner's count).
    const ignored = page
      .getByTestId("index-ignored-list")
      .locator('[data-testid^="index-ignored-item-"]', { hasText: /Restrict .* to group Staff room access \(its own room\) by Alice Admin/ });
    await expect(ignored).toHaveCount(1);
    await expect(ignored.getByTestId("index-ignored-reason")).toContainText("Not authorized");
    expect(panics).toEqual([]);
  });

  test("the owner makes a category restricted", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    const section = await admin(page, board);
    await section.getByTestId("restricted-make-category").selectOption({ label: "Long threads" });
    await section.getByTestId("restricted-make-button").click();
    const made = restricted(section, "Long threads");
    await expect(made).toBeVisible();
    await made.getByTestId("restricted-access-add").selectOption({ label: "Carol Writer" });
    await made.getByTestId("restricted-access-add-button").click();
    await expect(made.getByTestId("restricted-access-item")).toHaveCount(1);
    await made.getByTestId("restricted-sync-now").click();
    await expect(made.getByTestId("restricted-sync-clean")).toBeVisible();
    await go(page, `#/board/${board}`);
    await expect(category(page, "Long threads").getByTestId("category-restricted-badge")).toHaveAttribute(
      "data-state",
      "readable",
    );
    expect(panics).toEqual([]);
  });

  test("a moderator moves a post into a restricted category by reposting it", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await openCategory(page, board, "General chat");
    await thread(page, "Markdown showcase").click();
    const menu = page.getByTestId("forum-post-view").locator('[data-testid^="moderate-menu-"]').first();
    await menu.getByTestId("moderate-button").click();
    await menu.getByTestId("moderate-action-move").click();
    const dialog = page.getByTestId("moderate-dialog");
    await dialog.getByTestId("moderate-category").selectOption({ label: "Staff room" });
    await expect(dialog.getByTestId("moderate-repost-note")).toBeVisible();
    await dialog.getByTestId("moderate-confirm").click();
    await expect(dialog).toHaveCount(0);
    await openCategory(page, board, "General chat");
    await expect(thread(page, "Markdown showcase")).toHaveCount(0);
    await openCategory(page, board, "Staff room");
    const moved = thread(page, "Markdown showcase");
    await expect(moved.getByTestId("forum-thread-repost-badge")).toBeVisible();
    await moved.click();
    await expect(page.getByTestId("forum-repost-credit").first()).toContainText("originally posted by Alice Admin");
    expect(panics).toEqual([]);
  });

  test("a member outside the access group sees the name only", async ({ page }) => {
    const panics = panicsOf(page);
    await page.goto("/");
    await expect(page.getByTestId("forum-home")).toBeVisible({ timeout: 30_000 });
    const item = page
      .getByTestId("front-page-board-list")
      .locator('[data-testid^="board-item-"]', { hasText: "Team Chat Room" });
    await expect(item).toHaveCount(1);
    await item.click();
    await expect(page.getByTestId("forum-posts-view")).toBeVisible();
    const lounge = category(page, "Moderators' lounge");
    await expect(lounge.getByTestId("category-restricted-badge")).toHaveAttribute("data-state", "not-member");
    await lounge.click();
    await expect(page.getByTestId("restricted-notice")).toHaveAttribute("data-state", "not-member");
    await expect(page.getByTestId("restricted-notice")).toContainText("only members of its access group");
    await expect(page.getByTestId("compose-post-button-restricted")).toBeVisible();
    await expect(page.getByTestId("compose-post-button")).toHaveCount(0);
    // Not an admin: no restricted category section.
    const board = /#\/board\/([^/]+)/.exec(page.url())![1];
    await go(page, `#/board/${board}/admin`);
    await expect(page.getByTestId("restricted-categories")).toHaveCount(0);
    expect(panics).toEqual([]);
  });
});
