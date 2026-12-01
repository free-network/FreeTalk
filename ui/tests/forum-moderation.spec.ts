import { test, expect, Page, Locator } from "@playwright/test";
import { panicsOf } from "./example-room";

// FreeTalk phase 2, moderation (ui/src/components/forum/{moderation,moderate,
// audit,roles}.rs): board index records that pin, announce, close (with a
// frontier), reopen, move, merge, split, hide, trash, restore, retitle and
// purge, each with a reason; the moderation log; and records the board
// ignores (a missing power, revoked signers, a moderator outside their scope).
//
// It runs on the sample board (debug builds only: "Inject sample board"),
// whose local index carries the example moderation
// (freetalk_index_core::fixtures::add_example_moderation). You own it, so
// every action is offered. The index renames the room's General to
// "General chat" (with Help under it) and Announcements to "News".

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

/** Opens the board root, then each category of `path`. */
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

/** The thread's own Moderate menu (replies have theirs further down). */
function threadMenu(page: Page): Locator {
  return page.getByTestId("forum-post-view").locator('[data-testid^="moderate-menu-"]').first();
}

/** Runs a moderation action from `menu` through its dialog. */
async function moderate(
  page: Page,
  menu: Locator,
  act: string,
  opts: { reason?: string; confirm?: string; fill?: (dialog: Locator) => Promise<void> } = {},
) {
  await menu.getByTestId("moderate-button").click();
  await menu.getByTestId(`moderate-action-${act}`).click();
  const dialog = page.getByTestId("moderate-dialog");
  await expect(dialog).toHaveAttribute("data-act", act);
  await dialog.getByTestId("moderate-reason-code").selectOption("Housekeeping");
  await dialog.getByTestId("moderate-reason-text").fill(opts.reason ?? `e2e ${act}`);
  if (opts.fill) await opts.fill(dialog);
  if (opts.confirm) {
    // A destructive action waits for its name.
    await expect(dialog.getByTestId("moderate-confirm")).toBeDisabled();
    await dialog.getByTestId("moderate-confirm-text").fill(opts.confirm);
  }
  await dialog.getByTestId("moderate-confirm").click();
  await expect(dialog).toHaveCount(0);
}

test.describe("Forum moderation", () => {

  test("the example moderation shows, and ignored records change nothing", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);

    // Announced: above every list, the root's too.
    await expect(page.getByTestId("forum-announcements")).toContainText("Read me first (announced)");
    // Purged: Mallory's spam is gone (River's ban), its notice stands.
    await expect(page.getByTestId("forum-purge-notices")).toContainText("its author was banned for spam");
    // Trashed and moved threads have left the root.
    await expect(thread(page, "Trashed thread")).toHaveCount(0);
    await expect(thread(page, "Moving day")).toHaveCount(0);

    // Pinned: first in News, with its badge.
    await openCategory(page, board, ["News"]);
    const rows = page.getByTestId("post-list").locator('[data-testid^="forum-post-item-"]');
    await expect(rows.first()).toContainText("Board rules (pinned)");
    await expect(rows.first().getByTestId("forum-thread-pin-badge")).toBeVisible();
    // A helper scoped to General chat could not hide this News thread.
    await expect(thread(page, "Outside the helpers' category")).toHaveCount(1);

    // General chat: closed (badge), reopened (none), restored, untouched by
    // three ignored records, and the reply split off into a thread here.
    await openCategory(page, board, ["General chat"]);
    await expect(thread(page, "Release schedule (closed)").getByTestId("forum-thread-closed-badge")).toBeVisible();
    await expect(thread(page, "Feedback wanted (reopened)").getByTestId("forum-thread-closed-badge")).toHaveCount(0);
    await expect(thread(page, "Reported, then restored")).toHaveCount(1);
    await expect(thread(page, "Still here (ignored records)")).toHaveCount(1);
    await expect(thread(page, "A tangent (split off)")).toHaveCount(1);
    // One of the two concurrent moves won: General chat or Help.
    const movedHere = await thread(page, "Moving day").count();
    await category(page, "Help").click();
    const movedToHelp = await thread(page, "Moving day").count();
    expect(movedHere + movedToHelp).toBe(1);
    // Merged: the duplicate is a reply in the retitled build tips.
    await expect(thread(page, "Duplicate: how do I build it?")).toHaveCount(0);
    await thread(page, "Build tips (merged)").click();
    await expect(page.getByTestId("forum-reply-list")).toContainText("merged into the build tips");
    await expect(page.getByTestId("forum-reply-list")).not.toContainText("A tangent about fonts");

    // Closed: the backdated reply stays hidden; no reply button.
    await openThread(page, board, ["General chat"], "Release schedule (closed)");
    await expect(page.getByTestId("forum-thread-closed")).toBeVisible();
    await expect(page.getByTestId("forum-thread-late-replies")).toContainText("1 later reply is not shown");
    await expect(page.getByTestId("forum-reply-list")).toContainText("Monthly, on the first Monday.");
    await expect(page.getByTestId("forum-post-view")).not.toContainText("Backdated");
    await expect(page.getByTestId("forum-compose-reply-button")).toHaveCount(0);
    expect(panics).toEqual([]);
  });

  test("the moderation log says who, what, why and which records are ignored", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await go(page, `#/board/${board}/admin`);
    const log = page.getByTestId("moderation-log");
    await expect(log).toBeVisible();
    const items = log.locator('[data-testid^="moderation-log-item-"]');
    // Phase 2's 18, phase 3's 10 (approvals, warnings, suspensions,
    // resolutions), phase 5's hide of the post moved into the Staff room,
    // and the leftovers' burst (one collapsed row) and paged close.
    await expect(items).toHaveCount(31);
    const ignored = log.locator('[data-ignored="true"]');
    await expect(ignored).toHaveCount(9);
    await expect(
      ignored.filter({ hasText: "Rita Revoked" }).filter({ hasText: "Hide" }).getByTestId("moderation-log-ignored"),
    ).toContainText("Revoked");
    await expect(
      ignored.filter({ hasText: "Trent Trashman" }).filter({ hasText: "Hide" }).getByTestId("moderation-log-ignored"),
    ).toContainText("Revoked");
    await expect(
      ignored.filter({ hasText: "Bob has no trash power" }).getByTestId("moderation-log-ignored"),
    ).toContainText("manage trash");
    await expect(ignored.filter({ hasText: "Carol Writer" }).getByTestId("moderation-log-ignored")).toContainText(
      "hide posts",
    );
    const close = items.filter({ hasText: "Close “Release schedule (closed)”" });
    await expect(close.getByTestId("moderation-log-frontier")).toHaveText("Frontier: 2 replies counted");
    await expect(close.getByTestId("moderation-log-reason")).toHaveText("Reason: Resolved: Answered");
    await expect(close.getByTestId("moderation-log-who")).toHaveText("by Alice Admin");
    // The whole DAG, revocations with their frontier.
    await log.getByTestId("moderation-log-only-moderation").uncheck();
    await expect(
      log.locator('[data-testid^="moderation-log-item-"]', { hasText: "Revoke grant" }).getByTestId(
        "moderation-log-frontier",
      ),
    ).toContainText("revoked principal");
    // The trash lists the trashed thread.
    await expect(page.getByTestId("removed-posts")).toContainText("Trashed thread");
    expect(panics).toEqual([]);
  });

  test("pin, announce, close and reopen, retitle", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await openThread(page, board, ["General chat"], "Still here (ignored records)");
    await moderate(page, threadMenu(page), "pin");
    await expect(page.getByTestId("forum-thread-pinned")).toBeVisible();
    await moderate(page, threadMenu(page), "announce");
    await expect(page.getByTestId("forum-thread-announced")).toBeVisible();
    await moderate(page, threadMenu(page), "close");
    await expect(page.getByTestId("forum-thread-closed")).toBeVisible();
    await expect(page.getByTestId("forum-compose-reply-button")).toHaveCount(0);
    await moderate(page, threadMenu(page), "reopen");
    await expect(page.getByTestId("forum-thread-closed")).toHaveCount(0);
    await expect(page.getByTestId("forum-compose-reply-button")).toBeVisible();
    await moderate(page, threadMenu(page), "retitle", {
      fill: (d) => d.getByTestId("moderate-title").fill("Renamed by a moderator"),
    });
    await openCategory(page, board, ["General chat"]);
    const first = page.getByTestId("post-list").locator('[data-testid^="forum-post-item-"]').first();
    await expect(first).toContainText("Renamed by a moderator");
    await expect(page.getByTestId("forum-announcements")).toContainText("Renamed by a moderator");
    // Each action is in the log with its reason.
    await go(page, `#/board/${board}/admin`);
    const log = page.getByTestId("moderation-log");
    await expect(log.locator('[data-testid^="moderation-log-item-"]', { hasText: "e2e reopen" })).toHaveCount(1);
    await expect(log.locator('[data-ignored="true"]')).toHaveCount(9);
    expect(panics).toEqual([]);
  });

  test("hide needs its name typed, and restore brings it back", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await openThread(page, board, ["General chat"], "Reported, then restored");
    await moderate(page, threadMenu(page), "hide", { confirm: "hide" });
    await openCategory(page, board, ["General chat"]);
    await expect(thread(page, "Reported, then restored")).toHaveCount(0);
    await go(page, `#/board/${board}/admin`);
    const removed = page.getByTestId("removed-posts").locator('[data-testid^="removed-post-item-"]', {
      hasText: "Reported, then restored",
    });
    await expect(removed).toContainText("Hidden");
    await removed.getByTestId("removed-post-restore").click();
    const dialog = page.getByTestId("moderate-dialog");
    await expect(dialog).toHaveAttribute("data-act", "restore");
    await dialog.getByTestId("moderate-confirm").click();
    await expect(removed).toHaveCount(0);
    await openCategory(page, board, ["General chat"]);
    await expect(thread(page, "Reported, then restored")).toHaveCount(1);
    expect(panics).toEqual([]);
  });

  test("trash, move, merge and split", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    // Trash.
    await openThread(page, board, ["General chat"], "Feedback wanted (reopened)");
    await moderate(page, threadMenu(page), "trash", { confirm: "trash" });
    await openCategory(page, board, ["General chat"]);
    await expect(thread(page, "Feedback wanted (reopened)")).toHaveCount(0);
    // Move to News.
    await openThread(page, board, ["General chat"], "Still here (ignored records)");
    await moderate(page, threadMenu(page), "move", {
      fill: (d) => d.getByTestId("moderate-category").selectOption({ label: "News" }),
    });
    await openCategory(page, board, ["News"]);
    await expect(thread(page, "Still here (ignored records)")).toHaveCount(1);
    // Merge it into the pinned rules.
    await thread(page, "Still here (ignored records)").click();
    await moderate(page, threadMenu(page), "merge", {
      confirm: "merge",
      fill: (d) => d.getByTestId("moderate-merge-target").selectOption({ label: "“Board rules (pinned)”" }),
    });
    await openThread(page, board, ["News"], "Board rules (pinned)");
    await expect(page.getByTestId("forum-reply-list")).toContainText("Three moderators without the power");
    // Split a reply off the closed thread into General chat.
    await openThread(page, board, ["General chat"], "Release schedule (closed)");
    const reply = page.getByTestId("forum-reply-list").locator('[data-testid^="forum-reply-item-"]').first();
    // A reply's actions show on hover (always on small screens).
    await reply.locator(":scope > div.group").first().hover();
    await moderate(page, reply.locator('[data-testid^="moderate-menu-"]').first(), "split", {
      confirm: "split",
      fill: async (d) => {
        await d.getByTestId("moderate-title").fill("Split by e2e");
        await d.getByTestId("moderate-category").selectOption({ label: "General chat" });
      },
    });
    await openCategory(page, board, ["General chat"]);
    await expect(thread(page, "Split by e2e")).toHaveCount(1);
    expect(panics).toEqual([]);
  });

  test("purge writes a notice and opens River's ban for the author", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await openThread(page, board, ["General chat", "Help"], "Build tips (merged)");
    await moderate(page, threadMenu(page), "purge", {
      confirm: "purge",
      fill: (d) => d.getByTestId("moderate-notice").fill("Removed by e2e: illegal content"),
    });
    // River's member modal, where the Ban button lives.
    await expect(page.getByTestId("member-info-modal")).toBeVisible();
    await go(page, `#/board/${board}/admin`);
    await expect(
      page.getByTestId("moderation-log").locator('[data-testid^="moderation-log-item-"]', {
        hasText: "Purge notice for “Build tips (merged)”",
      }),
    ).toHaveCount(1);
    expect(panics).toEqual([]);
  });
});
