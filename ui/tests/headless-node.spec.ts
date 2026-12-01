import { test, expect, Browser, FrameLocator, Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";

// `riverctl freetalk sync` (the headless archivist and category room sync)
// against a real Freenet node. Opt-in: skipped unless FREETALK_NODE_APP_URL
// and FREETALK_NODE_APP_URL_2 point at this build published under two
// web-container keys on an isolated node, and FREETALK_RIVERCTL is a riverctl
// binary of this tree (FREETALK_NODE_WS: the node's WebSocket API,
// FREETALK_RIVERCTL_DIR: a scratch config dir). How to publish a build on a
// scratch node: the `freetalk-dev-env` skill, "Smoke test against a local node".
//
// The owner's app creates a board with a small message cap, a thread, an
// admin (Alice, client 2) with an archivist grant and a restricted category,
// exports the owner's identity and closes. Alice adds Bob (client 3) to the
// category's access group: an admin cannot invite, so the invite waits for
// the owner's key. riverctl, with that key, invites Bob and archives the
// thread once the room nears its cap; the room then prunes the thread. Bob
// reads both. FREETALK_NODE_APP_URL_3 is a third web-container key.

const APP = process.env.FREETALK_NODE_APP_URL;
const APP_2 = process.env.FREETALK_NODE_APP_URL_2;
const APP_3 = process.env.FREETALK_NODE_APP_URL_3;
const RIVERCTL = process.env.FREETALK_RIVERCTL;
const WS =
  process.env.FREETALK_NODE_WS ?? "ws://127.0.0.1:7711/v1/contract/command?encodingProtocol=native";
const DIR = process.env.FREETALK_RIVERCTL_DIR;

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

async function openBoard(page: Page, board: string, name: string, sub = "") {
  const f = app(page);
  await expect(async () => {
    await goTo(page, `#/board/${board}${sub}`);
    await expect(byId(f, "board-list-toggle")).toContainText(name, { timeout: 3_000 });
  }).toPass({ timeout: 90_000 });
}

async function freshPage(browser: Browser, url: string): Promise<Page> {
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  const page = await context.newPage();
  await page.goto(url);
  return page;
}

function riverctl(...args: string[]): string {
  return execFileSync(
    RIVERCTL!,
    ["--node-url", WS, "--config-dir", DIR!, "--no-version-check", ...args],
    { encoding: "utf8", timeout: 600_000 },
  );
}

test.describe("Headless archivist on a node @chromium-only", () => {
  test.skip(
    !APP || !APP_2 || !APP_3 || !RIVERCTL || !DIR,
    "set FREETALK_NODE_APP_URL(_2, _3), FREETALK_RIVERCTL and FREETALK_RIVERCTL_DIR",
  );
  test.describe.configure({ mode: "serial", retries: 0 });

  const stamp = Date.now().toString(36);
  const boardName = `Headless ${stamp}`;
  const thread = `Cold thread ${stamp}`;
  let board = "";
  const CAP = 10;

  test("riverctl archives past the cap and invites; client 2 reads both", async ({ browser }) => {
    test.setTimeout(1_500_000);
    // The owner's app.
    const owner = await freshPage(browser, APP!);
    const of = app(owner);
    let before = "";
    await expect(async () => {
      before = /#\/board\/([^/?]+)/.exec(sandbox(owner).url())?.[1] ?? "";
      const button = of.locator('[data-testid="front-page-create-board"], [data-testid="create-board-button"]');
      await button.first().click({ timeout: 2_000 });
      await expect(byId(of, "create-room-modal")).toBeVisible({ timeout: 2_000 });
    }).toPass({ timeout: 90_000 });
    await byId(of, "create-room-name-input").fill(boardName);
    await byId(of, "create-room-nickname-input").fill("Olga Owner");
    await byId(of, "create-room-submit-button").click();
    await expect(byId(of, "board-list-toggle")).toContainText(boardName, { timeout: 60_000 });
    const urlBoard = () => /#\/board\/([^/?]+)/.exec(sandbox(owner).url())?.[1] ?? "";
    await expect.poll(() => urlBoard() !== "" && urlBoard() !== before, { timeout: 30_000 }).toBe(true);
    board = urlBoard();

    // A small cap: the archivist triggers at 80% of it.
    await openBoard(owner, board, boardName, "/admin");
    await byId(of, "admin-board-settings").click({ timeout: 60_000 });
    const cap = of
      .locator("div.mb-4", { has: of.locator("label", { hasText: /^Max Recent Messages$/ }) })
      .locator("input");
    await cap.fill(String(CAP), { timeout: 30_000 });
    await cap.press("Tab");
    await byId(of, "edit-room-close-button").click();

    // A thread in "Cold Cat".
    await goTo(owner, `#/board/${board}`);
    await expect(async () => {
      await byId(of, "new-category-button").click({ timeout: 3_000 });
      await expect(byId(of, "create-category-name")).toBeVisible({ timeout: 3_000 });
    }).toPass({ timeout: 90_000 });
    await byId(of, "create-category-name").fill("Cold Cat");
    await byId(of, "create-category-submit").click();
    await category(of, "Cold Cat").click({ timeout: 60_000 });
    await byId(of, "compose-post-button").click();
    await byId(of, "compose-title-input").fill(thread);
    await byId(of, "compose-text-input").fill("Kept by riverctl's archive");
    await byId(of, "compose-send-button").click();
    await expect(byId(of, "post-list").locator('[data-testid^="forum-post-item-"]', { hasText: thread })).toHaveCount(1, {
      timeout: 60_000,
    });

    // Alice (client 2) and Bob (client 3) join; Alice becomes an admin and
    // the owner's app grants her an archivist grant.
    const join = async (url: string, name: string) => {
      await openBoard(owner, board, boardName, "/members");
      await byId(of, "invite-member-button").click({ timeout: 60_000 });
      const link = await byId(of, "invite-link-input").inputValue({ timeout: 30_000 });
      const code = new URL(link).searchParams.get("invitation")!;
      await byId(of, "invite-member-close-button").click();
      const member = await freshPage(browser, `${url}?invitation=${encodeURIComponent(code)}`);
      const mf = app(member);
      await byId(mf, "receive-invitation-nickname-input").fill(name, { timeout: 60_000 });
      await byId(mf, "receive-invitation-accept-button").click();
      await expect(byId(mf, "forum-posts-view")).toBeVisible({ timeout: 90_000 });
      await member.waitForTimeout(5_000);
      await member.context().close();
    };
    await join(APP_2!, "Alice Admin");
    await join(APP_3!, "Bob Access");

    await goTo(owner, `#/board/${board}/admin`);
    await byId(of, "admin-add-button").click({ timeout: 30_000 });
    const candidate = of.locator('[data-testid^="admin-candidate-item-"]', { hasText: "Alice" });
    await expect(candidate).toHaveCount(1, { timeout: 90_000 });
    await candidate.click();
    await expect(of.locator('[data-testid^="admin-item-"]', { hasText: "Alice" })).toHaveCount(1, {
      timeout: 30_000,
    });
    await expect(
      byId(of, "archive-admin").locator('[data-testid="archive-archivist-item"][data-revoked="false"]', {
        hasText: "Alice",
      }),
    ).toHaveCount(1, { timeout: 120_000 });

    // The owner's identity for riverctl.
    await openBoard(owner, board, boardName, "/members");
    await byId(of, "export-id-button").click({ timeout: 30_000 });
    const tokenBox = of.locator("textarea[readonly]");
    await expect(tokenBox).toHaveValue(/-----BEGIN/, { timeout: 30_000 });
    const token = await tokenBox.inputValue();

    // The restricted category; the app's own sync invites Alice (an admin).
    await goTo(owner, `#/board/${board}`);
    await expect(async () => {
      await byId(of, "new-category-button").click({ timeout: 3_000 });
      await expect(byId(of, "create-category-name")).toBeVisible({ timeout: 3_000 });
    }).toPass({ timeout: 90_000 });
    await byId(of, "create-category-name").fill("Staff Cat");
    await byId(of, "create-category-submit").click();
    await expect(category(of, "Staff Cat")).toHaveCount(1, { timeout: 60_000 });
    await openBoard(owner, board, boardName, "/admin");
    const section = byId(of, "restricted-categories");
    await expect(async () => {
      await section.getByTestId("restricted-make-category").selectOption({ label: "Staff Cat" }, { timeout: 3_000 });
      await section.getByTestId("restricted-make-button").click({ timeout: 3_000 });
      await expect(section.locator('[data-testid^="restricted-item-"]')).toHaveCount(1, { timeout: 3_000 });
    }).toPass({ timeout: 120_000 });
    const item = section.locator('[data-testid^="restricted-item-"]').first();
    await expect(async () => {
      await item.getByTestId("restricted-sync-now").click({ timeout: 3_000 });
      await expect(item.getByTestId("restricted-sync-clean")).toBeVisible({ timeout: 5_000 });
    }).toPass({ timeout: 180_000 });
    await expect(byId(of, "index-panel").getByTestId("index-panel-status")).toContainText(
      "Synced with the network",
      { timeout: 90_000 },
    );
    await owner.waitForTimeout(15_000);
    await owner.context().close();

    // Alice adds Bob to the access group; only the owner's key can invite.
    const admin = await freshPage(browser, APP_2!);
    const af = app(admin);
    await openBoard(admin, board, boardName, "/admin");
    const aitem = byId(af, "restricted-categories").locator('[data-testid^="restricted-item-"]').first();
    await expect(async () => {
      await aitem.getByTestId("restricted-access-add").selectOption({ label: "Bob Access" }, { timeout: 3_000 });
      await aitem.getByTestId("restricted-access-add-button").click({ timeout: 3_000 });
      await expect(aitem.getByTestId("restricted-access-item")).toHaveCount(1, { timeout: 5_000 });
    }).toPass({ timeout: 180_000 });
    await expect(aitem.getByTestId("restricted-sync-waiting-owner")).toBeVisible({ timeout: 60_000 });
    await expect(byId(af, "index-panel").getByTestId("index-panel-status")).toContainText(
      "Synced with the network",
      { timeout: 90_000 },
    );
    await admin.waitForTimeout(10_000);
    await admin.context().close();

    // riverctl, with the owner's key.
    const tokenFile = `${DIR}/owner-${stamp}.txt`;
    writeFileSync(tokenFile, token);
    riverctl("identity", "import", "--file", tokenFile);
    // Fillers one at a time, a pass after each, until the room nears its
    // cap and the archivist archives the thread (before River prunes it).
    const pass = (out: string) => JSON.parse(out.trim().split("\n").pop()!);
    const reports: any[] = [];
    let archived = false;
    for (let n = 0; n < CAP && !archived; n++) {
      riverctl("message", "send", board, `Filler ${n} ${stamp}`);
      const r = pass(riverctl("--format", "json", "freetalk", "sync", board, "--once"));
      console.log("pass", JSON.stringify(r));
      expect(r.role).toBe("owner");
      reports.push(r);
      archived = (r.archive?.messages ?? 0) > 0;
    }
    expect(archived).toBe(true);
    const applied = reports.flatMap((r) => r.category_rooms.flatMap((c: any) => c.applied)).join("\n");
    expect(applied).toContain("Invite");
    // A further pass has nothing to do.
    const again = pass(riverctl("--format", "json", "freetalk", "sync", board, "--once"));
    console.log("again", JSON.stringify(again));
    expect(again.archive.messages).toBe(0);
    expect(again.archive.pushed).toBe(0);
    expect(again.category_rooms.flatMap((c: any) => c.applied)).toEqual([]);
    // Fillers past the cap: River prunes the thread from the room.
    for (let n = 0; n <= CAP; n++) {
      riverctl("message", "send", board, `Late filler ${n} ${stamp}`);
    }

    // Bob (client 3) reads the thread from the archive and the restricted
    // category riverctl invited him to.
    const reader = await freshPage(browser, APP_3!);
    const rf = app(reader);
    const row = byId(rf, "post-list").locator('[data-testid^="forum-post-item-"]', { hasText: thread });
    await expect(async () => {
      await reader.reload();
      await openBoard(reader, board, boardName);
      await category(rf, "Cold Cat").click({ timeout: 10_000 });
      await expect(row.getByTestId("forum-thread-archived-badge")).toBeVisible({ timeout: 45_000 });
    }).toPass({ timeout: 300_000 });
    await row.click();
    await expect(byId(rf, "forum-thread-archived")).toBeVisible({ timeout: 30_000 });
    await expect(byId(rf, "forum-post-view")).toContainText("Kept by riverctl's archive");
    await expect(async () => {
      await reader.reload();
      await openBoard(reader, board, boardName);
      await category(rf, "Staff Cat").click({ timeout: 10_000 });
      await expect(byId(rf, "restricted-notice")).toHaveAttribute("data-state", "readable", { timeout: 45_000 });
    }).toPass({ timeout: 300_000 });
    await reader.context().close();
  });
});
