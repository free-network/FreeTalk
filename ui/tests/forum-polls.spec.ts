import { test, expect, Page, Locator } from "@playwright/test";
import { panicsOf } from "./example-room";

// FreeTalk phase 4 (ui/src/components/forum/{polls,poll_view}.rs): polls are
// threads and replies of their own content type; votes and the poll author's
// edits and closes are room records too.
//
// Runs on the sample board (debug builds only: "Inject sample board"), whose
// General chat holds forum_fixture::add_example_polls: a poll in every
// state. You own the board and author the closed and the edited poll.

const SINGLE = "Poll: which editor do you use?";
const MULTI = "Poll: where do you run a node?";
const CLOSED = "Poll: name the next release (closed)";
const EDITED = "Poll: meetup day (edited before any vote)";
const IGNORED_EDIT = "Poll: logo colour (edit after a vote ignored)";
const HIDDEN = "Poll: favourite feature (results after voting)";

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

async function openGeneral(page: Page, board: string) {
  await go(page, `#/board/${board}`);
  await expect(page.getByTestId("forum-posts-view")).toBeVisible();
  await category(page, "General chat").click();
  await expect(page.getByTestId("forum-category-header")).toContainText("General chat");
}

/** Opens a poll thread and returns the thread's own poll (not a reply's). */
async function openPoll(page: Page, board: string, title: string): Promise<Locator> {
  await openGeneral(page, board);
  await thread(page, title).click();
  const view = page.getByTestId("forum-post-view");
  await expect(view).toBeVisible();
  return view.locator('[data-testid^="forum-post-item-"]').getByTestId("poll");
}

test.describe("Forum polls", () => {
  test("thread rows mark polls, closed ones too", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await openGeneral(page, board);
    for (const t of [SINGLE, MULTI, EDITED, IGNORED_EDIT, HIDDEN]) {
      await expect(thread(page, t).getByTestId("forum-thread-poll-badge")).toHaveAttribute("data-closed", "false");
    }
    await expect(thread(page, CLOSED).getByTestId("forum-thread-poll-badge")).toHaveAttribute("data-closed", "true");
    // River's history shows none of the poll records.
    await go(page, `#/board/${board}/events`);
    await expect(page.getByText("Unsupported message type")).toHaveCount(0);
    expect(panics).toEqual([]);
  });

  test("vote, change the vote and withdraw it on a single-choice poll", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    const poll = await openPoll(page, board, SINGLE);
    await expect(poll).toHaveAttribute("data-multi", "false");
    await expect(poll.getByTestId("poll-kind")).toHaveText("Choose one");
    // B's changed vote counts once, for Helix.
    await expect(poll.getByTestId("poll-count-0")).toHaveText("0 · 0%");
    await expect(poll.getByTestId("poll-count-2")).toHaveText("2 · 67%");
    await expect(poll.getByTestId("poll-count-3")).toHaveText("1 · 33%");
    await expect(poll.getByTestId("poll-total")).toContainText("3 voters");
    await expect(poll.getByTestId("poll-public-note")).toContainText("Votes are readable by everyone");

    const vote = poll.getByTestId("poll-vote-button");
    await expect(vote).toBeDisabled();
    await poll.getByTestId("poll-choice-0").check();
    await expect(vote).toBeEnabled();
    await vote.click();
    await expect(poll.getByTestId("poll-option-0")).toHaveAttribute("data-mine", "true");
    await expect(poll.getByTestId("poll-count-0")).toHaveText("1 · 25%");
    await expect(poll.getByTestId("poll-total")).toContainText("4 voters");
    await expect(vote).toHaveText("Change vote");

    // Change it: the newer vote supersedes.
    await poll.getByTestId("poll-choice-3").check();
    await vote.click();
    await expect(poll.getByTestId("poll-option-3")).toHaveAttribute("data-mine", "true");
    await expect(poll.getByTestId("poll-option-0")).toHaveAttribute("data-mine", "false");
    await expect(poll.getByTestId("poll-count-0")).toHaveText("0 · 0%");
    await expect(poll.getByTestId("poll-count-3")).toHaveText("2 · 50%");

    await poll.getByTestId("poll-withdraw-button").click();
    await expect(poll.getByTestId("poll-total")).toContainText("3 voters");
    await expect(poll.getByTestId("poll-withdraw-button")).toHaveCount(0);
    expect(panics).toEqual([]);
  });

  test("a reply poll with ten options sits in the thread", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await openPoll(page, board, SINGLE);
    const reply = page.getByTestId("forum-reply-list").getByTestId("poll");
    await expect(reply).toHaveCount(1);
    await expect(reply.getByTestId("poll-options").locator("li")).toHaveCount(10);
    await expect(reply.getByTestId("poll-count-9")).toHaveText("1 · 100%");
    expect(panics).toEqual([]);
  });

  test("a multiple-choice poll shows your vote and ignores a vote for a missing option", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    const poll = await openPoll(page, board, MULTI);
    await expect(poll).toHaveAttribute("data-multi", "true");
    await expect(poll.getByTestId("poll-option-0")).toHaveAttribute("data-mine", "true");
    await expect(poll.getByTestId("poll-option-1")).toHaveAttribute("data-mine", "true");
    await expect(poll.getByTestId("poll-count-1")).toHaveText("2 · 100%");
    await expect(poll.getByTestId("poll-ignored-votes")).toContainText("1 vote for options this poll does not have");
    // Add a third choice.
    await poll.getByTestId("poll-choice-3").check();
    await poll.getByTestId("poll-vote-button").click();
    await expect(poll.getByTestId("poll-option-3")).toHaveAttribute("data-mine", "true");
    await expect(poll.getByTestId("poll-count-3")).toHaveText("2 · 100%");
    expect(panics).toEqual([]);
  });

  test("a closed poll counts its frontier and takes no votes", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    const poll = await openPoll(page, board, CLOSED);
    await expect(poll).toHaveAttribute("data-closed", "true");
    await expect(poll.getByTestId("poll-closed-badge")).toBeVisible();
    await expect(poll.getByTestId("poll-count-0")).toHaveText("2 · 67%");
    await expect(poll.getByTestId("poll-count-1")).toHaveText("1 · 33%");
    await expect(poll.getByTestId("poll-late-note")).toContainText("1 vote outside the close");
    await expect(poll.locator('[data-testid^="poll-choice-"]')).toHaveCount(0);
    await expect(poll.getByTestId("poll-vote-button")).toHaveCount(0);
    await expect(poll.getByTestId("poll-close-button")).toHaveCount(0);
    expect(panics).toEqual([]);
  });

  test("an edit before any vote counts; one after a vote is ignored", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    let poll = await openPoll(page, board, EDITED);
    await expect(poll.getByTestId("poll-edited-badge")).toBeVisible();
    await expect(poll.getByTestId("poll-option-text")).toHaveText(["Friday", "Saturday", "Sunday"]);
    await expect(poll.getByTestId("poll-count-1")).toHaveText("1 · 100%");
    // A vote counts now: no editing, and River's edit is never offered.
    await expect(poll.getByTestId("poll-edit-button")).toHaveCount(0);
    await expect(page.getByTestId("forum-post-view").getByTestId("forum-edit-button")).toHaveCount(0);

    poll = await openPoll(page, board, IGNORED_EDIT);
    await expect(poll.getByTestId("poll-edited-badge")).toHaveCount(0);
    await expect(poll.getByTestId("poll-option-text")).toHaveText(["Blue", "Green"]);
    await expect(poll.getByTestId("poll-ignored-edits")).toContainText("1 edit by its author ignored");
    expect(panics).toEqual([]);
  });

  test("results stay hidden until you vote, and the page says votes are public", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    const poll = await openPoll(page, board, HIDDEN);
    await expect(poll).toHaveAttribute("data-results-visible", "false");
    await expect(poll.locator('[data-testid^="poll-count-"]')).toHaveCount(0);
    await expect(poll.getByTestId("poll-total")).toHaveText("Results show once you vote.");
    await expect(poll.getByTestId("poll-public-note")).toContainText("a courtesy only");
    await poll.getByTestId("poll-choice-0").check();
    await poll.getByTestId("poll-vote-button").click();
    await expect(poll).toHaveAttribute("data-results-visible", "true");
    await expect(poll.getByTestId("poll-count-1")).toHaveText("2 · 67%");
    expect(panics).toEqual([]);
  });

  test("create a poll in the composer, edit it before a vote, then close it", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await openGeneral(page, board);
    await page.getByTestId("compose-post-button").click();
    const modal = page.getByTestId("compose-modal");
    await modal.getByTestId("compose-title-input").fill("Poll from the e2e spec");
    await modal.getByTestId("compose-text-input").fill("Which test runner?");
    await modal.getByTestId("compose-poll-toggle").click();
    await expect(modal.getByTestId("compose-poll-public-note")).toContainText("Votes are readable");
    const send = modal.getByTestId("compose-send-button");
    await expect(send).toHaveText("Send Poll");
    await expect(send).toBeDisabled();
    await expect(modal.getByTestId("compose-poll-invalid")).toHaveText("Fill in or remove the empty option.");
    // Up to ten options, then the button stops.
    const add = modal.getByTestId("compose-poll-add-option");
    for (let i = 2; i < 10; i++) await add.click();
    await expect(modal.locator('[data-testid^="compose-poll-option-"]')).toHaveCount(10);
    await expect(add).toBeDisabled();
    for (let i = 9; i >= 3; i--) await modal.getByTestId(`compose-poll-remove-option-${i}`).click();
    await modal.getByTestId("compose-poll-option-0").fill("Playwright");
    await modal.getByTestId("compose-poll-option-1").fill("Cypress");
    await modal.getByTestId("compose-poll-option-2").fill("Playwright");
    await expect(modal.getByTestId("compose-poll-invalid")).toHaveText("Two options are the same.");
    await modal.getByTestId("compose-poll-option-2").fill("Selenium");
    await modal.getByTestId("compose-poll-multi").check();
    await expect(send).toBeEnabled();
    await send.click();
    await expect(modal).toHaveCount(0);
    await expect(thread(page, "Poll from the e2e spec").getByTestId("forum-thread-poll-badge")).toBeVisible();

    await thread(page, "Poll from the e2e spec").click();
    const poll = page.getByTestId("forum-post-view").locator('[data-testid^="forum-post-item-"]').getByTestId("poll");
    await expect(poll.getByTestId("poll-option-text")).toHaveText(["Playwright", "Cypress", "Selenium"]);
    await expect(poll).toHaveAttribute("data-multi", "true");

    // Edit before any vote.
    await poll.getByTestId("poll-edit-button").click();
    const editor = page.getByTestId("poll-editor");
    await editor.getByTestId("poll-editor-option-2").fill("WebdriverIO");
    await editor.getByTestId("poll-editor-save").click();
    await expect(editor).toHaveCount(0);
    await expect(poll.getByTestId("poll-option-text")).toHaveText(["Playwright", "Cypress", "WebdriverIO"]);
    await expect(poll.getByTestId("poll-edited-badge")).toBeVisible();

    // Vote: editing is gone. Close it.
    await poll.getByTestId("poll-choice-0").check();
    await poll.getByTestId("poll-vote-button").click();
    await expect(poll.getByTestId("poll-count-0")).toHaveText("1 · 100%");
    await expect(poll.getByTestId("poll-edit-button")).toHaveCount(0);
    await poll.getByTestId("poll-close-button").click();
    await poll.getByTestId("poll-close-confirm").click();
    await expect(poll).toHaveAttribute("data-closed", "true");
    await expect(poll.getByTestId("poll-count-0")).toHaveText("1 · 100%");
    await expect(poll.locator('[data-testid^="poll-choice-"]')).toHaveCount(0);
    expect(panics).toEqual([]);
  });

  test("a poll as a reply", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await openPoll(page, board, MULTI);
    await page.getByTestId("forum-compose-reply-button").click();
    const modal = page.getByTestId("compose-modal");
    await modal.getByTestId("compose-text-input").fill("Reply poll: how many nodes?");
    await modal.getByTestId("compose-poll-toggle").click();
    await modal.getByTestId("compose-poll-option-0").fill("One");
    await modal.getByTestId("compose-poll-option-1").fill("More");
    await modal.getByTestId("compose-poll-hide-results").check();
    await modal.getByTestId("compose-send-button").click();
    await expect(modal).toHaveCount(0);
    const reply = page
      .getByTestId("forum-reply-list")
      .locator('[data-testid^="forum-reply-item-"]', { hasText: "Reply poll: how many nodes?" })
      .getByTestId("poll");
    // You wrote it: you see its (empty) results.
    await expect(reply).toHaveAttribute("data-results-visible", "true");
    await expect(reply.getByTestId("poll-hide-badge")).toBeVisible();
    expect(panics).toEqual([]);
  });
});
