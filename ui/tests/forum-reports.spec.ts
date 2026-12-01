import { test, expect, Page, Locator } from "@playwright/test";
import { panicsOf } from "./example-room";

// FreeTalk phase 3 (ui/src/components/forum/{reports,queue,room_records}.rs):
// reports sealed to the moderators' key epoch, the approval queue of a
// moderated category, warnings, suspensions due for lift, and a thread
// author hiding replies in their thread.
//
// Most of it runs on the sample board (debug builds only: "Inject sample
// board"), whose local index carries freetalk_index_core's phase 3 example
// (fixtures::add_example_epochs, add_example_phase3). You own it, so you are
// a moderator. The example data's "Team Chat Room", where you are a member,
// shows your own threads waiting or rejected and a warning addressed to you.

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

async function openCategory(page: Page, board: string, path: string[]) {
  await go(page, `#/board/${board}`);
  await expect(page.getByTestId("forum-posts-view")).toBeVisible();
  for (const name of path) {
    await category(page, name).click();
    await expect(page.getByTestId("forum-category-header")).toContainText(name);
  }
}

async function openThread(page: Page, board: string, path: string[], title: string) {
  await openCategory(page, board, path);
  await thread(page, title).click();
  await expect(page.getByTestId("forum-post-view")).toBeVisible();
}

async function admin(page: Page, board: string) {
  await go(page, `#/board/${board}/admin`);
  await expect(page.getByTestId("admin-view")).toBeVisible();
}

test.describe("Forum reports, approval, warnings and suspensions", () => {
  test("the report queue opens what this key can, and resolves and reopens", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await admin(page, board);
    const queue = page.getByTestId("report-queue");
    await expect(queue).toContainText("4 open.");
    const items = queue.locator('[data-testid^="report-item-"]');
    await expect(items).toHaveCount(5);
    // Four open with the owner's keyring (one through the chain to the old
    // epoch, one from inside the Staff room); one sealed to an epoch the
    // board ignores.
    await expect(queue.getByTestId("report-body")).toHaveCount(4);
    await expect(queue.getByTestId("report-sealed")).toHaveCount(1);
    await expect(items.filter({ hasText: "Sealed to the old key" })).toHaveCount(1);
    // Resolved, about a banned member's purged post.
    const resolved = items.filter({ hasText: "Token spam" });
    await expect(resolved.getByTestId("report-status")).toContainText("Resolved: author banned");
    await expect(resolved.getByTestId("report-target-gone")).toBeVisible();

    // Resolve the open report about the advertisement, then reopen it.
    const ad = items.filter({ hasText: "reads like an advertisement" });
    await expect(ad).toHaveAttribute("data-open", "true");
    await ad.getByTestId("report-target-link").isVisible();
    await ad.getByTestId("report-resolve-action").selectOption("Hidden");
    await ad.getByTestId("report-resolve-note").fill("e2e resolved");
    await ad.getByTestId("report-resolve-button").click();
    await expect(ad.getByTestId("report-status")).toContainText("Resolved: post hidden (e2e resolved)");
    await expect(queue).toContainText("3 open.");
    await ad.getByTestId("report-reopen-button").click();
    await expect(ad.getByTestId("report-status")).toHaveText("Reopened");
    await expect(queue).toContainText("4 open.");
    // Both are in the moderation log.
    const log = page.getByTestId("moderation-log");
    await expect(log.locator('[data-testid^="moderation-log-item-"]', { hasText: "e2e resolved" })).toHaveCount(1);
    expect(panics).toEqual([]);
  });

  test("a report sent from a post reaches the queue and nowhere else", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await openThread(page, board, ["General chat"], "Markdown showcase");
    const card = page.getByTestId("forum-post-view").locator(".group").first();
    await card.hover();
    await card.getByTestId("forum-report-button").first().click();
    const dialog = page.getByTestId("report-dialog");
    await expect(dialog).toBeVisible();
    await dialog.getByTestId("report-reason").selectOption("Abuse");
    await dialog.getByTestId("report-text").fill("Reported by forum-reports.spec.ts");
    await dialog.getByTestId("report-send").click();
    await expect(dialog).toHaveCount(0);
    // River's history shows no FreeTalk record.
    await go(page, `#/board/${board}/events`);
    await expect(page.getByText("Unsupported message type")).toHaveCount(0);
    await expect(page.getByText("Reported by forum-reports.spec.ts")).toHaveCount(0);
    await admin(page, board);
    const mine = page.getByTestId("report-queue").locator('[data-testid^="report-item-"]', {
      hasText: "Reported by forum-reports.spec.ts",
    });
    await expect(mine).toHaveCount(1);
    await expect(mine.getByTestId("report-body")).toContainText("Abuse");
    await expect(page.getByTestId("report-queue")).toContainText("5 open.");
    expect(panics).toEqual([]);
  });

  test("a moderated category's threads wait for approval", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await openCategory(page, board, ["Introductions"]);
    await expect(thread(page, "Hello, I build things (approved)")).toHaveCount(1);
    await expect(thread(page, "Hi, I'm new (waiting for approval)")).toHaveCount(0);
    await expect(thread(page, "Cheap tokens here (rejected)")).toHaveCount(0);

    await admin(page, board);
    const queue = page.getByTestId("approval-queue");
    const waiting = queue.locator('[data-testid^="approval-item-"]');
    await expect(waiting).toHaveCount(1);
    await expect(waiting).toContainText("Hi, I'm new (waiting for approval)");
    await expect(queue.locator('[data-testid^="approval-rejected-item-"]')).toContainText(
      "Cheap tokens here (rejected)",
    );
    await waiting.getByTestId("approval-approve-button").click();
    await expect(waiting).toHaveCount(0);
    await expect(queue).toContainText("Nothing waits.");
    await openCategory(page, board, ["Introductions"]);
    await expect(thread(page, "Hi, I'm new (waiting for approval)")).toHaveCount(1);
    expect(panics).toEqual([]);
  });

  test("warnings and suspensions: one due for lift, one not; warn a member", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await admin(page, board);
    const notes = page.getByTestId("member-notes");
    await expect(notes.locator('[data-testid^="warning-item-"]')).toHaveCount(1);
    await expect(notes.locator('[data-testid^="warning-item-"]')).toContainText("Dave Newcomer");
    const suspensions = notes.locator('[data-testid^="suspension-item-"]');
    await expect(suspensions).toHaveCount(2);
    // Banned members' nicknames leave the room with them: by their reasons.
    const due = suspensions.filter({ hasText: "Token spam" });
    await expect(due.getByTestId("suspension-due")).toContainText("due for lift");
    await expect(suspensions.filter({ hasText: "Cooling off" }).getByTestId("suspension-not-due")).toBeVisible();
    // Lift the due one (River keeps the ban: it has no unban).
    await due.getByTestId("suspension-lift-button").click();
    await expect(suspensions).toHaveCount(1);

    // Warn Carol.
    await notes.getByTestId("warn-member").selectOption({ label: "Carol Writer" });
    await notes.getByTestId("warn-text").fill("Please quote less (e2e)");
    await notes.getByTestId("warn-send").click();
    await expect(notes.locator('[data-testid^="warning-item-"]')).toHaveCount(2);
    await expect(
      page.getByTestId("moderation-log").locator('[data-testid^="moderation-log-item-"]', { hasText: "Please quote less" }),
    ).toHaveCount(1);
    expect(panics).toEqual([]);
  });

  test("a thread's author hides a reply, and readers see a count", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await openThread(page, board, ["General chat"], "Ask me anything (author-moderated)");
    const view = page.getByTestId("forum-post-view");
    await expect(view.getByTestId("topic-author-hidden-count")).toHaveText("1 reply hidden by the thread's author");
    await expect(view.getByTestId("forum-reply-list")).toContainText("How did you start with Freenet?");
    await expect(view.getByTestId("forum-reply-list")).not.toContainText("Off-topic rant");
    // You are not its author: no switch, no hide.
    await expect(view.getByTestId("topic-author-moderation-toggle")).toHaveCount(0);
    await expect(view.getByTestId("topic-author-hide-button")).toHaveCount(0);

    // Your own thread: opt in, reply, hide your reply, show it again.
    await openCategory(page, board, ["General chat"]);
    await page.getByTestId("compose-post-button").click();
    await page.getByTestId("compose-title-input").fill("My moderated thread (e2e)");
    await page.getByTestId("compose-text-input").fill("Opened by forum-reports.spec.ts.");
    await page.getByTestId("compose-send-button").click();
    await expect(page.getByTestId("compose-modal")).toHaveCount(0);
    await thread(page, "My moderated thread (e2e)").click();
    await expect(view).toBeVisible();
    const toggle = view.getByTestId("topic-author-moderation-toggle");
    await toggle.check();
    await expect(toggle).toBeChecked();
    await view.getByTestId("forum-compose-reply-button").click();
    await page.getByTestId("compose-text-input").fill("A reply to hide (e2e)");
    await page.getByTestId("compose-send-button").click();
    const reply = view.locator('[data-testid^="forum-reply-item-"]', { hasText: "A reply to hide (e2e)" });
    await expect(reply).toHaveCount(1);
    await reply.locator(":scope > div.group").first().hover();
    await reply.getByTestId("topic-author-hide-button").first().click();
    await expect(reply).toHaveCount(0);
    await expect(view.getByTestId("topic-author-hidden-count")).toHaveText("1 reply hidden by the thread's author");
    await view.locator('[data-testid^="topic-author-unhide-"]').click();
    await expect(reply).toHaveCount(1);
    await expect(view.getByTestId("topic-author-hidden-count")).toHaveCount(0);
    expect(panics).toEqual([]);
  });

  test("a member sees their own pending and rejected threads, and a warning", async ({ page }) => {
    const panics = panicsOf(page);
    await page.goto("/");
    await expect(page.getByTestId("forum-home")).toBeVisible({ timeout: 30_000 });
    const item = page
      .getByTestId("front-page-board-list")
      .locator('[data-testid^="board-item-"]', { hasText: "Team Chat Room" });
    await expect(item).toHaveCount(1);
    await item.click();
    await expect(page.getByTestId("forum-posts-view")).toBeVisible();
    await expect(page.getByTestId("forum-warning-banner")).toContainText("Please keep introductions in Introductions.");
    await category(page, "Introductions").click();
    await expect(thread(page, "Hi, I'm new (waiting for approval)").getByTestId("forum-approval-pending")).toBeVisible();
    await expect(thread(page, "Cheap tokens here (rejected)").getByTestId("forum-approval-rejected")).toBeVisible();
    await expect(thread(page, "Hello, I build things (approved)").getByTestId("forum-approval-pending")).toHaveCount(0);
    // Not a moderator: no queues in the admin view.
    const board = /#\/board\/([^/]+)/.exec(page.url())![1];
    await go(page, `#/board/${board}/admin`);
    await expect(page.getByTestId("report-queue")).toHaveCount(0);
    await expect(page.getByTestId("approval-queue")).toHaveCount(0);
    expect(panics).toEqual([]);
  });
});
