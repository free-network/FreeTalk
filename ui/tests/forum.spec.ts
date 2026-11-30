import { test, expect, Page } from "@playwright/test";
import { panicsOf } from "./example-room";
import { callRiverTest } from "./river-test";

// FreeTalk's forum on the example data's "Team Chat Room": root categories
// Announcements and Development, Contracts nested in Development, a titled
// post in each, and a three-deep reply thread under the Contracts post.

const BOARD = "Team Chat Room";
const QUESTION = "Why does a comment change my contract key?";

async function openBoard(page: Page): Promise<string> {
  await page.goto("/");
  // Not waitForApp, which leaves the front page for River's room list.
  await expect(page.getByTestId("forum-home")).toBeVisible({ timeout: 30_000 });
  const item = page.getByTestId("front-page-board-list").locator('[data-testid^="board-item-"]', { hasText: BOARD });
  await expect(item).toHaveCount(1);
  const testid = (await item.getAttribute("data-testid"))!;
  await item.click();
  const id = testid.slice("board-item-".length);
  await expect(page).toHaveURL(new RegExp(`#/board/${id}$`));
  await expect(page.getByTestId("forum-posts-view")).toBeVisible();
  return id;
}

function category(page: Page, name: string) {
  return page.getByTestId("category-list").locator('[data-testid^="category-item-"]', { hasText: name });
}

function post(page: Page, title: string) {
  return page.getByTestId("post-list").locator('[data-testid^="forum-post-item-"]', { hasText: title });
}

test.describe("Forum", () => {
  // Wide enough for the top bar's inline links; the forum has no mobile-only views.
  test.use({ viewport: { width: 1280, height: 900 } });

  test("a board shows its categories, a category its posts, a post its reply thread", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await openBoard(page);

    await expect(page.getByTestId("forum-top-bar")).toBeVisible();
    await expect(category(page, "Announcements")).toHaveCount(1);
    await expect(category(page, "Development")).toHaveCount(1);
    // (Its parent's row links it, so match the rows' names.)
    await expect(
      page.getByTestId("category-list").locator('[data-testid^="category-item-"] h3', { hasText: /^Contracts$/ }),
      "a nested category is not at the root",
    ).toHaveCount(0);
    await expect(post(page, "Show your setup"), "an uncategorised post is at the root").toHaveCount(1);
    await expect(post(page, QUESTION), "a categorised post is not").toHaveCount(0);

    await category(page, "Development").click();
    await expect(page).toHaveURL(new RegExp(`#/board/${board}/category/[^/]+$`));
    await expect(page.getByTestId("forum-breadcrumbs")).toContainText("Development");
    await expect(category(page, "Contracts"), "the subcategory").toHaveCount(1);
    await expect(post(page, "Running the UI without a node")).toHaveCount(1);

    await category(page, "Contracts").click();
    await expect(page.getByTestId("forum-breadcrumbs")).toContainText("Development");
    await expect(page.getByTestId("forum-breadcrumbs")).toContainText("Contracts");
    await post(page, QUESTION).click();

    await expect(page).toHaveURL(new RegExp(`#/board/${board}/post/[^/]+$`));
    const view = page.getByTestId("forum-post-view");
    await expect(view.locator('[data-testid^="forum-post-item-"]')).toContainText(QUESTION);
    const replies = view.locator('[data-testid^="forum-reply-item-"]');
    await expect(replies).toHaveCount(3);
    // Threaded: each reply nests inside the one it answers.
    const answer = replies.first();
    await expect(answer).toContainText("The WASM embeds panic locations");
    await expect(answer.locator('[data-testid^="forum-reply-item-"]')).toHaveCount(2);
    const followUp = answer.locator('[data-testid^="forum-reply-item-"]').first();
    await expect(followUp).toContainText("So every such change needs a migration entry?");
    await expect(followUp.locator('[data-testid^="forum-reply-item-"]')).toContainText("cargo make add-migration");

    expect(panics).toEqual([]);
  });

  test("a titled post composed in a category lands in that category", async ({ page }) => {
    const panics = panicsOf(page);
    await openBoard(page);
    await category(page, "Announcements").click();
    await expect(page.getByTestId("forum-breadcrumbs")).toContainText("Announcements");

    await page.getByTestId("compose-post-button").click();
    const modal = page.getByTestId("compose-modal");
    await expect(modal).toBeVisible();
    await expect(modal).toContainText("New post in Announcements");
    const send = page.getByTestId("compose-send-button");
    await expect(send, "nothing to send yet").toBeDisabled();

    const title = "Forum spec post";
    const text = "Composed by forum.spec.ts.";
    await page.getByTestId("compose-title-input").fill(title);
    await page.getByTestId("compose-text-input").fill(text);
    await expect(send).toBeEnabled();
    await send.click();

    // no-sync: the chat delegate fails at once and the local key signs, so
    // the post commits to the board.
    await expect(modal, "the composer closes on send").toHaveCount(0);
    const card = post(page, title);
    await expect(card).toHaveCount(1);
    await expect(card).toContainText(text);
    await expect.poll(() => callRiverTest(page, "roomMessageCount", text), { message: "one signed message" }).toBe(1);

    // It is in Announcements only: not at the board root.
    await page.getByTestId("forum-breadcrumbs").getByTestId("forum-breadcrumb-board").click();
    await expect(category(page, "Announcements")).toHaveCount(1);
    await expect(post(page, title)).toHaveCount(0);

    expect(panics).toEqual([]);
  });
});
