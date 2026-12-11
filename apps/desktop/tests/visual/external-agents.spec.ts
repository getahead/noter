// Screenshot specs of Settings › External Agents (docs/features/ui/external-agents.md › Test scenarios and screenshots):
// the empty and populated pane, the Add Grant sheet, the token face with its copy results and the load error, rendered
// against the fake core (its token is a fixed test-only string). Baselines come from the update-screenshots workflow only.
import { expect, test, type Page } from "@playwright/test";

import type { CommandName, ErrorCode } from "../../src/core/bindings";
import { openWindow } from "../e2e/support/app";
import { settled } from "./freeze";

async function pane(page: Page, fail?: { cmd: CommandName; code: ErrorCode }[]) {
  const steer = await openWindow(page, "settings", { fail });
  await page.getByRole("navigation", { name: "Settings panes" }).getByRole("option").filter({ hasText: "External Agents" }).first().click();
  await expect(page.locator('[data-region="ST-R2"]').getByRole("heading", { name: "External Agents", exact: true })).toBeVisible();
  return steer;
}
const shot = async (page: Page, name: string) => {
  await page.mouse.move(0, 0);
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await settled(page);
  await expect(page).toHaveScreenshot(`${name}.png`, { fullPage: true });
};
/** The browser's clipboard is permission-gated: a stub that resolves or rejects. */
const clipboard = (page: Page, reject: boolean) =>
  page.evaluate((r) => Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async () => (r ? Promise.reject(new Error("denied")) : undefined) } }), reject);
const add = async (page: Page, name: string, level?: string) => {
  await page.getByRole("button", { name: "Add Grant…" }).click();
  await page.getByRole("textbox", { name: "Name" }).fill(name);
  if (level) await page.getByRole("radiogroup", { name: "Permission" }).getByText(level, { exact: true }).click();
};

test.describe("cpt-noter-component-ui-external-agents-pane External Agents", () => {
  test("empty", async ({ page }) => {
    await pane(page);
    await expect(page.getByText("No external agents connected")).toBeVisible();
    await shot(page, "external-agents-empty");
  });

  test("list, one grant per level", async ({ page }) => {
    await pane(page);
    for (const [name, level] of [["Claude Code laptop", "Read and Edit"], ["Codex on the build Mac", undefined], ["Scratch agent", "Read, Edit and Delete"]] as const) {
      await add(page, name, level);
      await page.getByRole("button", { name: "Create" }).click();
      await page.getByRole("button", { name: "Done" }).click();
    }
    await expect(page.getByText("Never used")).toHaveCount(3);
    await expect(page.getByText("Read, Edit and Delete", { exact: true })).toBeVisible();
    await shot(page, "external-agents-list");
  });

  test("add grant form", async ({ page }) => {
    await pane(page);
    await add(page, "Claude Code laptop");
    await expect(page.getByRole("radio", { name: /^Read Reads what the privacy mode allows/ })).toBeChecked();
    await shot(page, "external-agents-form");
  });

  test("add grant refused keeps the form", async ({ page }) => {
    const steer = await pane(page);
    await add(page, "Claude Code laptop", "Read and Edit");
    await steer.failNext("external_grant_create", "internal");
    await page.getByRole("button", { name: "Create" }).click();
    await expect(page.getByText("Couldn't create the grant.")).toBeVisible();
    await shot(page, "external-agents-form-refused");
  });

  test("token and instructions", async ({ page }) => {
    await pane(page);
    await add(page, "Claude Code laptop", "Read and Edit");
    await page.getByRole("button", { name: "Create" }).click();
    await expect(page.getByRole("textbox", { name: "Token" })).toBeVisible();
    await expect(page.getByText("Other apps on this Mac can read the clipboard.")).toBeVisible();
    await shot(page, "external-agents-token");
  });

  test("token copied", async ({ page }) => {
    await pane(page);
    await add(page, "Claude Code laptop", "Read and Edit");
    await page.getByRole("button", { name: "Create" }).click();
    await clipboard(page, false);
    await page.getByRole("button", { name: "Copy for Claude Code" }).click();
    const feedback = page.getByText("Copied the Claude Code instructions.");
    await feedback.evaluate((el) => el.scrollIntoView({ block: "center" }));
    await expect(feedback).toBeInViewport({ ratio: 1 });
    await shot(page, "external-agents-token-copied");
  });

  test("token copy failed", async ({ page }) => {
    await pane(page);
    await add(page, "Claude Code laptop", "Read and Edit");
    await page.getByRole("button", { name: "Create" }).click();
    await clipboard(page, true);
    await page.getByRole("button", { name: "Copy for Codex" }).click();
    const feedback = page.getByText(/select the text and copy it by hand/);
    await feedback.evaluate((el) => el.scrollIntoView({ block: "center" }));
    await expect(feedback).toBeInViewport({ ratio: 1 });
    await shot(page, "external-agents-token-copy-failed");
  });

  test("load error", async ({ page }) => {
    await pane(page, [{ cmd: "external_grant_list", code: "internal" }]);
    await expect(page.getByText("Couldn't load external agents")).toBeVisible();
    // ST-R3: the banner is above the pane title
    const banner = await page.getByText("Couldn't load external agents").boundingBox();
    const heading = await page.locator('[data-region="ST-R2"]').getByRole("heading", { name: "External Agents", exact: true }).boundingBox();
    expect(banner!.y).toBeLessThan(heading!.y);
    await expect(page.getByRole("button", { name: "Try Again" })).toBeVisible();
    await shot(page, "external-agents-load-error");
  });
});
