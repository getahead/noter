// Settings › External Agents, the creation slice (docs/features/ui/external-agents.md; story
// cpt-noter-seq-settings-connect-external-agent): open the pane, add a grant, see its token once, copy the instructions.
import { createConnection } from "node:net";
import { createInterface } from "node:readline";
import type { ExternalGrantList } from "../../src/core/bindings";
import type { Page } from "@playwright/test";
import { openWindow } from "./support/app";
import { sent } from "./support/call-page";
import { command } from "./support/activity-story";
import { alerts, alertText, answerAlerts, watchAlerts } from "./support/native-alert";
import { expect, test } from "./support/fixtures";

// Token and clipboard views are deliberately exercised here.
test.use({ trace: "off", screenshot: "off", video: "off" });

test.beforeEach(({ trace, screenshot, video }) => {
  expect({ trace, screenshot, video }).toEqual({ trace: "off", screenshot: "off", video: "off" });
});

const connect = "cpt-noter-seq-settings-connect-external-agent";

const previewToken = "test-only-grant-preview";
const realCore = process.env.NOTER_CORE === "stdio";

async function openPane(page: Page, keepToken?: (token: string) => void) {
  const steer = await openWindow(page, "settings", {
    fixedClock: true,
    // Failed assertions can attach an accessibility snapshot even with traces turned off.
    externalGrantTokenForPage(token) {
      keepToken?.(token);
      return previewToken;
    },
  });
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
  if (realCore) expect(token === previewToken).toBe(true);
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
  await expect(page.locator(".st-row").filter({ hasText: "Claude Code" })).toContainText(/never used/i);
  await expect(page.getByRole("combobox", { name: "Level for Claude Code" })).toHaveValue("read");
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
  const panes = page.getByRole("listbox", { name: "Settings panes" }).getByRole("option");
  await expect(panes).toHaveCount(12);
  await expect(panes.nth(3)).toHaveText("External Agents");
});

async function createRow(page: Page, name = "Codex laptop") {
  await page.getByRole("button", { name: "Add Grant…" }).click();
  await page.getByRole("textbox", { name: "Name" }).fill(name);
  await page.getByRole("button", { name: "Create" }).click();
  const token = await page.getByRole("textbox", { name: "Token" }).inputValue();
  await page.getByRole("button", { name: "Done" }).click();
  return token;
}

test(`${connect} — Permission changes only after confirmation and refreshes the revision on conflict`, async ({ page }) => {
  const steer = await openPane(page);
  await createRow(page);
  const { grants: [grant] } = await steer.invoke("external_grant_list", {}, "settings") as ExternalGrantList;
  const level = page.getByRole("combobox", { name: "Level for Codex laptop" });
  await steer.failNext("external_grant_set_level", "internal");
  await level.selectOption("edit");
  await expect(page.getByText("Couldn't change the grant level.")).toBeVisible();
  await expect(level).toHaveValue("read");

  await steer.invoke("external_grant_set_level", { grant_id: grant!.id, access_level: "delete", rev: grant!.rev }, "settings");
  await level.selectOption("edit");
  await expect(page.getByText("The grant changed. Choose a level again.")).toBeVisible();
  await expect(level).toHaveValue("delete");
  const original = { grant_id: grant!.id, access_level: "edit", rev: grant!.rev };
  expect(await sent(page, "external_grant_set_level")).toEqual([original, original]);
  await level.selectOption("edit");
  await expect(level).toHaveValue("edit");
  await expect(page.getByRole("status").filter({ hasText: "Codex laptop is now Read and Edit" })).toHaveCount(1);
  expect(await sent(page, "external_grant_set_level")).toEqual([original, original, { ...original, rev: grant!.rev + 1 }]);
});

const revoke = "cpt-noter-seq-settings-revoke-external-agent";

test(`${revoke} — Cancel restores focus, refusal keeps the row, and confirmation ends an open client's access`, async ({ page }) => {
  await watchAlerts(page);
  let token: string | undefined;
  const steer = await openPane(page, (secret) => { token = secret; });
  const shownToken = await createRow(page);
  const { grants: [grant] } = await steer.invoke("external_grant_list", {}, "settings") as ExternalGrantList;
  if (realCore) {
    expect(shownToken === previewToken).toBe(true);
    expect(Boolean(token && token !== shownToken)).toBe(true);
  }
  const socket = realCore
    ? (await steer.invoke("harness.mcp_run", { tools: [] }) as { socket: string }).socket
    : undefined;
  const client = socket ? openExternalSocket(socket) : undefined;
  try {
    if (client) {
      expect(await client.send("external_authenticate", { token })).toMatchObject({ result: {} });
      expect(await client.send("list_commands", {})).toHaveProperty("result");
    }
    const button = page.getByRole("button", { name: "Revoke…" });
    await button.click();
    await expect.poll(() => alerts(page)).toHaveLength(1);
    expect(alertText((await alerts(page))[0]!)).toContain("Future access ends right away.");
    expect(alertText((await alerts(page))[0]!)).toContain("Codex laptop");
    await expect(button).toBeFocused();
    expect(await sent(page, "external_grant_revoke")).toEqual([]);

    await answerAlerts(page, "confirm");
    await steer.failNext("external_grant_revoke", "internal");
    await button.click();
    await expect(page.getByText("Couldn't revoke the grant.")).toBeVisible();
    await expect(button).toBeFocused();
    if (client) expect(await client.send("list_commands", {})).toHaveProperty("result");

    await answerAlerts(page, "cancel");
    await button.click();
    await expect.poll(() => alerts(page)).toHaveLength(3);
    await expect(button).toBeFocused();
    expect(await sent(page, "external_grant_revoke")).toEqual([{ grant_id: grant!.id }]);
    await expect(page.getByText("Couldn't revoke the grant.")).toBeVisible();

    await answerAlerts(page, "confirm");
    await button.click();
    await expect.poll(() => alerts(page)).toHaveLength(4);
    await expect(page.getByText("No external agents connected")).toBeVisible();
    await expect(page.getByRole("status").filter({ hasText: "Revoked Codex laptop" })).toHaveCount(1);
    await expect(page.getByRole("button", { name: "Add Grant…" })).toBeFocused();
    expect(await sent(page, "external_grant_revoke")).toEqual([{ grant_id: grant!.id }, { grant_id: grant!.id }]);
    if (client && socket) {
      // The core closes the authenticated connection on revocation and rejects a new one.
      expect(await client.send("invoke_command", { command: "app_snapshot", args: {} })).toBeNull();
      const fresh = openExternalSocket(socket);
      try {
        expect(await fresh.send("external_authenticate", { token })).toMatchObject({ error: { code: -32001 } });
      } finally {
        fresh.close();
      }
    }
  } finally {
    client?.close();
  }
});

test(`${revoke} — Out-of-order replies focus the next remaining row`, async ({ page }) => {
  await watchAlerts(page);
  await openPane(page);
  for (const name of ["Laptop A", "Laptop B", "Laptop C"]) await createRow(page, name);
  await answerAlerts(page, "confirm");

  const row = (name: string) => page.locator(".st-row").filter({ hasText: name });
  const button = (name: string) => row(name).getByRole("button", { name: "Revoke…" });
  // The first result reaches the UI only after the second row has been removed.
  await page.evaluate(() => {
    type Invoke = (...args: unknown[]) => Promise<unknown>;
    const w = window as unknown as {
      __noterInvoke?: Invoke;
      __noterFake: { invoke: Invoke };
      releaseRevoke: () => void;
    };
    const held = new Promise<void>((resolve) => { w.releaseRevoke = resolve; });
    let holdNext = true;
    const intercept = (invoke: Invoke, commandIndex: number): Invoke => async (...args) => {
      const hold = holdNext && args[commandIndex] === "external_grant_revoke";
      if (hold) holdNext = false;
      const result = await invoke(...args);
      if (hold) await held;
      return result;
    };
    if (w.__noterInvoke) w.__noterInvoke = intercept(w.__noterInvoke, 1);
    else w.__noterFake.invoke = intercept(w.__noterFake.invoke.bind(w.__noterFake), 0);
  });

  await button("Laptop A").click();
  await expect.poll(async () => (await sent(page, "external_grant_revoke")).length).toBe(1);
  await button("Laptop B").click();
  await expect(row("Laptop B")).toHaveCount(0);
  await expect(button("Laptop A")).toBeDisabled();
  await page.evaluate(() => (window as unknown as { releaseRevoke: () => void }).releaseRevoke());
  await expect(row("Laptop A")).toHaveCount(0);
  await expect(button("Laptop C")).toBeFocused();
});

function openExternalSocket(path: string) {
  const socket = createConnection(path);
  const stream = createInterface({ input: socket });
  const lines = stream[Symbol.asyncIterator]();
  let id = 0;
  let error: Error | undefined;
  socket.on("error", (e) => { error = e; });
  return {
    async send(method: string, params: unknown): Promise<unknown> {
      if (!socket.destroyed && !socket.readableEnded) socket.write(JSON.stringify({ jsonrpc: "2.0", id: ++id, method, params }) + "\n");
      const next = await lines.next();
      if (error) throw error;
      return next.done ? null : JSON.parse(next.value);
    },
    close() {
      stream.close();
      socket.destroy();
    },
  };
}
