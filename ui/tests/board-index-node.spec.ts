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

  test("layout records reach the node, and drafts outlive a reload in the delegate", async ({ browser }) => {
    test.skip(!board, "the first test did not create a board");
    const page = await freshPage(browser, APP!);
    const f = app(page);
    // A group and a category in it (phase 1c layout records).
    await openBoard(page, board, boardName, "/admin");
    const editor = byId(f, "category-layout-editor");
    await expect(editor).toBeVisible({ timeout: 60_000 });
    await byId(f, "group-new-name").fill("Smoke group");
    await byId(f, "group-new-create").click();
    const row = editor
      .locator('[data-testid^="category-layout-row-"]')
      .filter({ has: f.locator('[data-testid="category-layout-name"]', { hasText: /^Smoke Cat Edited$/ }) });
    const groupSelect = row.getByTestId("category-layout-group");
    await expect(groupSelect.locator("option", { hasText: "Smoke group" })).toHaveCount(1, { timeout: 60_000 });
    await groupSelect.selectOption({ label: "Smoke group" });
    await row.getByTestId("category-layout-save").click();
    // Applied here, then confirmed by the node (written on the next sync
    // tick, re-read 8 s after the push).
    await goTo(page, `#/board/${board}`);
    const grouped = (fr: FrameLocator) =>
      byId(fr, "category-list")
        .locator("section", { hasText: "Smoke group" })
        .locator('[data-testid^="category-item-"]', { hasText: "Smoke Cat Edited" });
    await expect(grouped(f)).toHaveCount(1, { timeout: 30_000 });
    await page.waitForTimeout(15_000);
    const panel = await indexPanel(page, board, boardName);
    await expect(panel.getByTestId("index-panel-status")).toContainText("Synced with the network", {
      timeout: 90_000,
    });

    // A fresh client shows the category under its group.
    const fresh = await freshPage(browser, APP!);
    await openBoard(fresh, board, boardName);
    await expect(grouped(app(fresh))).toHaveCount(1, { timeout: 90_000 });
    await fresh.context().close();

    // A draft: the gateway's iframe has no localStorage, so it lives in the
    // chat delegate (forum/store.rs) once that has been read.
    await goTo(page, "#/drafts");
    await expect(byId(f, "forum-drafts-view")).toHaveAttribute("data-storage", "delegate", { timeout: 90_000 });
    await openBoard(page, board, boardName);
    await byId(f, "compose-post-button").click();
    // Unique per run: the delegate keeps earlier runs' drafts.
    const draft = `Node draft ${stamp}`;
    await byId(f, "compose-title-input").fill(draft);
    await byId(f, "compose-text-input").fill("Stored in the delegate");
    await byId(f, "compose-cancel-button").click();
    // The debounced write (400 ms) and its round trip.
    await page.waitForTimeout(3_000);
    await page.reload();
    await expect(async () => {
      await goTo(page, "#/drafts");
      await expect(f.locator('[data-testid^="draft-item-"]', { hasText: draft })).toHaveCount(1, {
        timeout: 3_000,
      });
    }).toPass({ timeout: 90_000 });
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

    // Moderation (phase 2): the owner posts a thread and pins it; the pin is
    // an index record, so it reaches the admin's moderation log live.
    await goTo(owner, `#/board/${board}`);
    await category(of, "Smoke Cat Live").click();
    await byId(of, "compose-post-button").click();
    await byId(of, "compose-title-input").fill(`Smoke thread ${stamp}`);
    await byId(of, "compose-text-input").fill("Pinned by the owner");
    await byId(of, "compose-send-button").click();
    const row = byId(of, "post-list").locator('[data-testid^="forum-post-item-"]', { hasText: `Smoke thread ${stamp}` });
    await expect(row).toHaveCount(1, { timeout: 60_000 });
    await row.click();
    const menu = byId(of, "forum-post-view").locator('[data-testid^="moderate-menu-"]').first();
    await menu.getByTestId("moderate-button").click({ timeout: 60_000 });
    await menu.getByTestId("moderate-action-pin").click();
    const dialog = byId(of, "moderate-dialog");
    await dialog.getByTestId("moderate-reason-text").fill("Smoke pin");
    await dialog.getByTestId("moderate-confirm").click();
    await expect(byId(of, "forum-thread-pinned")).toBeVisible({ timeout: 30_000 });
    const memberLog = byId(app(member), "moderation-log");
    await expect(memberLog).toBeVisible({ timeout: 30_000 });
    await expect(
      memberLog.locator('[data-testid^="moderation-log-item-"]', { hasText: "Pin" }).getByTestId("moderation-log-reason"),
    ).toContainText("Smoke pin", { timeout: 90_000 });

    // Reports (phase 3): with Alice an admin, the owner's client rotates the
    // moderators' key epoch to reach her too. Client 2 reports the thread,
    // sealed to that epoch; a fresh owner client (this node gives rooms no
    // live updates) reads the room and opens the report with its keyring.
    const ownerPanel2 = byId(of, "index-panel");
    await goTo(owner, `#/board/${board}/admin`);
    await expect(ownerPanel2.getByTestId("index-panel-status")).toContainText("Synced with the network", {
      timeout: 90_000,
    });
    const reporter = await freshPage(browser, APP_2!);
    const rf = app(reporter);
    await openBoard(reporter, board, boardName);
    await expect(async () => {
      await goTo(reporter, `#/board/${board}`);
      await category(rf, "Smoke Cat Live").click({ timeout: 3_000 });
      await byId(rf, "post-list")
        .locator('[data-testid^="forum-post-item-"]', { hasText: `Smoke thread ${stamp}` })
        .click({ timeout: 3_000 });
      const card = byId(rf, "forum-post-view").locator(".group").first();
      await card.hover();
      await card.getByTestId("forum-report-button").first().click({ timeout: 3_000 });
    }).toPass({ timeout: 120_000 });
    await byId(rf, "report-reason").selectOption("Spam");
    await byId(rf, "report-text").fill(`Smoke report ${stamp}`);
    await byId(rf, "report-send").click();
    await expect(byId(rf, "report-dialog")).toHaveCount(0);
    await reporter.waitForTimeout(15_000);
    await reporter.context().close();

    const owner2 = await freshPage(browser, APP!);
    const o2 = app(owner2);
    await expect(async () => {
      await openBoard(owner2, board, boardName, "/admin");
      await expect(
        byId(o2, "report-queue")
          .locator('[data-testid^="report-item-"]', { hasText: `Smoke report ${stamp}` })
          .getByTestId("report-body"),
      ).toContainText("Spam", { timeout: 5_000 });
    }).toPass({ timeout: 150_000 });
    await owner2.context().close();
  });
  test("a restricted category is its own room: client 2 is invited by the sync and reads it", async ({ browser }) => {
    test.skip(!board, "the first test did not create a board");
    test.skip(!APP_2, "set FREETALK_NODE_APP_URL_2 (a second origin) for the restricted category flow");
    test.setTimeout(720_000);
    // Phase 5. The owner restricts "Smoke Cat Live": an access group and a
    // moderator group in the index, a private room with the derived key,
    // and the CategoryRoom record. Client 2 (Alice, an admin since the
    // previous test) is added to the access group; the owner's sync invites
    // her board key; the owner posts in the category's room.
    const owner = await freshPage(browser, APP!);
    const of = app(owner);
    await openBoard(owner, board, boardName, "/admin");
    const section = byId(of, "restricted-categories");
    await expect(section).toBeVisible({ timeout: 90_000 });
    await expect(async () => {
      await section.getByTestId("restricted-make-category").selectOption({ label: "Smoke Cat Live" }, { timeout: 3_000 });
      await section.getByTestId("restricted-make-button").click({ timeout: 3_000 });
      await expect(section.locator('[data-testid^="restricted-item-"]')).toHaveCount(1, { timeout: 3_000 });
    }).toPass({ timeout: 120_000 });
    const item = section.locator('[data-testid^="restricted-item-"]').first();
    await item.getByTestId("restricted-access-add").selectOption({ label: "Alice Admin" }, { timeout: 60_000 });
    await item.getByTestId("restricted-access-add-button").click();
    await expect(item.getByTestId("restricted-access-item")).toHaveCount(1, { timeout: 30_000 });
    await expect(async () => {
      await item.getByTestId("restricted-sync-now").click({ timeout: 3_000 });
      await expect(item.getByTestId("restricted-sync-clean")).toBeVisible({ timeout: 5_000 });
    }).toPass({ timeout: 120_000 });
    await goTo(owner, `#/board/${board}`);
    await category(of, "Smoke Cat Live").click({ timeout: 30_000 });
    await expect(byId(of, "restricted-notice")).toHaveAttribute("data-state", "readable", { timeout: 60_000 });
    const title = `Restricted thread ${stamp}`;
    await byId(of, "compose-post-button").click();
    await byId(of, "compose-title-input").fill(title);
    await byId(of, "compose-text-input").fill("Only the access group reads this");
    await byId(of, "compose-send-button").click();
    await expect(byId(of, "post-list").locator('[data-testid^="forum-post-item-"]', { hasText: title })).toHaveCount(1, {
      timeout: 60_000,
    });
    // Let the room's PUT and updates reach the node.
    await owner.waitForTimeout(20_000);
    await owner.context().close();

    // Client 2 adds the category's room with its board key (the sync job's
    // timer, every 15 s) and reads the post. This node gives rooms no live
    // updates, so a reload reads the room again.
    const member = await freshPage(browser, APP_2!);
    const mf = app(member);
    await expect(async () => {
      await member.reload();
      await openBoard(member, board, boardName);
      await category(mf, "Smoke Cat Live").click({ timeout: 10_000 });
      await expect(byId(mf, "restricted-notice")).toHaveAttribute("data-state", "readable", { timeout: 45_000 });
      await expect(
        byId(mf, "post-list").locator('[data-testid^="forum-post-item-"]', { hasText: title }),
      ).toHaveCount(1, { timeout: 15_000 });
    }).toPass({ timeout: 300_000 });
    await member.context().close();
  });
  test("the owner archives a thread; client 2 reads it from the archive after the room pruned it", async ({
    browser,
  }) => {
    test.skip(!board, "the first test did not create a board");
    test.skip(!APP_2, "set FREETALK_NODE_APP_URL_2 (a second origin) for the archive flow");
    test.setTimeout(900_000);
    // Phase 6. The owner posts a thread in a new category, archives it
    // (Archive now), waits until the archive's segment is on the node, then
    // lowers the room's message cap and posts past it, so River prunes the
    // thread. Client 2 (another origin) reads it from the archive.
    const owner = await freshPage(browser, APP!);
    const of = app(owner);
    await openBoard(owner, board, boardName);
    await expect(async () => {
      await byId(of, "new-category-button").click({ timeout: 3_000 });
      await expect(byId(of, "create-category-name")).toBeVisible({ timeout: 3_000 });
    }).toPass({ timeout: 90_000 });
    await byId(of, "create-category-name").fill("Archive Cat");
    await byId(of, "create-category-submit").click();
    await category(of, "Archive Cat").click({ timeout: 60_000 });
    const title = `Archived smoke ${stamp}`;
    await byId(of, "compose-post-button").click();
    await byId(of, "compose-title-input").fill(title);
    await byId(of, "compose-text-input").fill("Kept by the archive after the room prunes it");
    await byId(of, "compose-send-button").click();
    const row = (f: FrameLocator) =>
      byId(f, "post-list").locator('[data-testid^="forum-post-item-"]', { hasText: title });
    await expect(row(of)).toHaveCount(1, { timeout: 60_000 });

    await goTo(owner, `#/board/${board}/admin`);
    const section = byId(of, "archive-admin");
    await expect(section).toBeVisible({ timeout: 60_000 });
    const segment = section.locator('[data-testid^="archive-slot-"]', { hasText: "Archive Cat: segment 1" });
    await expect(async () => {
      await section.getByTestId("archive-now-button").click({ timeout: 3_000 });
      await expect(segment).toBeVisible({ timeout: 10_000 });
    }).toPass({ timeout: 180_000 });
    // Pushed and read back from the node.
    await expect(async () => {
      const detail = await segment.getByTestId("archive-slot-detail").textContent({ timeout: 3_000 });
      expect(detail).toMatch(/[1-9]\d* messages/);
      expect(detail).not.toContain("unconfirmed");
      expect(detail).not.toContain("not on the network");
    }).toPass({ timeout: 180_000 });

    // A cap of 4 messages, then five posts after the thread: River prunes it.
    await byId(of, "admin-board-settings").click();
    const cap = of
      .locator("div.mb-4", { has: of.locator("label", { hasText: /^Max Recent Messages$/ }) })
      .locator("input");
    await cap.fill("4", { timeout: 30_000 });
    await cap.press("Tab");
    await byId(of, "edit-room-close-button").click();
    await goTo(owner, `#/board/${board}`);
    await category(of, "Archive Cat").click({ timeout: 60_000 });
    for (let i = 0; i < 5; i++) {
      await byId(of, "compose-post-button").click({ timeout: 30_000 });
      await byId(of, "compose-title-input").fill(`Filler ${i} ${stamp}`);
      await byId(of, "compose-text-input").fill("Pushes the archived thread out of the room");
      await byId(of, "compose-send-button").click();
      await owner.waitForTimeout(2_000);
    }
    // The owner's own view now reads the thread from the archive.
    await goTo(owner, `#/board/${board}`);
    await category(of, "Archive Cat").click({ timeout: 60_000 });
    await expect(row(of).getByTestId("forum-thread-archived-badge")).toBeVisible({ timeout: 120_000 });
    await owner.waitForTimeout(20_000);
    await owner.context().close();

    const member = await freshPage(browser, APP_2!);
    const mf = app(member);
    await expect(async () => {
      await member.reload();
      await openBoard(member, board, boardName);
      await category(mf, "Archive Cat").click({ timeout: 10_000 });
      await expect(row(mf).getByTestId("forum-thread-archived-badge")).toBeVisible({ timeout: 45_000 });
    }).toPass({ timeout: 300_000 });
    await row(mf).click();
    await expect(byId(mf, "forum-thread-archived")).toBeVisible({ timeout: 30_000 });
    await expect(byId(mf, "forum-post-view")).toContainText("Kept by the archive");
    await member.context().close();
  });
  test("phase 7: client 1 uploads an image; client 2 fetches it from the node", async ({ browser }) => {
    test.skip(!board, "the first test did not create a board");
    const owner = await freshPage(browser, APP!);
    const of = app(owner);
    // Right after a load the app may reopen the page it showed last.
    await expect(async () => {
      await openBoard(owner, board, boardName);
      await category(of, "Smoke Cat Live").click({ timeout: 5_000 });
      await expect(byId(of, "forum-category-header")).toContainText("Smoke Cat Live", { timeout: 5_000 });
    }).toPass({ timeout: 120_000 });
    await byId(of, "compose-post-button").click({ timeout: 30_000 });
    await expect(byId(of, "compose-image-button")).toBeVisible({ timeout: 30_000 });
    await byId(of, "compose-image-input").setInputFiles(
      require("path").join(__dirname, "../../freetalk/file-core/examples-data/static.png"),
    );
    const item = byId(of, "upload-item");
    await item.getByTestId("upload-alt-input").fill("Node smoke noise");
    await item.getByTestId("upload-start").click();
    // Re-encoded, built, PUT; the node confirms every part.
    await expect(item.getByTestId("upload-status")).toHaveText("Uploaded", { timeout: 120_000 });
    const title = `Image smoke ${stamp}`;
    await byId(of, "compose-title-input").fill(title);
    await byId(of, "compose-send-button").click();
    await owner.waitForTimeout(15_000);
    await owner.context().close();

    // Client 2: a fresh page (the admin's origin when the admin flow ran)
    // holds no file: it GETs it from the node.
    const reader = await freshPage(browser, APP_2 ?? APP!);
    const rf = app(reader);
    await expect(async () => {
      await reader.reload();
      await openBoard(reader, board, boardName);
      await category(rf, "Smoke Cat Live").click({ timeout: 10_000 });
      await rf.locator('[data-testid^="forum-post-item-"]', { hasText: title }).click({ timeout: 30_000 });
      const img = rf.locator('[data-testid="post-image"]');
      await expect(img).toBeVisible({ timeout: 45_000 });
      await expect
        .poll(() => img.evaluate((e) => (e instanceof HTMLImageElement ? e.naturalWidth : (e as HTMLCanvasElement).width)), {
          timeout: 30_000,
        })
        .toBeGreaterThan(0);
    }).toPass({ timeout: 300_000 });
    await reader.context().close();
  });
});
