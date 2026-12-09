import { mkdir, readFile, readdir, rename, rmdir } from "node:fs/promises";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import type { CoreError, RepoList } from "../../src/core/bindings";
import { calls, settingsCompanion } from "./support/app";
import { sent } from "./support/call-page";
import { expect, test } from "./support/fixtures";
import { launch } from "./support/handoff-world";
import { pending } from "./support/milestone-pending";
import { openPerformance, real, tile, week } from "./support/performance-world";

async function openBrief(page: Page, mapped = true) {
  const steer = await openPerformance(page, "bottleneck");
  await page.getByRole("tab", { name: "7 Days" }).click();
  await expect(tile(page, "Answer card")).toContainText(/Over/);
  const opener = page.getByRole("button", { name: "Export Improvement Brief…" });
  if (!await opener.count()) pending("F-4 brief sheet", "M5");
  const folder = test.info().outputPath("Noter");
  await mkdir(folder, { recursive: true });
  if (mapped) await steer.invoke("repo_upsert", { key: "Noter", local_path: folder, default_tool: "claude_code" });
  let preview: { markdown?: string };
  try {
    preview = await steer.invoke("perf_brief", { ...week, action: { type: "preview" } }) as typeof preview;
  } catch (error) {
    if ((error as CoreError).code === "not_implemented") pending("P-5 perf_brief", "M5");
    throw error;
  }
  // The old fake handles every action as an export and returns a Downloads path even for Preview.
  if (!real && !("markdown" in preview) && "path" in preview) pending("X-2 brief preview", "M5");
  expect(preview.markdown).toMatch(/^#.+/m);
  const markdown = preview.markdown!;
  await opener.click();
  const sheet = page.getByRole("dialog", { name: "Export Improvement Brief" });
  await expect(sheet).toBeVisible();
  await expect(sheet.getByText(markdown, { exact: true })).toBeVisible();
  await expect.poll(() => sent(page, "perf_brief")).toContainEqual(expect.objectContaining({ ...week, action: { type: "preview" } }));
  return { sheet, steer, folder, markdown };
}

// @cpt-seq:cpt-noter-seq-performance-export-brief:p1
test.describe("cpt-noter-seq-performance-export-brief", () => {
  for (const [label, target] of [["Claude Code", "claude_code"], ["Codex", "codex"]] as const) {
    test(`perf_brief — open the measured seven-day brief in ${label} with the prompt awaiting Return`, async ({ page }) => {
      const { sheet, steer, folder, markdown } = await openBrief(page);
      expect(markdown).toMatch(/answer card/i);
      expect(markdown).toMatch(/9\.8\s*s/i);
      expect(markdown).toMatch(/\b9\s*s/i);
      expect(markdown).toMatch(/trend|wors(e|ening)/i);
      expect(markdown).toMatch(/session reset/i);
      expect(markdown).toMatch(/suggest|propos|next step|keep.*warm/i);
      await launch(steer, "terminal");
      await sheet.getByRole("button", { name: `Open in ${label}` }).click();
      await expect(sheet).toHaveCount(0);
      await expect.poll(() => sent(page, "perf_brief")).toContainEqual(expect.objectContaining({ ...week, action: { type: "open_in", target } }));
      if (real) {
        const log = await steer.invoke("harness.native_log", {}) as { launches: { target: string; cwd: string; path: string; prompt_file: string }[] };
        expect(log.launches).toHaveLength(1);
        const [request] = log.launches;
        expect(request).toMatchObject({ target, cwd: folder, path: "terminal" });
        expect(await readFile(request!.prompt_file, "utf8")).toBe(markdown);
      }
    });
  }

  test("Noter repository not mapped — choose a folder in Settings and enable both actions in the original sheet", async ({ page }) => {
    const { sheet, steer } = await openBrief(page, false);
    await expect(sheet).toContainText("No repository mapped for Noter");
    const claude = sheet.getByRole("button", { name: "Open in Claude Code" });
    const codex = sheet.getByRole("button", { name: "Open in Codex" });
    await expect(claude).toBeDisabled();
    await expect(codex).toBeDisabled();
    const settings = await settingsCompanion(page);
    await sheet.getByRole("button", { name: "Add Mapping…" }).click();
    await expect(settings.getByRole("option", { name: "Repositories" })).toHaveAttribute("aria-selected", "true");
    const mapping = settings.getByRole("dialog", { name: "Add Mapping", exact: true });
    await expect(mapping.getByRole("textbox", { name: "Jira project or component" })).toHaveValue(/^Noter$/i);
    await mapping.getByRole("button", { name: "Choose…" }).click();
    const folder = mapping.getByRole("textbox", { name: "Folder", exact: true });
    await expect(folder).not.toHaveValue("");
    const chosen = await folder.inputValue();
    await mapping.getByRole("button", { name: "Add Mapping", exact: true }).click();
    await expect(mapping).toHaveCount(0);
    await expect(settings.getByRole("row").filter({ hasText: chosen })).toContainText(/Noter/i);
    expect((await steer.invoke("repos_list", {}) as RepoList).mappings).toContainEqual(expect.objectContaining({ key: expect.stringMatching(/^noter$/i), local_path: chosen }));
    await page.bringToFront();
    await expect(claude).toBeEnabled();
    await expect(codex).toBeEnabled();
  });

  test("brief does not open — retain the preview and copy its complete Markdown after a clipboard failure", async ({ page }) => {
    const { sheet, steer, markdown } = await openBrief(page);
    if (real) await launch(steer, "terminal", { fail: [{ path: "terminal", code: "automation_denied" }] });
    else await steer.failNext("perf_brief", "automation_denied");
    await sheet.getByRole("button", { name: "Open in Claude Code" }).click();
    await expect(sheet).toContainText(/Couldn['’]t open Claude Code/);
    await expect(sheet.getByText(markdown, { exact: true })).toBeVisible();
    await page.evaluate(() => {
      let denied = true;
      Object.defineProperty(navigator, "clipboard", { configurable: true, value: {
        async writeText(text: string) {
          if (denied) { denied = false; throw new DOMException("Clipboard unavailable", "NotAllowedError"); }
          document.body.dataset.copied = text;
        },
      } });
    });
    const copy = sheet.getByRole("button", { name: "Copy as Prompt" });
    await copy.click();
    await expect(sheet).toContainText(/couldn['’]t copy|copy failed|unable to copy/i);
    await expect(sheet.getByRole("button", { name: "Copied" })).toHaveCount(0);
    await copy.click();
    await expect(sheet.getByRole("button", { name: "Copied" })).toBeVisible();
    expect(await page.locator("body").getAttribute("data-copied")).toBe(markdown);
    await expect(copy).toBeVisible();
  });

  test("the mapped repository disappears — keep Copy and mapping repair available without a launch", async ({ page }) => {
    const { sheet, steer, folder, markdown } = await openBrief(page);
    if (real) await rename(folder, `${folder}-moved`);
    else await steer.failNext("perf_brief", "repo_path_missing");
    await sheet.getByRole("button", { name: "Open in Claude Code" }).click();
    await expect(sheet.getByRole("button", { name: "Add Mapping…" })).toBeVisible();
    await expect(sheet.getByRole("button", { name: "Copy as Prompt" })).toBeEnabled();
    await expect(sheet.getByText(markdown, { exact: true })).toBeVisible();
    if (real) expect(await steer.invoke("harness.native_log", {})).toMatchObject({ launches: [] });
  });

  test("cancel Save as Markdown, recover from a write failure and save the unchanged preview", async ({ page }) => {
    const { sheet, steer, markdown } = await openBrief(page);
    const save = sheet.getByRole("button", { name: "Save as Markdown…" });
    let exportsDir: string | undefined;
    if (real) {
      const { path } = await steer.invoke("harness.data_dir", {}) as { path: string };
      exportsDir = join(path, "exports");
      await mkdir(exportsDir, { recursive: true });
      await steer.invoke("harness.cancel_next_save_panel", {});
    } else await steer.failNext("perf_brief", "cancelled");
    const before = exportsDir ? await readdir(exportsDir) : [];
    await save.click();
    await expect.poll(() => sent(page, "perf_brief")).toContainEqual(expect.objectContaining({ action: { type: "save_file" } }));
    await expect(save).toBeEnabled();
    if (exportsDir) expect(await readdir(exportsDir)).toEqual(before);
    let destination: string | undefined;
    if (exportsDir) {
      // Use this isolated host's own suggested filename. A directory there forces an actual write error.
      const { path } = await steer.invoke("perf_brief", { ...week, action: { type: "save_file" } }) as { path: string };
      expect(await readFile(path, "utf8")).toBe(markdown);
      await rename(path, test.info().outputPath("first-save.md"));
      await mkdir(path);
      destination = path;
    } else await steer.failNext("perf_brief", "disk_full");
    await save.click();
    await expect(sheet).toContainText(/disk|space|couldn['’]t save/i);
    await expect(sheet.getByText(markdown, { exact: true })).toBeVisible();
    if (destination) await rmdir(destination);
    await save.click();
    await expect.poll(async () => (await calls(page)).some((call) => call.name === "perf_brief" && call.completed && (call.args as {action: {type: string}}).action.type === "save_file")).toBe(true);
    if (exportsDir) {
      const written = (await readdir(exportsDir)).filter((name) => !before.includes(name));
      expect(written).toHaveLength(1);
      expect(await readFile(join(exportsDir, written[0]!), "utf8")).toBe(markdown);
    }
  });
});
