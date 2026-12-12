// Screenshot specs of Activity (docs/features/ui/activity.md › Definitions of Done): the waiting proposals, an expanded
// proposal with its spans, the day log with a batch, a failed job and the empty log, rendered against the fake world.
// Baselines come from the update-screenshots workflow only.
import { expect, test, type Page } from "@playwright/test";

import { fakeActivityFixture } from "../e2e/support/activity-world";
import type { ActivitySeed } from "../e2e/support/activity-m5";
import { openWindow } from "../e2e/support/app";
import type { CommandName, ErrorCode } from "../../src/core/bindings";
import type { World } from "../support/scenario";
import { settled } from "./freeze";

const WIDTHS = { wide: 1400, medium: 1000, narrow: 700 } as const;

interface Options {
  /** A last edit of the world after the fixture. */
  mutate?: (w: World) => void;
  /** Appended to the window label: the pseudo-locale. */
  query?: string;
  /** Calls of the window that fail, in order. */
  fail?: { cmd: CommandName; code: ErrorCode }[];
  /** The fixture's clock: an undo stamps its time on the row (**Undone by you at 10:53**). */
  fixedClock?: boolean;
}

async function activity(page: Page, width: number, seed: ActivitySeed, { mutate = () => {}, query = "", fail, fixedClock }: Options = {}) {
  await page.setViewportSize({ width, height: 800 });
  await openWindow(page, `main${query}`, { world: (w: World) => (fakeActivityFixture(w as never, seed), mutate(w)), fail, fixedClock });
  await expect(async () => {
    await page.keyboard.press("Meta+Digit6");
    await expect(page.locator('[data-component="cpt-noter-component-screen-activity"]')).toBeVisible({ timeout: 1000 });
  }).toPass();
}
const shot = async (page: Page, name: string, width: string) => {
  await page.mouse.move(0, 0);
  await page.evaluate(() => ((document.activeElement as HTMLElement | null)?.blur(), scrollTo(0, 0)));
  await settled(page);
  await expect(page).toHaveScreenshot(`${name}-${width}.png`);
};

for (const [width, px] of Object.entries(WIDTHS)) {
  test.describe(`cpt-noter-component-screen-activity Activity at ${width}`, () => {
    test("waiting proposals", async ({ page }) => {
      await activity(page, px, "activity-proposals");
      await expect(page.getByText("Waiting for you")).toBeVisible();
      await shot(page, "proposals", width);
    });

    test("batch in the day log", async ({ page }) => {
      await activity(page, px, "activity-batch-37");
      await expect(page.getByRole("button", { name: /Show 37 changes/ }).first()).toBeVisible();
      await shot(page, "batch", width);
    });
  });
}

test.describe("cpt-noter-component-screen-activity Activity states at wide", () => {
  test("expanded proposal", async ({ page }) => {
    await activity(page, WIDTHS.wide, "activity-proposals");
    const row = page.locator('[data-component="cpt-noter-component-ui-proposal-row"]').filter({ hasText: /ostor/i });
    await row.press("Enter");
    await expect(row.locator('[data-component="cpt-noter-component-ui-diff-view"]').first()).toBeVisible();
    // Expanding the focused row can scroll the Activity pane. Capture it from the top.
    await page.locator(".np-content").evaluate((pane) => pane.scrollTo(0, 0));
    await shot(page, "expanded", "wide");
  });

  test("glossary rule open", async ({ page }) => {
    await activity(page, WIDTHS.wide, "activity-proposals");
    const row = page.locator('[data-component="cpt-noter-component-ui-proposal-row"]').filter({ hasText: /ostor/i });
    await row.press("t");
    await expect(row.getByText(/Glossary rule: always write ostor for .*o-store.*o store/)).toBeInViewport();
    await expect(row.getByRole("button", { name: "Save Rule" })).toBeVisible();
    // Pin the pane to the top: where focus and the open rule leave the scroll differs between renders.
    const pane = page.locator(".np-content");
    await pane.evaluate((el) => el.scrollTo(0, 0));
    await expect.poll(() => pane.evaluate((el) => el.scrollTop)).toBe(0);
    await expect(row.getByText(/Glossary rule: always write ostor/)).toBeInViewport();
    await shot(page, "rule", "wide");
  });

  test("job failed", async ({ page }) => {
    await activity(page, WIDTHS.wide, "activity-failed-evidence");
    await expect(page.getByRole("button", { name: "Try Again" })).toBeVisible();
    await shot(page, "job-failed", "wide");
  });

  test("nothing changed yet", async ({ page }) => {
    await activity(page, WIDTHS.wide, "activity-batch-37", { mutate: (w) => {
      w.changes = [];
      w.proposals = [];
      w.jobs.jobs.forEach((j) => { j.last_run = null; });
    } });
    await expect(page.getByText("Nothing has changed yet", { exact: true })).toBeVisible();
    await expect(page.getByText("Nothing waiting. Noter asks before it changes older records.")).toBeVisible();
    await shot(page, "empty", "wide");
  });
});

const jobsFilter = (page: Page) => page.getByRole("radio", { name: "Jobs", exact: true }).click();
const batchRow = (page: Page) => page.locator('[data-component="cpt-noter-component-ui-change-row"]').filter({ hasText: /shaman/i }).first();
const strip = (page: Page) => page.locator('[data-component="cpt-noter-component-ui-undo-strip"]');

// the four appearance states of the DoD (light is every shot above)
for (const [name, media] of Object.entries({ dark: { colorScheme: "dark" }, contrast: { contrast: "more" }, "dark-contrast": { colorScheme: "dark", contrast: "more" } } as const)) {
  test(`cpt-noter-component-screen-activity Activity appearance: ${name}`, async ({ page }) => {
    await page.emulateMedia(media);
    await activity(page, WIDTHS.wide, "activity-proposals");
    await expect(page.getByText("Waiting for you")).toBeVisible();
    await shot(page, `appearance-${name}`, "wide");
  });
}

// German pseudo-localisation: every label fits (no truncated button), then the shot
test("cpt-noter-component-screen-activity Activity in German pseudo-localisation", async ({ page }) => {
  await activity(page, WIDTHS.wide, "activity-proposals", { query: "&pseudo=german" });
  await expect(page.locator('[data-component="cpt-noter-component-ui-proposal-row"]').first()).toBeVisible();
  const clipped = await page.$$eval("main button, main [role=radio]", (els) => els.filter((el) => el.scrollWidth > el.clientWidth + 1 || el.scrollHeight > el.clientHeight + 1).map((el) => (el.textContent ?? "").trim() || el.getAttribute("aria-label") || el.tagName));
  expect(clipped, `truncated: ${clipped.join(", ")}`).toEqual([]);
  await shot(page, "german", "wide");
});

test.describe("cpt-noter-component-screen-activity Activity states at wide, more", () => {
  test("accepted row with Undo", async ({ page }) => {
    await activity(page, WIDTHS.wide, "activity-proposals");
    const row = page.locator('[data-component="cpt-noter-component-ui-proposal-row"]').filter({ hasText: /10k/i });
    await row.press("a");
    await expect(row.getByRole("button", { name: "Undo" })).toBeVisible();
    await shot(page, "accepted", "wide");
  });

  test("batch undone: the strip and the row's Redo", async ({ page }) => {
    await activity(page, WIDTHS.wide, "activity-batch-37", { fixedClock: true });
    await jobsFilter(page);
    await batchRow(page).press("u");
    await expect(strip(page)).toContainText(/undone 37 changes/i);
    await shot(page, "undone-strip", "wide");
  });

  test("partial undo: two kept because you edited them later", async ({ page }) => {
    await activity(page, WIDTHS.wide, "activity-batch-37-edited", { fixedClock: true });
    await jobsFilter(page);
    await batchRow(page).press("u");
    await expect(strip(page)).toContainText(/undone 35 of 37/i);
    await strip(page).getByRole("button", { name: "Show" }).click();
    await expect(page.getByRole("heading", { name: /kept because you edited them later/i })).toBeVisible();
    await shot(page, "kept", "wide");
  });

  test("closure row with Open", async ({ page }) => {
    await activity(page, WIDTHS.wide, "activity-batch-37-edited");
    await jobsFilter(page);
    const row = page.locator('[data-component="cpt-noter-component-ui-change-row"]').filter({ hasText: /10k/i });
    await expect(row.getByRole("button", { name: "Open" })).toBeVisible();
    await shot(page, "closure", "wide");
  });

  test("filter shows nothing", async ({ page }) => {
    await activity(page, WIDTHS.wide, "activity-batch-37", { mutate: (w) => { w.changes = w.changes.filter((c) => c.actor.type !== "model"); } });
    await page.getByRole("radio", { name: "Models", exact: true }).click();
    await expect(page.getByText(/no model changes in this period/i)).toBeVisible();
    await shot(page, "filter-empty", "wide");
  });

  test("change log unreadable", async ({ page }) => {
    await activity(page, WIDTHS.wide, "activity-batch-37", { fail: [{ cmd: "activity_get", code: "change_log_unreadable" }, { cmd: "activity_get", code: "change_log_unreadable" }] });
    await expect(page.getByText(/couldn.t read the change log/i)).toBeVisible();
    await shot(page, "log-error", "wide");
  });
});

// Settings › Maintenance (cpt-noter-flow-ui-activity-maintenance): normal, a failed job with a missing tool, and during a call
async function maintenance(page: Page, world: (w: World) => void) {
  await page.setViewportSize({ width: 1000, height: 800 });
  await openWindow(page, "settings", { world });
  await page.getByRole("option", { name: "Maintenance" }).click();
  await expect(page.getByText("Nightly window", { exact: true })).toBeVisible();
}

test.describe("cpt-noter-component-screen-settings Maintenance", () => {
  test("normal", async ({ page }) => {
    await maintenance(page, (w) => fakeActivityFixture(w as never, "activity-batch-37"));
    await shot(page, "maintenance", "settings");
  });

  test("a failed job and a missing tool", async ({ page }) => {
    await maintenance(page, (w) => fakeActivityFixture(w as never, "activity-failed-evidence"));
    await expect(page.getByText(/not configured · install bkt/i)).toBeVisible();
    await shot(page, "maintenance-failed", "settings");
  });

  test("jobs wait until the call ends", async ({ page }) => {
    await maintenance(page, (w) => { fakeActivityFixture(w as never, "activity-batch-37"); w.app.capture.phase = "recording"; });
    await expect(page.getByText("Jobs wait until the call ends").first()).toBeVisible();
    await shot(page, "maintenance-call", "settings");
  });
});
