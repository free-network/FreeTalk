import { test, expect, Page, Locator } from "@playwright/test";
import * as fs from "fs";
import * as path from "path";
import { panicsOf } from "./example-room";

// FreeTalk phase 7 (freetalk/file-core, ui/src/files): posts reference
// images in file contracts by `freetalk-file:` Markdown references; readers
// show them only as the board index allows (the attach images power, the
// owner's public-uploads switch, the denylist), drawn from verified bytes
// this client holds, never from a remote URL.
//
// The example data's "Team Chat Room" (any example build): Announcements
// holds a thread for every image state (files::example); you may attach
// images in Development only. The sample board (debug builds) is yours, so
// its admin view has the Images section. `?private-moderation=1`: a private
// board's image sealed to the room's secret.

const BOARD = "Team Chat Room";
const EXAMPLES = path.join(__dirname, "../../freetalk/file-core/examples-data");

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

function category(page: Page, name: string): Locator {
  return page
    .getByTestId("category-list")
    .locator('[data-testid^="category-item-"]', { has: page.locator("h3", { hasText: new RegExp(`^${name}$`) }) });
}

function thread(page: Page, title: string): Locator {
  return page.getByTestId("post-list").locator('[data-testid^="forum-post-item-"]', { hasText: title });
}

async function go(page: Page, hash: string) {
  await page.evaluate((h) => {
    location.hash = h;
  }, hash);
}

async function openThread(page: Page, board: string, cat: string, title: string) {
  await go(page, `#/board/${board}`);
  await expect(page.getByTestId("forum-posts-view")).toBeVisible();
  await category(page, cat).click();
  await thread(page, title).click();
  await expect(page.getByTestId("post-images").first()).toBeVisible();
}

/// The image decoded (an <img> with a natural size, or the canvas fallback).
async function expectDecoded(img: Locator) {
  await expect(img).toBeVisible();
  await expect
    .poll(async () =>
      img.evaluate((e) => (e instanceof HTMLImageElement ? e.naturalWidth : (e as HTMLCanvasElement).width)),
    )
    .toBeGreaterThan(0);
}

test.describe("Forum images", () => {
  test.use({ viewport: { width: 1280, height: 900 } });

  test("every format shows, opens in the lightbox with its alt text, and lists count it", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await openBoard(page);
    await category(page, "Announcements").click();
    await expect(thread(page, "Images in every format").getByTestId("post-image-count")).toHaveText("🖼 4 images");
    await thread(page, "Images in every format").click();
    const images = page.getByTestId("post-image");
    await expect(images).toHaveCount(4);
    for (const alt of ["(PNG)", "(JPEG)", "(WebP)", "(animated GIF)"]) {
      await expectDecoded(page.locator(`[data-testid="post-image"][alt$="${alt}"]`));
    }
    // Never a remote URL: only object URLs of verified bytes.
    for (const src of await images.evaluateAll((es) => es.map((e) => e.getAttribute("src") ?? "blob:"))) {
      expect(src.startsWith("blob:")).toBe(true);
    }
    await page.getByTestId("post-image-open").first().click();
    const box = page.getByTestId("lightbox");
    await expect(box).toBeVisible();
    await expect(box.getByTestId("lightbox-alt")).toHaveText("A sunset gradient (PNG)");
    await expectDecoded(box.getByTestId("lightbox-image"));
    await expect(box.getByTestId("lightbox-deny")).toHaveCount(0);
    await box.getByTestId("lightbox-close").click();
    await expect(box).toHaveCount(0);
    expect(panics).toEqual([]);
    void board;
  });

  test("denied, not allowed, partial and the largest file each show what they are", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await openBoard(page);
    await openThread(page, board, "Announcements", "An image the moderators took down");
    await expect(page.getByTestId("post-image-denied")).toContainText("Image removed by the board's moderators");
    await expect(page.getByTestId("post-image")).toHaveCount(0);

    await openThread(page, board, "Announcements", "My holiday photo");
    await expect(page.getByTestId("post-image-not-allowed")).toContainText("can't attach images here");

    await openThread(page, board, "Announcements", "Static noise, half arrived");
    await expect(page.getByTestId("post-image-partial")).toHaveText("Image partially available (1 of 2 parts)");

    await openThread(page, board, "Announcements", "The largest image a post can carry");
    await expectDecoded(page.getByTestId("post-image"));
    await page.getByTestId("post-image-open").click();
    const full = page.getByTestId("lightbox").getByTestId("lightbox-image");
    await expectDecoded(full);
    expect(await full.evaluate((e) => (e as HTMLImageElement).naturalHeight)).toBe(4000);
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("lightbox")).toHaveCount(0);
    expect(panics).toEqual([]);
  });

  test("a duplicate upload is the same file", async ({ page }) => {
    const board = await openBoard(page);
    await openThread(page, board, "Announcements", "Images in every format");
    const first = await page.locator('[data-testid="post-image"][alt$="(PNG)"]').getAttribute("data-file");
    await openThread(page, board, "Announcements", "The same sunset, uploaded again");
    expect(await page.getByTestId("post-image").getAttribute("data-file")).toBe(first);
  });

  test("upload: pick, edit, describe, upload and post; HEIC is refused where the browser can't read it", async ({
    page,
    browserName,
  }) => {
    const panics = panicsOf(page);
    const board = await openBoard(page);
    // You may attach images in Development only.
    await category(page, "Announcements").click();
    await page.getByTestId("compose-post-button").click();
    await expect(page.getByTestId("compose-modal")).toBeVisible();
    await expect(page.getByTestId("compose-image-button")).toHaveCount(0);
    await page.getByTestId("compose-close-button").click();

    await go(page, `#/board/${board}`);
    await category(page, "Development").click();
    await page.getByTestId("compose-post-button").click();
    const modal = page.getByTestId("compose-modal");
    await expect(modal.getByTestId("compose-image-button")).toBeVisible();
    await modal.getByTestId("compose-image-input").setInputFiles(path.join(EXAMPLES, "sunset.png"));
    const item = modal.getByTestId("upload-item");
    await expect(item).toHaveAttribute("data-stage", "editing");
    await item.getByTestId("upload-rotate-right").click();
    await item.getByTestId("upload-crop-left").fill("10");
    await item.getByTestId("upload-alt-input").fill("A gradient from the e2e spec");
    await item.getByTestId("upload-start").click();
    await expect(item).toHaveAttribute("data-stage", "uploading");
    await expect(item.getByTestId("upload-status")).toContainText("Kept on this device only");
    await expect(modal.getByTestId("compose-text-input")).toHaveValue(/!\[A gradient from the e2e spec\]\(freetalk-file:/);
    await modal.getByTestId("compose-title-input").fill("Uploaded from the e2e spec");
    await modal.getByTestId("compose-text-input").press("End");
    await modal.getByTestId("compose-send-button").click();
    await expect(modal).toHaveCount(0);
    await thread(page, "Uploaded from the e2e spec").click();
    const img = page.locator('[data-testid="post-image"][alt="A gradient from the e2e spec"]');
    await expectDecoded(img);
    // Rotated a quarter turn: the 96x64 gradient is now taller than wide
    // (its thumbnail too).
    const [w, h] = await img.evaluate((e) => [(e as HTMLImageElement).naturalWidth, (e as HTMLImageElement).naturalHeight]);
    expect(h).toBeGreaterThan(w);

    // Dropped, and a HEIC file.
    await go(page, `#/board/${board}`);
    await category(page, "Development").click();
    await page.getByTestId("compose-post-button").click();
    const bytes = Array.from(fs.readFileSync(path.join(EXAMPLES, "blink.gif")));
    await modal.getByTestId("compose-text-input").evaluate((el, b) => {
      const dt = new DataTransfer();
      dt.items.add(new File([new Uint8Array(b)], "blink.gif", { type: "image/gif" }));
      el.dispatchEvent(new DragEvent("drop", { dataTransfer: dt, bubbles: true, cancelable: true }));
    }, bytes);
    const gif = modal.getByTestId("upload-item").last();
    await expect(gif).toContainText("blink.gif");
    await expect(gif).toContainText("can't be cropped or rotated");
    const heic = [0, 0, 0, 24, ...Buffer.from("ftypheic"), 0, 0, 0, 0, ...Buffer.from("mif1heic")];
    await modal.getByTestId("compose-image-input").setInputFiles({
      name: "photo.heic",
      mimeType: "image/heic",
      buffer: Buffer.from(heic),
    });
    const h3 = modal.getByTestId("upload-item").last();
    await expect(h3).toContainText("photo.heic");
    if (browserName !== "webkit") {
      await expect(h3).toHaveAttribute("data-stage", "failed");
      await expect(h3.getByTestId("upload-status")).toContainText("cannot read HEIC");
    }
    await h3.getByTestId("upload-remove").click();
    await expect(modal.getByTestId("upload-item")).toHaveCount(1);
    expect(panics).toEqual([]);
  });

  test("a private board's image is sealed to its room and opens for its members", async ({ page }) => {
    const panics = panicsOf(page);
    await page.goto("/?private-moderation=1");
    await expect(page.getByTestId("forum-home")).toBeVisible({ timeout: 30_000 });
    const item = page
      .getByTestId("front-page-board-list")
      .locator('[data-testid^="board-item-"]', { hasText: "Private board (you are a member)" });
    await item.click();
    await expect(page.getByTestId("forum-posts-view")).toBeVisible();
    await category(page, "General").click();
    await thread(page, "A sealed image").click();
    await expectDecoded(page.getByTestId("post-image"));
    await expect(page.getByTestId("post-image")).toHaveAttribute("alt", "A red and violet circle, sealed");
    expect(panics).toEqual([]);
  });
});

test.describe("Forum images on the sample board", () => {
  test.use({ viewport: { width: 1280, height: 900 } });

  async function injectSampleBoard(page: Page): Promise<string> {
    await page.goto("/");
    await expect(page.getByTestId("forum-home")).toBeVisible({ timeout: 30_000 });
    const inject = page.getByTestId("inject-sample-board-button");
    test.skip((await inject.count()) === 0, "debug builds only");
    await inject.click();
    await expect(page.getByTestId("forum-posts-view")).toBeVisible();
    return /#\/board\/([^/]+)$/.exec(page.url())![1];
  }

  test("the owner switches public uploads on, denies an image and allows it again", async ({ page }) => {
    const panics = panicsOf(page);
    const board = await injectSampleBoard(page);
    await go(page, `#/board/${board}`);
    await category(page, "News").click();
    await thread(page, "My holiday photo").click();
    await expect(page.getByTestId("post-image-not-allowed")).toBeVisible();

    await go(page, `#/board/${board}/admin`);
    const admin = page.getByTestId("images-admin");
    await expect(admin).toBeVisible();
    await expect(admin.getByTestId("images-denied-item")).toHaveCount(1);
    await admin.getByTestId("images-public-uploads").check();
    await expect(admin.getByTestId("images-public-uploads")).toBeChecked();

    await go(page, `#/board/${board}`);
    await category(page, "News").click();
    await thread(page, "My holiday photo").click();
    await expectDecoded(page.getByTestId("post-image"));

    // Deny it from the lightbox, then allow it again from the admin view.
    const file = (await page.getByTestId("post-image").getAttribute("data-file"))!;
    await page.getByTestId("post-image-open").click();
    await page.getByTestId("lightbox-deny").click();
    await expect(page.getByTestId("lightbox")).toHaveCount(0);
    await expect(page.getByTestId("post-image-denied")).toBeVisible();
    await go(page, `#/board/${board}/admin`);
    await expect(admin.getByTestId("images-denied-item")).toHaveCount(2);
    await admin.getByTestId(`images-allow-${file.slice(0, 8)}`).click();
    await expect(admin.getByTestId("images-denied-item")).toHaveCount(1);
    expect(panics).toEqual([]);
  });
});
