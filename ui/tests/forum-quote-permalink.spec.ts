import { test, expect, Page, Locator } from "@playwright/test";
import { panicsOf } from "./example-room";
import { callRiverTest } from "./river-test";
import { captureClipboardWrites, clipboardWrites } from "./clipboard";

// FreeTalk phase 1a: permalinks, quote and multi-quote, the composer's
// markdown toolbar and preview, capped headings, inert hostile markdown, and
// a post's signed edit history (ui/src/components/forum/{permalink,quote,
// markdown_toolbar,render,edit_history}.rs).
//
// The example data's "Team Chat Room" (every example build) carries a reply
// thread; the sample board (debug builds only, "Inject sample board") carries
// quotes, a permalink, a twice-edited post and hostile markdown.

const BOARD = "Team Chat Room";
const QUESTION = "Why does a comment change my contract key?";

async function openBoard(page: Page): Promise<string> {
  await page.goto("/");
  await expect(page.getByTestId("forum-home")).toBeVisible({ timeout: 30_000 });
  const item = page.getByTestId("front-page-board-list").locator('[data-testid^="board-item-"]', { hasText: BOARD });
  await expect(item).toHaveCount(1);
  const testid = (await item.getAttribute("data-testid"))!;
  await item.click();
  await expect(page.getByTestId("forum-posts-view")).toBeVisible();
  return testid.slice("board-item-".length);
}

function category(page: Page, name: string) {
  return page.getByTestId("category-list").locator('[data-testid^="category-item-"]', { hasText: name });
}

function post(page: Page, title: string) {
  return page.getByTestId("post-list").locator('[data-testid^="forum-post-item-"]', { hasText: title });
}

/** The id at the end of an element's `<prefix><id>` testid. */
async function idOf(el: Locator, prefix: string): Promise<string> {
  const testid = (await el.getAttribute("data-testid"))!;
  return testid.slice(prefix.length);
}

/** A card's own hover-menu button (not one of its nested replies'). */
async function menuButton(card: Locator, testid: string): Promise<Locator> {
  // A reply item also holds its replies: hover its own row, not their middle.
  const own = (await card.evaluate((e) => e.classList.contains("group"))) ? card : card.locator(":scope > div.group");
  await own.hover();
  const button = own.getByTestId(testid).first();
  await expect(button).toBeVisible();
  return button;
}

/** Open the Team Chat Room's question; returns [board, post]. */
async function openQuestion(page: Page): Promise<[string, string]> {
  const board = await openBoard(page);
  await category(page, "Development").click();
  await category(page, "Contracts").click();
  await post(page, QUESTION).click();
  await expect(page).toHaveURL(new RegExp(`#/board/${board}/post/[^/]+$`));
  const postId = /\/post\/([^/]+)$/.exec(page.url())![1];
  return [board, postId];
}

async function injectSampleBoard(page: Page): Promise<string> {
  await page.goto("/");
  await expect(page.getByTestId("forum-home")).toBeVisible({ timeout: 30_000 });
  const inject = page.getByTestId("inject-sample-board-button");
  // Release builds (the suite's default) have no sample board.
  test.skip((await inject.count()) === 0, "debug builds only");
  await inject.click();
  await expect(page.getByTestId("forum-posts-view")).toBeVisible();
  return /#\/board\/([^/]+)$/.exec(page.url())![1];
}

/** The sample board's thread under Bob's question (General chat > Help). */
async function openSampleQuestion(page: Page) {
  await category(page, "General chat").click();
  await category(page, "Help").click();
  await post(page, "How do I run the UI without a node?").click();
  await expect(page.getByTestId("forum-post-view")).toBeVisible();
}

function reply(page: Page, text: string) {
  // The innermost reply item holding `text` (an item also holds its replies).
  return page
    .getByTestId("forum-post-view")
    .locator('[data-testid^="forum-reply-item-"]', { hasText: text })
    .last();
}

test.describe("Forum permalinks, quotes, markdown and edit history", () => {
  // Each project's own viewport: on a phone the hover menu is always shown.

  test("a reply's permalink opens its post scrolled to the highlighted reply, and copies as a share link", async ({ page }) => {
    const panics = panicsOf(page);
    const [board, postId] = await openQuestion(page);
    const target = reply(page, "cargo make add-migration");
    const replyId = await idOf(target, "forum-reply-item-");

    await captureClipboardWrites(page);
    await (await menuButton(target, "forum-copy-link-button")).click();
    const copied = (await clipboardWrites(page)).at(-1)!;
    expect(copied).toMatch(/^https:\/\/freenet\.org\/open#[1-9A-HJ-NP-Za-km-z]+\//);
    expect(copied.endsWith(`#/board/${board}/post/${postId}/reply/${replyId}`)).toBe(true);

    // Followed from elsewhere (the board root), the post opens with the reply
    // in view and marked, only that one. (In page: the example data's
    // message ids change with every load.)
    await page.getByTestId("forum-post-back").click();
    await expect(page.getByTestId("forum-post-view")).toHaveCount(0);
    await page.evaluate((h) => {
      location.hash = h;
    }, `#/board/${board}/post/${postId}/reply/${replyId}`);
    await expect(page.getByTestId("forum-post-view")).toBeVisible({ timeout: 30_000 });
    const marked = page.locator('[data-permalink-target="true"]');
    await expect(marked).toHaveCount(1);
    await expect(page.getByTestId(`forum-reply-item-${replyId}`).locator('[data-permalink-target="true"]').first()).toBeVisible();
    await expect(marked).toBeInViewport();
    await expect(marked).toContainText("cargo make add-migration");
    expect(panics).toEqual([]);
  });

  test("a public board's permalink opens the read-only view at the post and highlights the reply", async ({ page }) => {
    const panics = panicsOf(page);
    await page.goto("/");
    await page.waitForFunction(() => typeof (window as any).__riverTest?.viewableRoomKey === "function", undefined, {
      timeout: 30_000,
    });
    const key = await callRiverTest(page, "viewableRoomKey", "public");
    // Not waitForApp: it switches a public board to River's chat view.
    await page.goto(`/?room=${key}`);
    const view = page.getByTestId("public-board");
    await expect(view).toBeVisible({ timeout: 30_000 });

    // A post with a reply, opened in the read-only view.
    const posts = view.getByTestId("public-post-list").locator('[data-testid^="forum-post-item-"]');
    await expect(posts.first()).toBeVisible();
    let postId = "";
    let replyId = "";
    const count = await posts.count();
    for (let i = 0; i < count && !replyId; i++) {
      await posts.nth(i).click();
      await expect(view.getByTestId("public-post-back")).toBeVisible();
      const replies = view.locator('[data-testid^="forum-reply-item-"]');
      if ((await replies.count()) > 0) {
        postId = await idOf(view.locator('[data-testid^="forum-post-item-"]').first(), "forum-post-item-");
        replyId = await idOf(replies.last(), "forum-reply-item-");
      } else {
        await view.getByTestId("public-post-back").click();
      }
    }
    expect(replyId, "the public fixture has a reply thread").not.toBe("");

    // A visitor's copied link opens the read-only view.
    await captureClipboardWrites(page);
    const card = view.getByTestId(`forum-reply-item-${replyId}`);
    await (await menuButton(card, "forum-copy-link-button")).click();
    const copied = (await clipboardWrites(page)).at(-1)!;
    expect(copied).toContain(`/?room=${key}#/board/${key}/post/${postId}/reply/${replyId}`);
    // A visitor has nothing else to do here.
    await expect(card.getByTestId("forum-quote-button")).toHaveCount(0);

    // Opened from that link (in page: the fixture's message ids change with
    // every load), the view starts at the post with the reply marked.
    await view.getByTestId("public-board-close").click();
    await expect(view).toHaveCount(0);
    await page.evaluate((url) => history.replaceState(null, "", url), `/?room=${key}#/board/${key}/post/${postId}/reply/${replyId}`);
    await callRiverTest(page, "viewShortLink", key);
    await expect(view).toBeVisible({ timeout: 30_000 });
    await expect(view.getByTestId("public-post-back")).toBeVisible();
    const marked = view.locator('[data-permalink-target="true"]');
    await expect(marked).toHaveCount(1);
    await expect(view.getByTestId(`forum-reply-item-${replyId}`).locator('[data-permalink-target="true"]').first()).toBeVisible();
    await expect(marked).toBeInViewport();
    expect(panics).toEqual([]);
  });

  test("a member opening a public-board permalink lands on the post in their own board", async ({ page }) => {
    const panics = panicsOf(page);
    const [board, postId] = await openQuestion(page);
    const replyId = await idOf(reply(page, "cargo make add-migration"), "forum-reply-item-");
    // The ?room= link of a board you belong to switches to your own board
    // and keeps the place the fragment names.
    await page.getByTestId("forum-post-back").click();
    await page.evaluate((url) => history.replaceState(null, "", url), `/?room=${board}#/board/${board}/post/${postId}/reply/${replyId}`);
    await callRiverTest(page, "viewShortLink", board);
    await expect(page).not.toHaveURL(/room=/, { timeout: 30_000 });
    await expect(page).toHaveURL(new RegExp(`#/board/${board}/post/${postId}/reply/${replyId}$`));
    await expect(page.getByTestId("forum-post-view")).toBeVisible();
    await expect(page.locator('[data-permalink-target="true"]')).toContainText("cargo make add-migration");
    expect(panics).toEqual([]);
  });

  test("the toolbar formats the selection and the preview renders like a post, headings capped", async ({ page }) => {
    const panics = panicsOf(page);
    await openBoard(page);
    await page.getByTestId("compose-post-button").click();
    const input = page.getByTestId("compose-text-input");
    await expect(input).toBeVisible();

    const cases: [string, string][] = [
      ["bold", "**word**"],
      ["italic", "_word_"],
      ["code", "`word`"],
      ["link", "[word](https://)"],
      ["quote", "> word"],
      ["list", "- word"],
      ["heading", "### word"],
    ];
    for (const [name, expected] of cases) {
      await input.fill("word");
      await input.selectText();
      await page.getByTestId(`compose-toolbar-${name}`).click();
      await expect(input, name).toHaveValue(expected);
    }
    // Nothing selected: a placeholder, selected so typing replaces it.
    await input.fill("");
    await page.getByTestId("compose-toolbar-bold").click();
    await expect(input).toHaveValue("**bold text**");
    await page.keyboard.type("strong");
    await expect(input).toHaveValue("**strong**");

    await input.fill("# Big\n\n**b** _i_ `c`\n\n> q\n\n- li\n\n<img src=x onerror=\"window.__freetalkXss=9\">");
    await page.getByTestId("compose-preview-tab").click();
    const preview = page.getByTestId("compose-preview");
    await expect(preview).toBeVisible();
    await expect(input).toBeHidden();
    await expect(page.getByTestId("compose-toolbar")).toHaveCount(0);
    for (const tag of ["h3", "strong", "em", "code", "blockquote", "li"]) {
      await expect(preview.locator(tag), tag).toHaveCount(1);
    }
    await expect(preview.locator("h1, h2, img")).toHaveCount(0);
    expect(await page.evaluate(() => (window as any).__freetalkXss)).toBeUndefined();
    await page.getByTestId("compose-write-tab").click();
    await expect(input).toBeVisible();
    await expect(input).toHaveValue(/^# Big/);
    expect(panics).toEqual([]);
  });

  test("quotes, a multi-quote and a permalink in the sample board's thread", async ({ page }) => {
    const panics = panicsOf(page);
    await injectSampleBoard(page);
    await openSampleQuestion(page);

    // The sample quote and multi-quote render as blockquotes naming authors.
    const quoted = reply(page, "Thanks, that worked for me too.");
    await expect(quoted.locator("blockquote").first()).toContainText("Alice Admin wrote");
    const multi = reply(page, "Summing this thread up for the FAQ.");
    await expect(multi.locator("blockquote")).toHaveCount(2);
    await expect(multi.locator("blockquote").first()).toContainText("Carol Writer wrote");
    await expect(multi.locator("blockquote").last()).toContainText("Bob Builder wrote");

    // A quote's "wrote" link opens the quoted reply in place, highlighted.
    // Alice's answer: the item holding her text but none of the later
    // replies that quote it.
    const answerItem = page
      .getByTestId("forum-post-view")
      .locator('[data-testid^="forum-reply-item-"]', { hasText: "serves it offline" })
      .filter({ hasNotText: "Thanks, that worked" })
      .filter({ hasNotText: "Summing this thread up" });
    await expect(answerItem).toHaveCount(1);
    const answerId = await idOf(answerItem, "forum-reply-item-");
    await quoted.locator("blockquote a", { hasText: "wrote" }).click();
    await expect(page).toHaveURL(new RegExp(`/reply/${answerId}$`));
    await expect(page.locator('[data-permalink-target="true"]')).toHaveCount(1);
    await expect(page.locator('[data-permalink-target="true"]')).toContainText("serves it offline");
    expect(page.context().pages()).toHaveLength(1);

    // Quote a reply: the composer opens replying to it, with the quote.
    const followUp = page
      .getByTestId("forum-post-view")
      .locator('[data-testid^="forum-reply-item-"]', { hasText: "Does that need Tailwind built first?" })
      .filter({ hasNotText: "Summing this thread up" })
      .filter({ hasNotText: "Thanks, that worked" })
      .last();
    await (await menuButton(followUp, "forum-quote-button")).click();
    const modal = page.getByTestId("compose-modal");
    await expect(modal).toBeVisible();
    await expect(modal).toContainText("Reply to Carol Writer");
    const input = page.getByTestId("compose-text-input");
    await expect(input).toHaveValue(/^> \*\*Carol Writer\*\* \[wrote\]\(#\/board\/[^)]+\/reply\/[^)]+\):\n> Does that need Tailwind built first\?\n\n$/);
    await input.press("End");
    await input.pressSequentially("Quoted by the spec.");
    await page.getByTestId("compose-send-button").click();
    await expect(modal).toHaveCount(0);
    const sent = reply(page, "Quoted by the spec.");
    await expect(sent.locator("blockquote")).toContainText("Carol Writer wrote");

    // Quote only the selected words.
    const fix = page
      .getByTestId("forum-post-view")
      .locator('[data-testid^="forum-reply-item-"]', { hasText: "Yes: cd ui && npm run build:css once." })
      .filter({ hasNotText: "Summing this thread up" })
      .last();
    await fix.locator("[data-forum-body] code").first().evaluate((code) => {
      const range = document.createRange();
      range.selectNodeContents(code);
      const sel = window.getSelection()!;
      sel.removeAllRanges();
      sel.addRange(range);
    });
    await (await menuButton(fix, "forum-quote-button")).click();
    await expect(input).toHaveValue(/^> \*\*Bob Builder\*\* \[wrote\]\([^)]+\):\n> cd ui && npm run build:css\n\n$/);
    // A closed composer keeps its draft; start the multi-quote from empty.
    await input.fill("");
    await page.getByTestId("compose-close-button").click();

    // Multi-quote: collect two, then reply with both.
    const answer = answerItem;
    await (await menuButton(answer, "forum-multiquote-button")).click();
    await expect(answer.getByTestId("forum-multiquote-button").first()).toHaveAttribute("data-selected", "true");
    await (await menuButton(fix, "forum-multiquote-button")).click();
    await expect(page.getByTestId("multi-quote-count")).toContainText("2 quotes selected");
    await page.getByTestId("multi-quote-insert").click();
    await expect(modal).toBeVisible();
    await expect(modal).toContainText("Reply to Post");
    const value = await input.inputValue();
    expect(value.match(/\[wrote\]\(#\/board\//g)).toHaveLength(2);
    expect(value.indexOf("Alice Admin")).toBeLessThan(value.indexOf("Bob Builder"));
    await expect(page.getByTestId("multi-quote-bar")).toHaveCount(0);
    expect(panics).toEqual([]);
  });

  test("the sample board's permalink post opens the reply it names", async ({ page }) => {
    const panics = panicsOf(page);
    await injectSampleBoard(page);
    await category(page, "News (example)").click();
    await post(page, "Where to start").click();
    await page.getByTestId("forum-post-view").locator("a", { hasText: "Bob's answer about Tailwind" }).click();
    await expect(page).toHaveURL(/\/post\/[^/]+\/reply\/[^/]+$/);
    const marked = page.locator('[data-permalink-target="true"]');
    await expect(marked).toContainText("npm run build:css");
    await expect(marked).toBeInViewport();
    expect(panics).toEqual([]);
  });

  test("a twice-edited post shows its signed versions", async ({ page }) => {
    const panics = panicsOf(page);
    await injectSampleBoard(page);
    await post(page, "Edited notes").click();
    const card = page.getByTestId("forum-post-view").locator('[data-testid^="forum-post-item-"]');
    await expect(card).toContainText("Version three");
    await (await menuButton(card, "forum-history-button")).click();
    const modal = page.getByTestId("edit-history-modal");
    await expect(modal).toBeVisible();
    await expect(modal.locator('[data-testid^="edit-history-item-"]')).toHaveCount(3);
    // Newest first.
    await expect(modal.locator('[data-testid^="edit-history-item-"]').first()).toHaveAttribute("data-testid", "edit-history-item-2");
    await expect(modal.getByTestId("edit-history-item-0")).toContainText("Original");
    await expect(modal.getByTestId("edit-history-item-0")).toContainText("Draft notes");
    await expect(modal.getByTestId("edit-history-item-0")).toContainText("Version one.");
    await expect(modal.getByTestId("edit-history-item-1")).toContainText("Version two");
    await expect(modal.getByTestId("edit-history-item-2")).toContainText("Edited notes");
    await expect(modal.getByTestId("edit-history-item-2").locator("strong")).toHaveText("bold");
    for (const i of [0, 1, 2]) {
      await expect(modal.getByTestId(`edit-history-signature-${i}`)).toHaveAttribute("data-verified", "true");
    }
    await modal.getByTestId("edit-history-close").click();
    await expect(modal).toHaveCount(0);
    // The "(edited)" label opens it too.
    await card.getByTestId("forum-edited-label").click();
    await expect(modal).toBeVisible();
    await expect(modal.getByTestId("edit-history-close"), "focus moves into the dialog").toBeFocused();
    await page.keyboard.press("Escape");
    await expect(modal).toHaveCount(0);
    expect(panics).toEqual([]);
  });

  test("markdown renders every toolbar construct and hostile markdown stays inert", async ({ page }) => {
    const panics = panicsOf(page);
    await injectSampleBoard(page);
    await category(page, "General chat").click();

    await post(page, "Markdown showcase").click();
    const body = page.getByTestId("forum-post-view").locator('[data-testid^="forum-post-item-"] [data-forum-body]');
    for (const tag of ["strong", "em", "code", "a", "blockquote", "li", "h3", "pre"]) {
      await expect(body.locator(tag).first(), tag).toBeVisible();
    }
    await expect(body.locator("h1, h2")).toHaveCount(0);
    await expect(body.locator("h3")).toHaveCount(2);
    await page.getByTestId("forum-post-back").click();

    await post(page, "Hostile markdown (renders inert)").click();
    const hostile = page.getByTestId("forum-post-view").locator('[data-testid^="forum-post-item-"] [data-forum-body]');
    await expect(hostile).toContainText("window.__freetalkXss");
    await expect(hostile.locator("script, img, iframe, style, svg, video, object, embed")).toHaveCount(0);
    for (const a of await hostile.locator("a").all()) {
      const href = (await a.getAttribute("href")) ?? "";
      expect(href, "only plain web links").toMatch(/^(https?:\/\/|$)/);
      expect(await a.getAttribute("onmouseover")).toBeNull();
    }
    // Hover and click everything; nothing runs.
    for (const a of await hostile.locator("a").all()) await a.hover();
    expect(await page.evaluate(() => (window as any).__freetalkXss)).toBeUndefined();
    expect(panics).toEqual([]);
  });
});
