// Agents (cpt-noter-component-screen-agents): Council, agent Settings, new agent, paused runtime, switched-off and Skill,
// rendered against the fake core. Baselines come from the update-screenshots workflow only.
import { expect, test, type Page } from "@playwright/test";

import type { World } from "../support/scenario";
import { openWindow, type CorePlan } from "../e2e/support/app";
import * as W from "../support/world-presets";
import { settled } from "./freeze";

const WIDTHS = { wide: 1400, medium: 1000, narrow: 700 } as const;

async function agents(page: Page, width: number, world: (w: World) => void = W.idle, plan: CorePlan = {}) {
  await page.setViewportSize({ width, height: 800 });
  await openWindow(page, "main", { world, ...plan });
  await expect(async () => {
    await page.keyboard.press("Meta+Digit7");
    await expect(page.getByRole("heading", { name: "Agents", level: 1 })).toBeVisible({ timeout: 1000 });
  }).toPass();
  await expect(page.getByRole("button", { name: "Council" })).toBeVisible();
}
const shot = async (page: Page, name: string, width: string) => {
  await page.mouse.move(0, 0);
  await page.evaluate(() => ((document.activeElement as HTMLElement | null)?.blur(), scrollTo(0, 0)));
  await settled(page);
  await expect(page).toHaveScreenshot(`${name}-${width}.png`);
};
const pick = (page: Page, name: string) => page.getByRole("option", { name: new RegExp(`^${name}`) }).getByText(name, { exact: true }).click();

for (const [width, px] of Object.entries(WIDTHS)) {
  test.describe(`cpt-noter-component-screen-agents Agents at ${width}`, () => {
    test("council", async ({ page }) => {
      await agents(page, px);
      await expect(page.getByRole("table", { name: "Council mode per call type" })).toBeVisible();
      await shot(page, "council", width);
    });

    test("agent settings", async ({ page }) => {
      await agents(page, px);
      await pick(page, "Architect");
      await expect(page.getByRole("tab", { name: "Settings" })).toBeVisible();
      await shot(page, "agent", width);
    });
  });
}

test.describe("cpt-noter-component-screen-agents Agents states at wide", () => {
  test("new agent", async ({ page }) => {
    await agents(page, WIDTHS.wide);
    await page.getByRole("button", { name: "Add Agent" }).click();
    await page.getByRole("menuitem", { name: "Security Reviewer" }).click();
    await expect(page.getByRole("listbox", { name: "Agents added by you" })).toBeVisible();
    await shot(page, "new-agent", "wide");
  });

  test("runtime unavailable", async ({ page }) => {
    await agents(page, WIDTHS.wide);
    await pick(page, "Designer");
    await expect(page.getByText("Codex key not set").first()).toBeVisible();
    await shot(page, "runtime", "wide");
  });

  test("switched off", async ({ page }) => {
    await agents(page, WIDTHS.wide, (w) => {
      W.idle(w);
      w.agents.agents.find((a) => a.id === "agt_designer")!.status = { type: "switched_off", call_type: "one_on_one", after_calls: 10, dismissed_pct: 82, change_id: null, acknowledged: false };
    });
    await expect(page.getByText("Designer switched itself off for 1:1 calls")).toBeVisible();
    await shot(page, "switched-off", "wide");
  });

  test("council filtered by a call type", async ({ page }) => {
    await agents(page, WIDTHS.wide);
    await page.getByRole("row", { name: /^1:1/ }).getByRole("link").click();
    await expect(page.getByText("Agents on 1:1 calls")).toBeVisible();
    await shot(page, "council-filtered", "wide");
  });

  test("council with live Parallel (Opt-in)", async ({ page }) => {
    await agents(page, WIDTHS.wide);
    await page.getByRole("combobox", { name: "Live mode for Planning" }).selectOption("parallel");
    await expect(page.getByText("Opt-in", { exact: true })).toBeVisible();
    await shot(page, "council-live-parallel", "wide");
  });

  test("skill", async ({ page }) => {
    await agents(page, WIDTHS.wide, W.idle, { fixedClock: true }); // the version picker shows the revision's date: freeze the clock
    await pick(page, "Architect");
    await page.getByRole("tab", { name: "Skill" }).click();
    await expect(page.getByRole("textbox", { name: "Skill for Architect" })).not.toBeEmpty();
    await shot(page, "skill", "wide");
  });
});

// AC 10: dark, Increase Contrast and Reduce motion on the Council and an agent's Settings, with the switched-off notice
// under Reduce motion (rows and banners change in place).
const APPEARANCES = {
  dark: { colorScheme: "dark", contrast: "no-preference" },
  "light-contrast": { colorScheme: "light", contrast: "more" },
  "dark-contrast": { colorScheme: "dark", contrast: "more" },
} as const;

for (const [name, media] of Object.entries(APPEARANCES)) {
  test.describe(`cpt-noter-component-screen-agents Agents appearance ${name}`, () => {
    test("council", async ({ page }) => {
      await page.emulateMedia(media);
      await agents(page, WIDTHS.wide);
      await expect(page.getByRole("table", { name: "Council mode per call type" })).toBeVisible();
      await shot(page, "council", `wide-${name}`);
    });

    test("agent settings", async ({ page }) => {
      await page.emulateMedia(media);
      await agents(page, WIDTHS.wide);
      await pick(page, "Architect");
      await expect(page.getByRole("tab", { name: "Settings" })).toBeVisible();
      await shot(page, "agent", `wide-${name}`);
    });
  });
}

test("cpt-noter-component-screen-agents Agents with Reduce motion: the switched-off notice and row", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await agents(page, WIDTHS.wide, (w) => {
    W.idle(w);
    w.agents.agents.find((a) => a.id === "agt_designer")!.status = { type: "switched_off", call_type: "one_on_one", after_calls: 10, dismissed_pct: 82, change_id: null, acknowledged: false };
  });
  await expect(page.getByText("Designer switched itself off for 1:1 calls")).toBeVisible();
  await shot(page, "switched-off", "wide-reduce-motion");
});
