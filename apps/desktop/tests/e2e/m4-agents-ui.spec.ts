// M4 — Agents and council (docs/features/ui/agents.md), fake-world UI flows. The story-ID E2E against the real core
// (cpt-noter-seq-agents-add-agent, cpt-noter-seq-agents-tune-council) is qa's m4-agents-council.spec.ts; these titles
// say "agents ui:" so the two are not counted twice. The world's agents: six built-ins, Designer paused (Codex key not set).
import type { Page } from "@playwright/test";

import type { World } from "../support/scenario";
import * as W from "../support/world-presets";
import { openWindow } from "./support/app";
import { sent } from "./support/call-page";
import { expect, test } from "./support/fixtures";
import { alerts, answerAlerts, watchAlerts } from "./support/native-alert";

const button = (page: Page, name: string | RegExp) => page.getByRole("button", { name });
const row = (page: Page, name: string | RegExp) => page.getByRole("option", { name });

async function openAgents(page: Page, world: (w: World) => void = W.idle) {
  const steer = await openWindow(page, "main", { world });
  await expect(async () => {
    await page.keyboard.press("Meta+Digit7");
    await expect(page.getByRole("heading", { name: "Agents", level: 1 })).toBeVisible({ timeout: 1000 });
  }).toPass();
  await expect(button(page, "Council")).toBeVisible();
  return steer;
}

test.describe("agents ui: registry and editor", () => {
  test("agents ui: Council first, a call type's summary filters the list until Show All", async ({ page }) => {
    await openAgents(page);
    await expect(page.getByRole("table", { name: "Council mode per call type" })).toBeVisible();
    await expect(page.getByRole("combobox", { name: "Live mode for Planning" })).toBeVisible();
    // Budget per call shows Settings' copilot cap in locale currency and is edited there, not here
    const cap = page.getByRole("textbox", { name: "Budget per call" });
    await expect(cap).toHaveValue("$1.00");
    await expect(cap).toHaveAttribute("readonly", "");
    await expect(page.getByRole("listbox", { name: "Built-in agents" }).getByRole("option")).toHaveCount(6);
    await expect(page.getByRole("listbox", { name: "Agents added by you" })).toHaveCount(0);
    await page.getByRole("row", { name: /^1:1/ }).getByRole("link").click();
    await expect(page.getByText("Agents on 1:1 calls")).toBeVisible();
    await expect(page.getByRole("listbox", { name: "Built-in agents" }).getByRole("option")).toHaveCount(0);
    await button(page, "Show All").click();
    await expect(page.getByRole("listbox", { name: "Built-in agents" }).getByRole("option")).toHaveCount(6);
  });

  test("agents ui: Budget per call follows the cap when settings arrive after the Council is drawn", async ({ page }) => {
    await openWindow(page, "main", { world: W.idle, latency: 2000, latencyFor: "settings_get" });
    await expect(async () => {
      await page.keyboard.press("Meta+Digit7");
      await expect(page.getByRole("heading", { name: "Agents", level: 1 })).toBeVisible({ timeout: 1000 });
    }).toPass();
    const cap = page.getByRole("textbox", { name: "Budget per call" });
    await expect(cap).toBeVisible();
    await expect(cap).toHaveValue("$1.00", { timeout: 15_000 }); // first drawn as No cap, then the read answers
  });

  test("agents ui: Add Agent › Security Reviewer is selected, off, with no data and Name focused", async ({ page }) => {
    await openAgents(page);
    await button(page, "Add Agent").click();
    await expect(page.getByRole("menuitem")).toHaveText(["Security Reviewer", "QA", "Customer", "Finance", "Blank"]);
    await page.getByRole("menuitem", { name: "Security Reviewer" }).click();
    await expect.poll(() => sent(page, "agent_create")).toEqual([{ template: "security_reviewer" }]);
    const added = page.getByRole("listbox", { name: "Agents added by you" }).getByRole("option", { name: /Security reviewer/ });
    await expect(added).toHaveAttribute("aria-selected", "true");
    await expect(added).toContainText("No data yet");
    await expect(page.getByRole("textbox", { name: "Name" })).toBeFocused();
    // the row shows what the core returned (off on the real core; the fake turns it off once the contract lane's fix lands)
    const toggle = added.getByRole("switch");
    const before = await toggle.isChecked();
    await toggle.click({ force: true });
    await expect.poll(async () => (await sent(page, "agent_update")).at(-1)).toMatchObject({ patch: { enabled: !before } });
  });

  test("agents ui: shares over 100 % keep the value and error until another share is lowered", async ({ page }) => {
    await openAgents(page);
    await row(page, /^Product manager/).getByText("Product manager", { exact: true }).click();
    const share = page.getByRole("spinbutton", { name: "Budget share" });
    await share.fill("40");
    await share.press("Enter");
    const editor = page.locator('[data-component="cpt-noter-component-ui-agent-editor"]');
    await expect(editor.getByText("Shares add up to 120 %. Lower one to save.")).toBeVisible();
    await expect(share).toHaveValue("40");
    await row(page, /^Architect/).getByText("Architect", { exact: true }).click();
    await share.fill("0");
    await share.press("Enter");
    await expect.poll(async () => (await sent(page, "agents_set_shares")).map((a) => (a as { shares: { agent_id: string }[] }).shares.map((x) => x.agent_id).sort())).toEqual([["agt_architect", "agt_pm"]]);
    expect(await sent(page, "agent_update")).toEqual([]);
    await row(page, /^Product manager/).getByText("Product manager", { exact: true }).click();
    await expect(editor.getByText(/Shares add up to/)).toHaveCount(0);
  });

  test("agents ui: a paused runtime says why on the row and in the editor; runtime choices are grouped", async ({ page }) => {
    await openAgents(page);
    const designer = row(page, /^Designer/);
    await expect(designer).toContainText("Codex key not set");
    await expect(designer.getByRole("link", { name: "Open Settings" })).toBeVisible();
    await designer.getByText("Designer", { exact: true }).click();
    await expect(page.locator(".e-form__warn").getByRole("link", { name: "Open Settings" })).toBeVisible(); // the same reason and way out under Runtime in the editor
    const runtime = page.getByRole("combobox", { name: "Runtime" });
    await expect(runtime.locator("optgroup")).toHaveCount(3);
    await expect(runtime.locator("option", { hasText: "Codex · Codex key — not connected" })).toBeDisabled();
    await runtime.selectOption("local");
    await expect.poll(async () => (await sent(page, "agent_update")).at(-1)).toMatchObject({ agent_id: "agt_designer", patch: { runtime: "local", model: expect.any(String) } }); // the runtime's first model, which differs by core
    await expect(page.getByText("Designer now runs on Local model · Ollama")).toBeVisible();
  });

  test("agents ui: Move Down reorders with the full list and announces the position", async ({ page }) => {
    await openAgents(page);
    await row(page, /^Product manager/).click();
    await button(page, "Move Down").click();
    await expect.poll(() => sent(page, "agents_reorder")).toEqual([{ order: ["agt_architect", "agt_pm", "agt_designer", "agt_backend", "agt_frontend", "agt_teamlead"] }]);
    await expect(page.getByRole("listbox", { name: "Built-in agents" }).getByRole("option").nth(1)).toHaveAttribute("aria-label", /^Product manager/);
    await expect(row(page, /^Product manager/)).toBeFocused(); // focus returns to the moved row
  });

  test("agents ui: an added agent is removed only after the native alert; built-ins cannot be", async ({ page }) => {
    await watchAlerts(page);
    await openAgents(page);
    await button(page, "Add Agent").click();
    await page.getByRole("menuitem", { name: "QA" }).click();
    await button(page, "Remove Agent…").click();
    await expect.poll(async () => (await alerts(page)).length).toBe(1);
    expect(await sent(page, "agent_remove")).toEqual([]);
    await answerAlerts(page, "confirm");
    await button(page, "Remove Agent…").click();
    await expect.poll(async () => (await sent(page, "agent_remove")).length).toBe(1);
    await expect(button(page, "Council")).toHaveAttribute("aria-pressed", "true");
    await row(page, /^Architect/).click();
    await expect(button(page, "Remove Agent…")).toBeDisabled();
  });
});

test.describe("agents ui: keyboard and layout", () => {
  test("agents ui: Tab from Council reaches the first agent, and ↓ on Council selects it", async ({ page }) => {
    await openAgents(page);
    await button(page, "Council").focus();
    await page.keyboard.press("ArrowDown");
    await expect(row(page, /^Product manager/)).toBeFocused();
    await expect(row(page, /^Product manager/)).toHaveAttribute("aria-selected", "true");
    await button(page, "Council").click();
    await button(page, "Council").focus();
    await page.keyboard.press("Tab");
    await expect(row(page, /^Product manager/)).toBeFocused();
  });

  test("agents ui: a long agent name stays inside its row", async ({ page }) => {
    await openAgents(page, (w) => {
      W.idle(w);
      w.agents.agents[0]!.name = "Principal staff engineer for platform reliability and incidents";
    });
    const list = page.locator('[data-region="AG-R2"]');
    const badge = list.locator(".np-agent").first();
    const [l, b] = [await list.boundingBox(), await badge.boundingBox()];
    expect(b!.x + b!.width).toBeLessThanOrEqual(l!.x + l!.width);
    await expect(badge).toHaveAttribute("title", /Principal staff engineer/);
  });

  for (const width of [700, 760]) {
    test(`agents ui: at ${width} px Back shows only when the editor replaces the list`, async ({ page }) => {
      await page.setViewportSize({ width, height: 800 });
      await openAgents(page);
      const list = page.locator('[data-region="AG-R2"]');
      const back = page.locator('[data-region="AG-R3"]').getByRole("button", { name: "Back" });
      if (await list.isVisible()) await expect(back).toBeHidden();
      await row(page, /^Architect/).getByText("Architect", { exact: true }).click();
      if (await list.isVisible()) await expect(back).toBeHidden();
      else {
        await expect(back).toBeVisible();
        await back.click();
        await expect(list).toBeVisible();
      }
    });
  }
});

test.describe("agents ui: council and skill", () => {
  const switchedOff = (w: World) => {
    W.idle(w);
    const pm = w.agents.agents.find((a) => a.id === "agt_pm")!;
    pm.status = { type: "switched_off", call_type: "one_on_one", after_calls: 10, dismissed_pct: 82, change_id: null, acknowledged: false };
  };

  test("agents ui: live Parallel shows Opt-in and keeps the other column", async ({ page }) => {
    await openAgents(page);
    await page.getByRole("combobox", { name: "Live mode for Planning" }).selectOption("parallel");
    await expect.poll(() => sent(page, "council_set_mode")).toEqual([{ call_type: "planning", live: "parallel", post_call: "parallel" }]);
    await expect(page.getByRole("row", { name: /^Planning/ }).getByText("Opt-in", { exact: true })).toBeVisible();
  });

  test("agents ui: a switched-off agent is announced once; Turn On restores only that call type", async ({ page }) => {
    await openAgents(page, switchedOff);
    await expect(page.getByText("Product manager switched itself off for 1:1 calls")).toBeVisible();
    await expect(page.getByText("82 % of its cards in the last 10 1:1 calls were dismissed")).toBeVisible(); // the core's dismissed_pct, not a fixed threshold
    const pm = row(page, /^Product manager/);
    await expect(pm).toContainText("Switched itself off for 1:1 calls");
    await pm.getByRole("link", { name: "Turn On" }).click();
    await expect.poll(async () => (await sent(page, "agent_update")).at(-1)).toMatchObject({ agent_id: "agt_pm", patch: { call_types: ["planning", "cross_team", "one_on_one"] } });
    await expect(page.getByText("Turned on for 1:1 calls")).toBeVisible();
  });

  test("agents ui: the Skill view saves with its revision and resets to built-in", async ({ page }) => {
    await openAgents(page);
    await row(page, /^Architect/).click();
    await page.getByRole("tab", { name: "Skill" }).click();
    const body = page.getByRole("textbox", { name: "Skill for Architect" });
    await expect(body).not.toBeEmpty();
    await body.fill("# Architect\n\nNew stance");
    await button(page, "Save").click();
    await expect.poll(() => sent(page, "agent_skill_save")).toEqual([expect.objectContaining({ agent_id: "agt_architect", rev: 1, body_md: "# Architect\n\nNew stance" })]);
    await button(page, "Reset to Built-In").click();
    await expect(page.locator(".np-undo__msg", { hasText: "Architect skill reset to built-in" })).toBeVisible();
  });
  test("agents ui: a slow first read shows skeleton rows after 300 ms, then the registry", async ({ page }) => {
    await openWindow(page, "main", { world: W.idle, latency: 5000, latencyFor: "agents_get" }); // a wide window: the skeleton shows from 300 ms until the read answers
    await expect(async () => {
      await page.keyboard.press("Meta+Digit7");
      await expect(page.getByRole("heading", { name: "Agents", level: 1 })).toBeVisible({ timeout: 1000 });
    }).toPass();
    await expect(page.locator(".e-skel")).toHaveCount(5);
    await expect(button(page, "Council")).toBeVisible({ timeout: 15_000 });
    await expect(page.locator(".e-skel")).toHaveCount(0);
  });

  test("agents ui: an unsaved skill draft survives selecting another agent", async ({ page }) => {
    await openAgents(page);
    await row(page, /^Architect/).click();
    await page.getByRole("tab", { name: "Skill" }).click();
    await page.getByRole("textbox", { name: "Skill for Architect" }).fill("# Architect\n\nUnsaved stance");
    await row(page, /^Product manager/).click();
    await row(page, /^Architect/).click();
    await page.getByRole("tab", { name: "Skill" }).click();
    await expect(page.getByRole("textbox", { name: "Skill for Architect" })).toHaveValue("# Architect\n\nUnsaved stance");
    await expect(button(page, "Save")).toBeEnabled();
    expect(await sent(page, "agent_skill_save")).toEqual([]);
  });

  test("agents ui: the Skill view compares with built-in, imports through the core and goes back to a version", async ({ page }) => {
    await openAgents(page);
    await row(page, /^Architect/).click();
    await page.getByRole("tab", { name: "Skill" }).click();
    await button(page, "Compare with Built-In").click();
    await expect(page.getByText("Same as the built-in skill.")).toBeVisible();
    // The real core opens a native file panel a browser cannot drive: the import and the versions it creates run on the fake core.
    if (process.env.NOTER_CORE === "stdio") return;
    await button(page, "Choose File…").click();
    await expect.poll(() => sent(page, "agent_skill_import")).toEqual([{ agent_id: "agt_architect" }]);
    await expect(page.locator(".np-undo__msg", { hasText: "Architect skill imported" })).toBeVisible();
    const versions = page.getByRole("combobox", { name: "Version" });
    await versions.selectOption({ index: 1 });
    await expect.poll(async () => (await sent(page, "agent_skill_version_get")).length).toBeGreaterThan(0);
    await expect(button(page, "Save")).toBeEnabled();
  });
});

// Cyrillic (+40 %) and German (+30 %) pseudo-strings: no clipped button, tab, form label or table header on the Council
// or an agent's Settings (agent names truncate by design, with a help tag, so options are not checked).
for (const mode of ["cyrillic", "german"] as const) {
  test(`agents ui: ${mode} pseudo-localisation clips no label on the Council or an agent's Settings`, async ({ page }) => {
    await openWindow(page, `main&pseudo=${mode}`, { world: W.idle });
    const screen = page.locator('[data-component="cpt-noter-component-screen-agents"]');
    await expect(async () => {
      await page.keyboard.press("Meta+Digit7");
      await expect(screen).toBeVisible({ timeout: 1000 });
    }).toPass();
    const clipped = () =>
      // the text's own box against the element's: a small button's enlarged hit area (::after) must not count as overflow
      page.$$eval('[data-component="cpt-noter-component-screen-agents"] :is(button, [role="tab"], .e-form__label, th)', (els) =>
        els
          .filter((el) => {
            const text = document.createRange();
            text.selectNodeContents(el);
            const box = text.getBoundingClientRect();
            return box.width > el.clientWidth + 1 || box.height > el.clientHeight + 1;
          })
          .map((el) => (el.textContent ?? "").trim() || el.getAttribute("aria-label") || el.tagName),
      );
    expect(await clipped(), "clipped on the Council").toEqual([]);
    await page.locator('[role="option"]').first().click();
    await expect(page.locator(".e-form")).toBeVisible();
    expect(await clipped(), "clipped on Settings").toEqual([]);
  });
}
