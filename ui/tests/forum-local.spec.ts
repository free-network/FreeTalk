import { test, expect, Page, Locator } from "@playwright/test";
import { panicsOf } from "./example-room";
import { captureClipboardWrites, clipboardWrites } from "./clipboard";

// FreeTalk phase 1b: drafts, local search, unread badges, notifications, the
// feedback layer with the board sync chip, and the build identity in About
// (ui/src/components/forum/{drafts,search,unread,notify,feedback,about}.rs).
//
// The example data's "Team Chat Room" carries the browser-local examples
// (forum/local_examples.rs): two saved drafts, the welcome thread read and
// the contract question read up to its first answer, Development followed,
// a mention, and actions confirmed, pending and failed. The sample board
// (debug builds only) adds the All-messages mode and a search-hit word.

const BOARD = "Team Chat Room";
const QUESTION = "Why does a comment change my contract key?";

async function home(page: Page) {
  await page.goto("/");
  await expect(page.getByTestId("forum-home")).toBeVisible({ timeout: 30_000 });
}

async function openBoard(page: Page): Promise<string> {
  await home(page);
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

function category(page: Page, name: string) {
  return page.getByTestId("category-list").locator('[data-testid^="category-item-"]', { hasText: name });
}

function post(page: Page, title: string) {
  return page.getByTestId("post-list").locator('[data-testid^="forum-post-item-"]', { hasText: title });
}

function reply(page: Page, text: string): Locator {
  return page.getByTestId("forum-post-view").locator('[data-testid^="forum-reply-item-"]', { hasText: text }).last();
}

async function openQuestion(page: Page) {
  await category(page, "Development").click();
  await category(page, "Contracts").click();
  await post(page, QUESTION).click();
  await expect(page.getByTestId("forum-post-view")).toBeVisible();
}

test.describe("Forum drafts, search, unread, notifications, feedback and About", () => {
  test("drafts survive closing and reloading, are listed, resume and discard", async ({ page }) => {
    const panics = panicsOf(page);
    await home(page);
    // The example drafts.
    await page.getByTestId("front-page-drafts").click();
    const list = page.getByTestId("forum-drafts-list");
    await expect(list.locator('[data-testid^="draft-item-"]')).toHaveCount(2);
    await expect(list).toContainText("Draft: release checklist");
    await expect(list).toContainText("I still need to check the migration entry");

    // A new post at the board root keeps its text when closed and reloaded.
    await openBoard(page);
    await page.getByTestId("compose-post-button").click();
    await page.getByTestId("compose-title-input").fill("Half-written");
    await page.getByTestId("compose-text-input").fill("Words I do not want to lose");
    await expect(page.getByTestId("compose-draft-status")).toBeVisible();
    await page.getByTestId("compose-cancel-button").click();
    await expect(page.getByTestId("compose-modal")).toHaveCount(0);
    await page.reload();
    await expect(page.getByTestId("forum-posts-view")).toBeVisible({ timeout: 30_000 });
    await page.getByTestId("compose-post-button").click();
    await expect(page.getByTestId("compose-title-input")).toHaveValue("Half-written");
    await expect(page.getByTestId("compose-text-input")).toHaveValue("Words I do not want to lose");
    await page.getByTestId("compose-close-button").click();

    // Listed, resumed from the list, then discarded there.
    await go(page, "#/drafts");
    const mine = page.locator('[data-testid^="draft-item-"]', { hasText: "Half-written" });
    await expect(mine).toHaveCount(1);
    await mine.getByTestId("draft-resume-button").click();
    await expect(page.getByTestId("compose-text-input")).toHaveValue("Words I do not want to lose");
    await page.getByTestId("compose-close-button").click();
    await go(page, "#/drafts");
    await page.locator('[data-testid^="draft-item-"]', { hasText: "Half-written" }).getByTestId("draft-discard-button").click();
    await expect(page.locator('[data-testid^="draft-item-"]', { hasText: "Half-written" })).toHaveCount(0);

    // Sending a post drops its draft.
    await go(page, `#/`);
    await openBoard(page);
    await page.getByTestId("compose-post-button").click();
    await page.getByTestId("compose-text-input").fill("Sent, so no draft");
    await page.getByTestId("compose-send-button").click();
    await expect(page.getByTestId("compose-modal")).toHaveCount(0);
    await go(page, "#/drafts");
    await expect(page.locator('[data-testid^="draft-item-"]', { hasText: "Sent, so no draft" })).toHaveCount(0);
    expect(panics).toEqual([]);
  });

  test("the edit form has the markdown toolbar and a preview", async ({ page }) => {
    const panics = panicsOf(page);
    await openBoard(page);
    await openQuestion(page);
    const card = page.getByTestId("forum-post-view").locator('[data-testid^="forum-post-item-"]').first();
    await card.hover();
    await card.getByTestId("forum-edit-button").click();
    const area = page.getByTestId("forum-edit-text");
    await area.fill("make this strong");
    await area.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(10, 16));
    await page.getByTestId("forum-edit-toolbar-bold").click();
    await expect(area).toHaveValue("make this **strong**");
    await page.getByTestId("forum-edit-preview-tab").click();
    await expect(page.getByTestId("forum-edit-preview").locator("strong")).toHaveText("strong");
    await expect(area).toBeHidden();
    await page.getByTestId("forum-edit-write-tab").click();
    await expect(area).toBeVisible();
    await page.getByTestId("forum-edit-cancel").click();
    expect(panics).toEqual([]);
  });

  test("search finds what this device holds, with filters, and links to the message", async ({ page }) => {
    const panics = panicsOf(page);
    await home(page);
    await page.getByTestId("front-page-search").click();
    await expect(page.getByTestId("forum-search-hint")).toBeVisible();
    await page.getByTestId("forum-search-input").fill("add-migration");
    const results = page.getByTestId("forum-search-results").locator('[data-testid^="forum-search-result-"]');
    await expect(results.first()).toBeVisible();
    const hit = results.filter({ hasText: "cargo make add-migration" });
    await expect(hit).toHaveCount(1);
    await expect(hit).toContainText(`Re: ${QUESTION}`);
    await expect(hit).toContainText("Development › Contracts");

    // Filters: an author nobody has, then a kind.
    await page.getByTestId("forum-search-author").fill("nobody-has-this-name");
    await expect(page.getByTestId("forum-search-empty")).toBeVisible();
    await page.getByTestId("forum-search-author").fill("");
    await page.getByTestId("forum-search-input").fill("");
    await page.getByTestId("forum-search-kind").selectOption("replied");
    await expect(results.filter({ hasText: QUESTION })).toHaveCount(1);
    await expect(results.filter({ hasText: "Show your setup" })).toHaveCount(1);
    // A board and a category.
    const boardOption = page.getByTestId("forum-search-board").locator("option", { hasText: BOARD });
    await page.getByTestId("forum-search-board").selectOption((await boardOption.getAttribute("value"))!);
    const contracts = page.getByTestId("forum-search-category").locator("option", { hasText: "Development › Contracts" });
    await page.getByTestId("forum-search-category").selectOption((await contracts.getAttribute("value"))!);
    await expect(results).toHaveCount(1);
    // A date range that ends before anything was written.
    await page.getByTestId("forum-search-to").fill("2001-01-01");
    await expect(page.getByTestId("forum-search-empty")).toBeVisible();
    await page.getByTestId("forum-search-to").fill("");

    // A hit opens its permalink, the reply marked.
    await page.getByTestId("forum-search-kind").selectOption("any");
    await page.getByTestId("forum-search-input").fill("add-migration");
    await results.filter({ hasText: "cargo make add-migration" }).click();
    await expect(page.getByTestId("forum-post-view")).toBeVisible();
    await expect(page.locator('[data-permalink-target="true"]')).toContainText("cargo make add-migration");
    expect(panics).toEqual([]);
  });

  test("unread badges per category and thread, new replies marked, read on opening, mark all read", async ({ page }) => {
    const panics = panicsOf(page);
    await openBoard(page);
    await expect(category(page, "Development").getByTestId("category-unread-badge")).toBeVisible();
    await category(page, "Development").click();
    await category(page, "Contracts").click();
    // The question was read up to its first answer: the owner's reply is new.
    const card = post(page, QUESTION);
    await expect(card.getByTestId("forum-unread-badge")).toHaveText("1 new");
    await card.click();
    await expect(reply(page, "cargo make add-migration").getByTestId("forum-reply-new").first()).toBeVisible();
    // The first answer was read: its own row has no marker.
    await expect(reply(page, "panic locations").locator(":scope > div.group").getByTestId("forum-reply-new")).toHaveCount(0);
    // Opening it read it.
    await page.getByTestId("forum-post-back").click();
    await expect(post(page, QUESTION).getByTestId("forum-unread-badge")).toHaveCount(0);

    // Mark the whole board read.
    await go(page, "#/");
    await openBoard(page);
    await expect(page.getByTestId("forum-board-unread-count")).not.toHaveText("All read");
    await page.getByTestId("forum-mark-all-read").click();
    await expect(page.getByTestId("forum-board-unread-count")).toHaveText("All read");
    await expect(page.locator('[data-testid="category-unread-badge"]')).toHaveCount(0);
    expect(panics).toEqual([]);
  });

  test("notifications list what is new by mode and follows; the mode is River's; mark read", async ({ page }) => {
    const panics = panicsOf(page);
    await home(page);
    await expect(page.getByTestId("notifications-count")).toHaveText(/Notifications \(\d+\)/);
    await page.getByTestId("front-page-notifications").click();
    const items = page
      .getByTestId("notifications-list")
      .locator('[data-testid^="notification-item-"]', { hasText: BOARD });
    const reason = (r: string) => items.locator(`xpath=self::*[@data-reason="${r}"]`);
    // The example board is in All messages mode: new posts, the mention,
    // the reply to you and the followed category's posts.
    await expect(reason("mention").filter({ hasText: "Re: Show your setup" })).toHaveCount(1);
    await expect(reason("reply").filter({ hasText: `Re: ${QUESTION}` })).toHaveCount(1);
    await expect(reason("subscribed").filter({ hasText: "Running the UI without a node" })).toHaveCount(1);
    await expect(reason("new").first()).toBeVisible();

    // Switched to Mentions & replies (River's dialog), plain new posts go.
    const row = page.getByTestId("notification-settings").locator("li", { hasText: BOARD });
    await row.locator('[data-testid^="notification-board-mode-"]').click();
    await page.getByTestId("notification-modal").getByTestId("notification-mode-option").filter({ hasText: "Mentions & replies" }).click();
    await expect(page.getByTestId("notification-modal")).toHaveCount(0);
    await expect(row.locator('[data-testid^="notification-board-mode-"]')).toHaveAttribute("data-mode", "Mentions & replies");
    await expect(reason("new")).toHaveCount(0);
    await expect(reason("mention").filter({ hasText: "Re: Show your setup" })).toHaveCount(1);

    // Unfollow Development: its posts leave the list.
    const unfollow = row.locator('[data-testid^="notification-unfollow-"]');
    await expect(unfollow).toHaveCount(1);
    await unfollow.click();
    await expect(reason("subscribed")).toHaveCount(0);
    // Follow it again from the category: they are back.
    await openBoard(page);
    await category(page, "Development").click();
    const follow = page.getByTestId("forum-category-subscribe");
    await expect(follow).toHaveAttribute("aria-pressed", "false");
    await follow.click();
    await expect(follow).toHaveAttribute("aria-pressed", "true");
    await go(page, "#/notifications");
    await expect(reason("subscribed").first()).toBeVisible();

    // Mark all read empties the list and the count.
    await page.getByTestId("notifications-mark-all-read").click();
    await expect(page.getByTestId("notifications-empty")).toBeVisible();
    await go(page, "#/");
    await expect(page.getByTestId("notifications-count")).toHaveText("Notifications");
    expect(panics).toEqual([]);
  });

  test("every action reports its outcome; the sync chip lists them; failed ones retry", async ({ page }) => {
    const panics = panicsOf(page);
    await openBoard(page);
    // The example board never syncs: the chip says so.
    const chip = page.getByTestId("board-sync-chip");
    await expect(chip).toHaveAttribute("data-state", /local|error/);
    await chip.click();
    const panel = page.getByTestId("board-sync-panel");
    await expect(panel).toBeVisible();
    const rows = panel.getByTestId("feedback-list").locator('[data-testid^="feedback-item-"]');
    await expect(rows.locator('xpath=self::*[@data-outcome="confirmed"]')).toHaveCount(1);
    await expect(rows.locator('xpath=self::*[@data-outcome="sent"]')).toHaveCount(1);
    await expect(rows.locator('xpath=self::*[@data-outcome="failed"]')).toHaveCount(2);
    // Closed by a click outside it.
    await page.mouse.click(5, 5);
    await expect(panel).toHaveCount(0);

    // A pending reply and a confirmed post show it on their cards.
    await openQuestion(page);
    await expect(reply(page, "every such change needs a migration entry").getByTestId("forum-outcome-badge").first()).toHaveAttribute(
      "data-outcome",
      "sent",
    );
    await page.getByTestId("forum-post-back").click();

    // The failed example post waits in Development with Retry: it is sent
    // and lands, kept on this device (no node in this build).
    await go(page, "#/");
    await openBoard(page);
    await category(page, "Development").click();
    const unsent = page.getByTestId("forum-unsent-post").filter({ hasText: "An example post that failed" });
    await expect(unsent).toHaveAttribute("data-outcome", "failed");
    await unsent.getByTestId("forum-outcome-retry").click();
    await expect(unsent).toHaveCount(0);
    const landed = post(page, "An example post that failed");
    await expect(landed).toBeVisible();
    await expect(landed.getByTestId("forum-outcome-badge")).toHaveAttribute("data-outcome", "local");

    // A new reply reports too.
    await go(page, "#/");
    await openBoard(page);
    await openQuestion(page);
    await page.getByTestId("forum-compose-reply-button").click();
    await page.getByTestId("compose-text-input").fill("A reply that reports its outcome");
    await page.getByTestId("compose-send-button").click();
    await expect(reply(page, "A reply that reports its outcome").getByTestId("forum-outcome-badge").first()).toHaveAttribute(
      "data-outcome",
      "local",
    );
    await chip.click();
    await expect(panel.locator('[data-action="reply"][data-outcome="local"]').first()).toBeVisible();
    expect(panics).toEqual([]);
  });

  test("About shows a comparable build identity and copies it", async ({ page }) => {
    const panics = panicsOf(page);
    await home(page);
    await page.getByTestId("status-bar-about").click();
    const modal = page.getByTestId("about-modal");
    await expect(modal).toBeVisible();
    await expect(page.getByTestId("about-identity")).toHaveText(/^FreeTalk \S+ built \S+ · web \S+ · room \S+ · delegate \S+ · index p\d+ \S+$/);
    await expect(page.getByTestId("about-web-app")).toHaveText("Dr6q4B1SQYXSzMNdf8Z9pjqZayagAVQuBwNeDcCYF243");
    await expect(page.getByTestId("about-board-index")).toHaveText(/^protocol \d+ · \S+$/);
    await captureClipboardWrites(page);
    await page.getByTestId("about-copy").click();
    const copied = (await clipboardWrites(page)).at(-1)!;
    expect(copied.split("\n")[0]).toBe(await page.getByTestId("about-identity").textContent());
    expect(copied).toContain("board index protocol");
    await page.getByTestId("about-close").click();
    await expect(modal).toHaveCount(0);
    expect(panics).toEqual([]);
  });

  test("the sample board lists mentions and followed posts, not every post, and finds its search word", async ({ page }) => {
    const panics = panicsOf(page);
    await home(page);
    const inject = page.getByTestId("inject-sample-board-button");
    test.skip((await inject.count()) === 0, "debug builds only");
    await inject.click();
    await expect(page.getByTestId("forum-posts-view")).toBeVisible();
    await expect(page.getByTestId("board-sync-chip")).toHaveAttribute("data-state", /local|error/);
    await go(page, "#/notifications");
    const items = page
      .getByTestId("notifications-list")
      .locator('[data-testid^="notification-item-"]', { hasText: "Sample board" });
    // Mentions & replies (the default): the mention, not every new post.
    await expect(items.locator('xpath=self::*[@data-reason="mention"]')).toHaveCount(1);
    await expect(items.locator('xpath=self::*[@data-reason="new"]')).toHaveCount(0);
    await go(page, "#/search");
    await page.getByTestId("forum-search-input").fill("zeppelin");
    const results = page.getByTestId("forum-search-results").locator('[data-testid^="forum-search-result-"]');
    await expect(results.filter({ hasText: "Re: Welcome to the sample board" })).toHaveCount(1);
    expect(panics).toEqual([]);
  });
});
