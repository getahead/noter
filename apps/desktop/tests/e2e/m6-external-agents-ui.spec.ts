// Settings › External Agents, the creation slice (docs/features/ui/external-agents.md; story
// cpt-noter-seq-settings-connect-external-agent): open the pane, add a grant, see its token once, copy the instructions.
import type { Page } from "@playwright/test";
import { openWindow } from "./support/app";
import { sent } from "./support/call-page";
import { command } from "./support/activity-story";
import { expect, test } from "./support/fixtures";

const connect = "cpt-noter-seq-settings-connect-external-agent";

async function openPane(page: Page) {
  const steer = await openWindow(page, "settings", { fixedClock: true });
  await page.getByRole("option", { name: "External Agents" }).click();
  return steer;
}

/** Replaces the clipboard with a recorder the test controls: the browser's own is permission-gated. */
async function clipboard(page: Page, fail = false) {
  await page.evaluate((reject) => {
    const g = globalThis as unknown as { __copied: string[] };
    g.__copied = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text: string) => (reject ? Promise.reject(new Error("denied")) : void g.__copied.push(text)) } });
  }, fail);
}
const copied = (page: Page) => page.evaluate(() => (globalThis as unknown as { __copied: string[] }).__copied);

test(`${connect} — Create: Read by default, the token once, copy once, then only metadata remains`, async ({ page }) => {
  await openPane(page);
  await expect(page.getByText("No external agents connected")).toBeVisible();
  await page.getByRole("button", { name: "Add Grant…" }).click();
  await expect(page.getByRole("radio", { name: /^Read Reads what the privacy mode allows/ })).toBeChecked();
  await page.getByRole("textbox", { name: "Name" }).fill("Claude Code");
  await page.getByRole("button", { name: "Create" }).click();
  const token = await page.getByRole("textbox", { name: "Token" }).inputValue();
  expect(token.length).toBeGreaterThan(8);
  expect(await sent(page, "external_grant_create")).toEqual([{ client_label: "Claude Code", access_level: "read" }]);
  await clipboard(page);
  await expect(page.getByText(/other apps on this mac can read the clipboard/i)).toBeVisible();
  await page.getByRole("button", { name: "Copy for Claude Code" }).click();
  await expect(page.getByText("Copied the Claude Code instructions.")).toBeVisible();
  const [text] = await copied(page);
  expect(text).toContain(token);
  expect(text).toContain("~/.claude.json");
  await expect(page.getByRole("button", { name: "Copy for Claude Code" })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Copy for Codex" })).toBeDisabled();
  await page.getByRole("button", { name: "Done" }).click();
  // the token left the page, and later reads carry metadata only
  await expect(page.locator("body")).not.toContainText(token);
  await expect(page.locator(".st-row").filter({ hasText: "Claude Code" })).toContainText(/read.*never used/i);
  expect(JSON.stringify(await command(page, "external_grant_list", {}, "settings"))).not.toContain(token);
  expect(JSON.stringify(await sent(page, "log_ui"))).not.toContain(token);
  await page.getByRole("button", { name: "Add Grant…" }).click();
  await expect(page.locator("body")).not.toContainText(token);
});

test(`${connect} — Refusals: a refused create keeps the form, a clipboard failure keeps the text to retry`, async ({ page }) => {
  const steer = await openPane(page);
  await page.getByRole("button", { name: "Add Grant…" }).click();
  await page.getByRole("textbox", { name: "Name" }).fill("Codex");
  await page.getByRole("radiogroup", { name: "Permission" }).getByText("Read and Edit", { exact: true }).click();
  await steer.failNext("external_grant_create", "internal");
  await page.getByRole("button", { name: "Create" }).click();
  await expect(page.getByText(/couldn.t create the grant/i)).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Name" })).toHaveValue("Codex");
  await expect(page.getByRole("radio", { name: /^Read and Edit Also changes/ })).toBeChecked();
  await page.getByRole("button", { name: "Create" }).click();
  await expect(page.getByRole("textbox", { name: "Token" })).toBeVisible();
  await clipboard(page, true);
  await page.getByRole("button", { name: "Copy for Codex" }).click();
  await expect(page.getByText(/select the text and copy it by hand/i)).toBeVisible();
  await expect(page.getByRole("button", { name: "Copy for Codex" })).toBeEnabled();
  await clipboard(page);
  await page.getByRole("button", { name: "Copy for Codex" }).click();
  expect((await copied(page))[0]).toContain("~/.codex/config.toml");
});

test(`${connect} — Last use: returning to the window rereads the grants`, async ({ page }) => {
  await openPane(page);
  const before = (await sent(page, "external_grant_list")).length;
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect.poll(async () => (await sent(page, "external_grant_list")).length).toBeGreaterThan(before);
});

test(`${connect} — Deep link: the pane sits fourth, after Models & Runtimes`, async ({ page }) => {
  await openWindow(page, "settings", { fixedClock: true });
  const names = await page.getByRole("listbox", { name: "Settings panes" }).getByRole("option").allTextContents();
  expect(names.map((n) => n.trim())[3]).toBe("External Agents");
  expect(names).toHaveLength(12);
});
