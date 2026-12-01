import { test, expect, Page, Locator } from "@playwright/test";
import { panicsOf } from "./example-room";

// FreeTalk's leftovers of phases 2 to 5:
// - the sample board (debug builds): a moderator key's burst of concurrent
//   index records, folded by the owner's next write, six of it past the
//   signer's bound (one collapsed row in the moderation log); "Megathread",
//   closed with 1,112 replies on a page; Carol's report and hidden reply
//   inside the Staff room (a restricted category's own room);
// - `?private-moderation=1` (example data, any build): two private boards
//   whose index words are sealed (forum/sealed.rs), one seen by an admin,
//   one by a member (forum/private_example.rs).

async function go(page: Page, hash: string) {
  await page.evaluate((h) => {
    location.hash = h;
  }, hash);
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

function category(page: Page, name: string): Locator {
  return page
    .getByTestId("category-list")
    .locator('[data-testid^="category-item-"]', { has: page.locator("h3", { hasText: new RegExp(`^${name}$`) }) });
}

function thread(page: Page, title: string): Locator {
  return page.getByTestId("post-list").locator('[data-testid^="forum-post-item-"]', { hasText: title });
}

async function openPrivateBoard(page: Page, name: string): Promise<string> {
  await page.goto("/?private-moderation=1");
  await expect(page.getByTestId("forum-home")).toBeVisible({ timeout: 30_000 });
  const item = page.getByTestId("front-page-board-list").locator('[data-testid^="board-item-"]', { hasText: name });
  await expect(item).toHaveCount(1);
  const testid = (await item.getAttribute("data-testid"))!;
  await item.click();
  await expect(page.getByTestId("forum-posts-view")).toBeVisible();
  return testid.slice("board-item-".length);
}

test.describe("Forum leftovers", () => {
  test("a burst past the signer's bound is one log row, and a big close goes on a page", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await go(page, `#/board/${board}/admin`);
    const log = page.getByTestId("moderation-log");
    await expect(log).toBeVisible();
    const burst = log.locator('[data-testid^="moderation-log-item-"]', {
      has: page.getByTestId("moderation-log-count"),
      hasText: "Unpin",
    });
    await expect(burst).toHaveCount(1);
    await expect(burst.getByTestId("moderation-log-count")).toContainText("1030 records like this");
    await expect(burst.getByTestId("moderation-log-ignored")).toContainText("6 of these 1030");
    await expect(burst.getByTestId("moderation-log-ignored")).toContainText("signer's bound");
    const close = log.locator('[data-testid^="moderation-log-item-"]', { hasText: "Close “Megathread" });
    await expect(close.getByTestId("moderation-log-frontier")).toHaveText(
      "Frontier: 1112 replies counted, on 2 records (the close and its pages)",
    );
    // The folds show with every record.
    await log.getByTestId("moderation-log-only-moderation").uncheck();
    await expect(
      log.locator('[data-testid^="moderation-log-item-"]', { hasText: "Fold (joins the index's heads)" }).first(),
    ).toBeVisible();
    // The Staff room's report is in the board's queue.
    await expect(page.getByTestId("report-queue")).toContainText("Off-topic in the staff rota");
    expect(panics).toEqual([]);
  });

  test("the closed megathread hides the reply written after the close", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await go(page, `#/board/${board}`);
    await category(page, "General chat").click();
    await thread(page, "Megathread (closed with 1,100+ replies)").click();
    const view = page.getByTestId("forum-post-view");
    await expect(view).toBeVisible();
    await expect(view).toContainText("Megathread reply 12");
    await expect(view).not.toContainText("Written after the close");
    await expect(page.getByTestId("forum-thread-late-replies")).toContainText("1 later reply is not shown");
    expect(panics).toEqual([]);
  });

  test("a moderator of a private board reads every sealed reason", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await openPrivateBoard(page, "Private board (you moderate)");
    await category(page, "General").click();
    await expect(thread(page, "Meetup on Saturday (retitled)")).toHaveCount(1);
    await go(page, `#/board/${board}/admin`);
    const log = page.getByTestId("moderation-log");
    await expect(log).toBeVisible();
    await expect(log).toContainText("Posted a phone number; hidden until they agree.");
    await expect(log).toContainText("Answered: the venue is booked.");
    await expect(page.getByTestId("report-queue")).toContainText("This shares someone's phone number.");
    // The layout editor works on a private board and says what is sealed.
    await expect(page.getByTestId("category-layout-private")).toContainText("sealed to the board's members");
    expect(panics).toEqual([]);
  });

  test("a member of a private board sees what moderation does, not why", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await openPrivateBoard(page, "Private board (you are a member)");
    // Her warning is sealed to the room: she reads it.
    await expect(page.getByTestId("forum-warning-banner")).toContainText(
      "Please keep personal details out of the board.",
    );
    // The retitled thread's sealed title, Introductions' sealed name.
    await expect(category(page, "Introductions")).toHaveCount(1);
    await category(page, "General").click();
    await expect(thread(page, "Meetup on Saturday (retitled)")).toHaveCount(1);
    await expect(thread(page, "meetup???")).toHaveCount(0);
    await thread(page, "Meetup on Saturday (retitled)").click();
    await expect(page.getByTestId("forum-post-view")).not.toContainText("555-0100");
    // Not a moderator: no queues, no reasons.
    await go(page, `#/board/${board}/admin`);
    await expect(page.getByTestId("report-queue")).toHaveCount(0);
    await expect(page.locator("body")).not.toContainText("Posted a phone number");
    expect(panics).toEqual([]);
  });
});
