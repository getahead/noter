// Screenshot specs of Activity (docs/features/ui/activity.md › Definitions of Done): the waiting proposals, an expanded
// proposal with its spans, the day log with a batch, a failed job and the empty log, rendered against the fake world.
// Baselines come from the update-screenshots workflow only.
import { expect, test, type Page } from "@playwright/test";

import { fakeActivityFixture } from "../e2e/support/activity-world";
import type { ActivitySeed } from "../e2e/support/activity-m5";
import { openWindow } from "../e2e/support/app";
import type { World } from "../support/scenario";
import { settled } from "./freeze";

const WIDTHS = { wide: 1400, medium: 1000, narrow: 700 } as const;

async function activity(page: Page, width: number, seed: ActivitySeed, mutate: (w: World) => void = () => {}) {
  await page.setViewportSize({ width, height: 800 });
  await openWindow(page, "main", { world: (w: World) => (fakeActivityFixture(w as never, seed), mutate(w)) });
  await expect(async () => {
    await page.keyboard.press("Meta+Digit6");
    await expect(page.getByRole("heading", { name: "Activity", level: 1 })).toBeVisible({ timeout: 1000 });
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
    // Keep the open rule below the sticky heading, regardless of where WebKit left focus.
    await row.evaluate((el) => el.scrollIntoView({ block: "start" }));
    await shot(page, "rule", "wide");
  });

  test("job failed", async ({ page }) => {
    await activity(page, WIDTHS.wide, "activity-failed-evidence");
    await expect(page.getByRole("button", { name: "Try Again" })).toBeVisible();
    await shot(page, "job-failed", "wide");
  });

  test("nothing changed yet", async ({ page }) => {
    await activity(page, WIDTHS.wide, "activity-batch-37", (w) => {
      w.changes = [];
      w.proposals = [];
      w.jobs.jobs.forEach((j) => { j.last_run = null; });
    });
    await expect(page.getByText("Nothing has changed yet", { exact: true })).toBeVisible();
    await expect(page.getByText("Nothing waiting. Noter asks before it changes older records.")).toBeVisible();
    await shot(page, "empty", "wide");
  });
});
