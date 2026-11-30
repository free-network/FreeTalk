import { test, expect, Browser, FrameLocator, Page } from "@playwright/test";

// FreeTalk's board index against a real Freenet node (ui/src/board_index/sync.rs).
// Opt-in: skipped unless FREETALK_NODE_APP_URL points at this build published on a
// node, e.g. http://127.0.0.1:7711/v1/contract/web/<id>/. Use an isolated
// `freenet local` node, never your own: the test creates boards on it.
// FREETALK_NODE_APP_URL_2, the same build published under a second web-container
// key (a second origin, so a second identity), adds the admin flow.
//
// How to publish a build on a scratch node: the `freetalk-dev-env` skill,
// "Smoke test against a local node".

const APP = process.env.FREETALK_NODE_APP_URL;
const APP_2 = process.env.FREETALK_NODE_APP_URL_2;

// The gateway serves the app in a sandboxed iframe.
const app = (page: Page): FrameLocator => page.frameLocator("iframe");
const byId = (f: FrameLocator, id: string) => f.locator(`[data-testid="${id}"]`);
const category = (f: FrameLocator, name: string) =>
  byId(f, "category-list").locator('[data-testid^="category-item-"]', { hasText: name });

function sandbox(page: Page) {
  const frame = page.frames().find((fr) => fr.url().includes("__sandbox"));
  if (!frame) throw new Error("no app frame");
  return frame;
}

async function goTo(page: Page, hash: string) {
  await sandbox(page).evaluate((h) => {
    location.hash = h;
  }, hash);
}

// Opens `board` (by owner key) at `sub`. Right after a load the app may still
// switch to the board it had open last, so this navigates until the top bar
// names the board.
async function openBoard(page: Page, board: string, name: string, sub = "") {
  const f = app(page);
  await expect(async () => {
    await goTo(page, `#/board/${board}${sub}`);
    await expect(byId(f, "board-list-toggle")).toContainText(name, { timeout: 3_000 });
  }).toPass({ timeout: 90_000 });
}

async function indexPanel(page: Page, board: string, name: string) {
  await openBoard(page, board, name, "/admin");
  const panel = byId(app(page), "index-panel");
  await expect(panel).toBeVisible({ timeout: 30_000 });
  return panel;
}

async function freshPage(browser: Browser, url: string): Promise<Page> {
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  const page = await context.newPage();
  await page.goto(url);
  return page;
}

test.describe("Board index on a node @chromium-only", () => {
  test.skip(!APP, "set FREETALK_NODE_APP_URL to run against a node");
  test.describe.configure({ mode: "serial", retries: 0 });
  test.setTimeout(300_000);

  const stamp = Date.now().toString(36);
  const boardName = `Index smoke ${stamp}`;
  let board = "";

  test("the owner's client publishes categories and edits to the index", async ({ browser }) => {
    const page = await freshPage(browser, APP!);
    const f = app(page);
    // Boards this origin already has on the node load and the app opens the
    // last one, replacing the front page: use whichever "new board" button is
    // there until the dialog opens.
    let before = "";
    await expect(async () => {
      before = /#\/board\/([^/?]+)/.exec(sandbox(page).url())?.[1] ?? "";
      const button = f.locator('[data-testid="front-page-create-board"], [data-testid="create-board-button"]');
      await button.first().click({ timeout: 2_000 });
      await expect(byId(f, "create-room-modal")).toBeVisible({ timeout: 2_000 });
    }).toPass({ timeout: 90_000 });
    await byId(f, "create-room-name-input").fill(boardName);
    await byId(f, "create-room-nickname-input").fill("Olga Owner");
    await byId(f, "create-room-submit-button").click();
    await expect(byId(f, "board-list-toggle")).toContainText(boardName, { timeout: 60_000 });
    await expect(byId(f, "forum-posts-view")).toBeVisible({ timeout: 60_000 });
    // The URL follows the new board a moment after the top bar does.
    const urlBoard = () => /#\/board\/([^/?]+)/.exec(sandbox(page).url())?.[1] ?? "";
    await expect.poll(() => urlBoard() !== "" && urlBoard() !== before, { timeout: 30_000 }).toBe(true);
    board = urlBoard();

    await byId(f, "new-category-button").click({ timeout: 90_000 });
    await byId(f, "create-category-name").fill("Smoke Cat");
    await byId(f, "create-category-submit").click();
    await expect(category(f, "Smoke Cat")).toHaveCount(1, { timeout: 30_000 });

    // Published: the node had no index, the client PUT one with the category.
    const panel = await indexPanel(page, board, boardName);
    await expect(panel.getByTestId("index-panel-status")).toContainText("Synced with the network", {
      timeout: 60_000,
    });
    await expect(panel.getByTestId("index-category-list")).toContainText("Smoke Cat", { timeout: 60_000 });

    await goTo(page, `#/board/${board}`);
    const item = category(f, "Smoke Cat");
    await item.hover();
    await item.getByTestId("category-edit-button").click();
    await byId(f, "category-edit-name").fill("Smoke Cat Edited");
    await byId(f, "category-edit-save").click();
    await expect(category(f, "Smoke Cat Edited")).toHaveCount(1, { timeout: 30_000 });
    // Give the UPDATE time to reach the node before this page goes.
    await page.waitForTimeout(10_000);
    await page.context().close();
  });

  test("a fresh client fetches the index and renders its categories", async ({ browser }) => {
    test.skip(!board, "the first test did not create a board");
    const page = await freshPage(browser, APP!);
    const f = app(page);
    await openBoard(page, board, boardName);
    await expect(byId(f, "forum-posts-view")).toBeVisible({ timeout: 60_000 });
    await expect(category(f, "Smoke Cat Edited")).toHaveCount(1, { timeout: 60_000 });
    const panel = await indexPanel(page, board, boardName);
    await expect(panel.getByTestId("index-panel-status")).toContainText("Synced with the network", {
      timeout: 60_000,
    });
    await expect(panel.getByTestId("index-category-list")).toContainText("Smoke Cat Edited");
    await page.context().close();
  });

  test("an admin (River deputy) is mirrored into the index and sees its updates live", async ({ browser }) => {
    test.skip(!board, "the first test did not create a board");
    test.skip(!APP_2, "set FREETALK_NODE_APP_URL_2 (a second origin) for the admin flow");
    const owner = await freshPage(browser, APP!);
    const of = app(owner);
    await openBoard(owner, board, boardName, "/members");
    await byId(of, "invite-member-button").click({ timeout: 60_000 });
    const link = await byId(of, "invite-link-input").inputValue({ timeout: 30_000 });
    const code = new URL(link).searchParams.get("invitation")!;
    await byId(of, "invite-member-close-button").click();

    const member = await freshPage(browser, `${APP_2}?invitation=${encodeURIComponent(code)}`);
    const mf = app(member);
    await byId(mf, "receive-invitation-nickname-input").fill("Alice Admin", { timeout: 60_000 });
    await byId(mf, "receive-invitation-accept-button").click();
    await expect(byId(mf, "forum-posts-view")).toBeVisible({ timeout: 90_000 });

    await goTo(owner, `#/board/${board}/admin`);
    await byId(of, "admin-add-button").click({ timeout: 30_000 });
    const candidate = of.locator('[data-testid^="admin-candidate-item-"]', { hasText: "Alice" });
    await expect(candidate).toHaveCount(1, { timeout: 90_000 });
    await candidate.click();
    await expect(of.locator('[data-testid^="admin-item-"]', { hasText: "Alice" })).toHaveCount(1, {
      timeout: 30_000,
    });
    const ownerPanel = byId(of, "index-panel");
    await expect(ownerPanel.getByTestId("index-admin-list")).toContainText("Alice Admin", { timeout: 60_000 });

    // The admin's client reads the index, then gets the owner's next edit
    // through its subscription, without a reload.
    const memberPanel = await indexPanel(member, board, boardName);
    await expect(memberPanel.getByTestId("index-admin-list")).toContainText("Alice Admin", { timeout: 60_000 });
    await goTo(owner, `#/board/${board}`);
    const item = category(of, "Smoke Cat Edited");
    await item.hover();
    await item.getByTestId("category-edit-button").click();
    await byId(of, "category-edit-name").fill("Smoke Cat Live");
    await byId(of, "category-edit-save").click();
    await expect(memberPanel.getByTestId("index-category-list")).toContainText("Smoke Cat Live", {
      timeout: 60_000,
    });
  });
});
