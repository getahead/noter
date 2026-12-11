// Performance (cpt-noter-component-screen-performance): the page over budget, its states, Call performance, the call
// page menu and the improvement brief sheet, rendered against the fake core. Baselines come from the update-screenshots
// workflow only. The Add Mapping prefill lives in the Settings window and is covered by the Settings visual specs.
import { expect, test, type Page } from "@playwright/test";

import { openWindow, settingsCompanion } from "../e2e/support/app";
import { windowReady } from "../e2e/support/call-page";
import type { World } from "../support/scenario";
import { fakeWorld, type State } from "../e2e/support/performance-world";
import { settled } from "./freeze";

const WIDTHS = { wide: 1400, medium: 1000, narrow: 700 } as const;
const APPEARANCES = {
  dark: { colorScheme: "dark", contrast: "no-preference" },
  contrast: { colorScheme: "light", contrast: "more" },
} as const;

/** DESIGN draws six tiles and six stages: the over-budget world has all of them, one over budget. */
function fullWorld(w: World) {
  fakeWorld(w, "two-calls");
  const view = w.performance;
  view.calls_measured = 11;
  view.tiles = view.tiles.map((tile) => (tile.state === "not_enough_data" ? { ...tile, p95: (tile.target ?? 1) * 0.8, p50: (tile.target ?? 1) * 0.6, state: "ok" as const, calls_needed: 0, trend_word: "steady" as const } : tile));
  const stage = (name: string, p95: number, budget: number, state: "ok" | "near" | "over") => ({ stage: name, p50_ms: Math.round(p95 * 0.6), p95_ms: p95, budget_ms: budget, state });
  view.stages = [stage("confirmed_text", 2300, 2500, "near"), stage("signals", 180, 250, "ok"), stage("retrieval", 700, 800, "near"), stage("first_token", 4400, 1500, "over"), stage("full_card", 7600, 9000, "ok"), stage("merge", 90, 150, "ok")];
}

async function performance(page: Page, state: State, width: number, query = "") {
  await page.setViewportSize({ width, height: 800 });
  await openWindow(page, `main${query}`, { fixedClock: true, world: (w) => (state === "bottleneck" ? fullWorld(w) : fakeWorld(w, state)) });
  await windowReady(page);
  // the shell opens the section on its shortcut; the page is found by its component, as pseudo-localised text has other words
  await expect(async () => {
    await page.keyboard.press("Meta+Digit8");
    await expect(page.locator('[data-component="cpt-noter-component-screen-performance"]')).toBeVisible({ timeout: 1000 });
  }).toPass();
  // 7 Days is the default; below the narrow breakpoint the period is a pop-up and has no tabs
  const week = page.getByRole("tab", { name: "7 Days" });
  if (!query && (await week.count())) await week.click();
}
const shot = async (page: Page, name: string) => {
  await page.mouse.move(0, 0);
  await page.evaluate(() => ((document.activeElement as HTMLElement | null)?.blur(), scrollTo(0, 0)));
  await settled(page);
  await expect(page).toHaveScreenshot(`${name}.png`);
};

for (const [width, px] of Object.entries(WIDTHS)) {
  test(`cpt-noter-component-screen-performance over budget at ${width}`, async ({ page }) => {
    await performance(page, "bottleneck", px);
    await expect(page.locator('[data-component="cpt-noter-component-ui-metric-tile"]').first()).toBeVisible();
    // below Wide the title wins: it is on screen, and the period and call type are in the » menu, not inline
    if (width !== "wide") {
      await expect(page.getByRole("heading", { name: "Performance", level: 1 })).toBeVisible();
      await expect(page.getByRole("tab", { name: "7 Days" })).toHaveCount(0);
      await expect(page.getByRole("button", { name: "More" })).toBeVisible();
    }
    await shot(page, `over-budget-${width}`);
  });
}

test.describe("cpt-noter-component-screen-performance states at wide", () => {
  for (const [name, state] of [["empty", "empty"], ["not-enough-data", "two-calls"], ["rollup-failed", "failed-rollup"]] as const) {
    test(name, async ({ page }) => {
      await performance(page, state, WIDTHS.wide);
      await shot(page, `${name}-wide`);
    });
  }

  test("a tile selected narrows the bottlenecks", async ({ page }) => {
    await performance(page, "bottleneck", WIDTHS.wide);
    await page.locator('[data-component="cpt-noter-component-ui-metric-tile"]').first().click();
    await expect(page.getByText(/filtered to/i)).toBeVisible();
    await shot(page, "metric-selected-wide");
  });

  for (const [name, media] of Object.entries(APPEARANCES)) {
    test(`over budget, ${name}`, async ({ page }) => {
      await page.emulateMedia(media);
      await performance(page, "bottleneck", WIDTHS.wide);
      await shot(page, `over-budget-${name}-wide`);
    });
  }

  test("over budget, German pseudo-localisation", async ({ page }) => {
    await performance(page, "bottleneck", WIDTHS.wide, "&pseudo=german");
    await shot(page, "over-budget-german-wide");
  });

  test("brief sheet, mapped and without a mapping", async ({ page }) => {
    await performance(page, "bottleneck", WIDTHS.wide);
    await page.getByRole("button", { name: "Export Improvement Brief…" }).click();
    const sheet = page.getByRole("dialog", { name: "Export Improvement Brief" });
    await expect(sheet.locator("pre")).toBeVisible();
    await shot(page, "brief-wide");
  });
});

test.describe("cpt-noter-component-screen-performance Call performance", () => {
  test("a call's ticks, from a bottleneck example", async ({ page }) => {
    await performance(page, "bottleneck", WIDTHS.wide);
    await page.locator('[data-component="cpt-noter-component-ui-bottleneck-row"]').first().getByRole("link").first().click();
    await expect(page.getByRole("button", { name: "Open Call" })).toBeVisible();
    await expect(page.getByRole("table")).toBeVisible();
    await shot(page, "call-performance-wide");
  });
});

// The brief sheet's Add Mapping… opens Settings on Repositories with its dialog prefilled with Noter.
test("cpt-noter-component-screen-performance Add Mapping prefilled in Settings, from the brief sheet", async ({ page }) => {
  await performance(page, "bottleneck", WIDTHS.wide);
  const settings = await settingsCompanion(page);
  await page.getByRole("button", { name: "Export Improvement Brief…" }).click();
  await page.getByRole("dialog", { name: "Export Improvement Brief" }).getByRole("button", { name: "Add Mapping…" }).click();
  const dialog = settings.getByRole("dialog", { name: "Add Mapping", exact: true });
  await expect(dialog.getByRole("textbox", { name: "Jira project or component" })).toHaveValue("Noter");
  await settled(settings);
  await expect(settings).toHaveScreenshot("add-mapping-prefilled-settings.png", { fullPage: true });
});
