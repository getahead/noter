// M2 — Speaker naming (docs/features/ui/speakers.md, DESIGN.md Call screen CS-R2 speaker label + rename popover, Call page
// PC-R9 speaker naming panel, Person picker). Real-core stories of cpt-noter-seq-call-screen-name-speaker (every path); the page story (S2) follows with its panel. The call window's typing focus (the non-activating panel becoming key for
// the popover field) is native: XCUITest test_cpt_noter_seq_call_screen_name_speaker; the webview parts are here. Written before
// the screens exist (tests first). Assumptions: the real core's unnamed speaker has one line, so counts are read from the core's
// speaker rows, not DESIGN's 12/14; the person to pick is Pavel (a participant of the fixture call; the real core offers no invite chip for it); `people_list` is M3
// (not_implemented), so Recent people is not asserted. Copy and labels are DESIGN's, never adjusted to the markup.
import type { Locator, Page } from "@playwright/test";

import { openWindow } from "./support/app";
import { navigate } from "./support/call-page";
import { expect, test } from "./support/fixtures";
import { sent } from "./support/call-page";
import * as S from "./support/speakers-world";
import * as W from "../support/world-presets";

const live = (page: Page, world: (w: Parameters<typeof W.idle>[0]) => void = () => {}) => openWindow(page, "call-screen", { world });
const transcript = (page: Page) => page.locator('[data-region="CS-R2"], [data-region="FP-R5"]');
const strip = (page: Page) => page.locator('[data-region="CS-R5"], [data-region="FP-R6"]');
const popover = (page: Page, name: string | RegExp) => page.getByRole("dialog", { name });
const panel = (page: Page) => page.locator('[data-region="PC-R9"]');
const rowOf = (page: Page, label: string) => panel(page).getByRole("group", { name: label });
const LINES = /\d+ lines?/;

test.describe("cpt-noter-seq-call-screen-name-speaker", () => {
  test("UI — happy path: click Speaker 3, Rename Speaker 3 with Name…, In this call and Whole call, ↓ + Return renames every line, the strip says Named Speaker 3 as Pavel · N lines, Esc closes", async ({ page }) => {
    await live(page);
    const focusRequests = (await sent(page, "window_show_call")).length;
    await transcript(page).getByRole("button", { name: "Speaker 3" }).first().click();
    const rename = popover(page, "Rename Speaker 3");
    await expect(rename.getByRole("combobox", { name: "Name…" })).toBeFocused();
    expect(await sent(page, "window_show_call")).toHaveLength(focusRequests + 1);
    await expect(rename).toContainText("In this call");
    await expect(rename.getByRole("radio", { name: "Whole call" })).toBeChecked();
    const log = transcript(page).locator('[data-component="cpt-noter-component-ui-transcript-view"]');
    await expect(log).toHaveAttribute("data-state", "detached"); // the log holds still under its popover instead of scrolling the label away

    await page.keyboard.press("ArrowDown");
    await expect(rename.getByRole("option", { selected: true })).toContainText(/Pavel|Anna|Dmitri/);
    await rename.getByRole("option", { name: /^Pavel/ }).click();
    await rename.getByRole("button", { name: "Rename" }).click();

    expect(await sent(page, "transcript_rename_speaker")).toEqual([
      expect.objectContaining({ call_id: S.CALL, speaker_id: "spk_3", scope: { type: "whole_call" }, person: expect.objectContaining({ type: "existing" }) }),
    ]);
    await expect(strip(page)).toContainText(new RegExp(`Named Speaker 3 as Pavel[^·]* · ${LINES.source}`));
    await expect(transcript(page).getByText("Speaker 3")).toHaveCount(0); // every line of the call carries the name
    await page.keyboard.press("Escape");
    await expect(rename).toHaveCount(0);
    await expect(log).toHaveAttribute("data-state", "following"); // and follows the call again once it closes
  });

  for (const latency of [0, 250]) {
    test(`UI — happy path: Return picks the highlighted person and renames without the mouse (IPC latency ${latency} ms)`, async ({ page }) => {
      await openWindow(page, "call-screen", { latency });
      await transcript(page).getByRole("button", { name: "Speaker 3" }).first().click();
      const rename = popover(page, "Rename Speaker 3");
      // Live Rename awaits window_show_call before mounting and focusing the picker.
      await expect(rename.getByRole("combobox", { name: "Name…" })).toBeFocused();
      const person = rename.getByRole("group", { name: "In this call", exact: true }).getByRole("option").first();
      await expect(person).toBeVisible();
      await page.keyboard.press("ArrowDown");
      await expect(person).toHaveAttribute("aria-selected", "true");
      await page.keyboard.press("Enter");
      await expect.poll(async () => (await sent(page, "transcript_rename_speaker")).length).toBe(1);
      expect(await sent(page, "transcript_rename_speaker")).toEqual([
        expect.objectContaining({ call_id: S.CALL, speaker_id: "spk_3", person: expect.objectContaining({ type: "existing" }) }),
      ]);
      await expect(strip(page)).toContainText(new RegExp(`Named Speaker 3 as [^·]* · ${LINES.source}`));
      await expect(transcript(page).getByText("Speaker 3")).toHaveCount(0);
    });
  }

  test("UI — CS-R1 participant chip opens Rename Speaker", async ({ page }) => {
    await live(page);
    await transcript(page).getByRole("button", { name: "Speaker 3" }).first().click();
    await expect(popover(page, "Rename Speaker 3")).toBeVisible();
  });

  test("UI — empty path: No matching person — Zoya shows No one called “Zoya” and New Person “Zoya”…, the form has Name and Email, Create and Name says You added Zoya and named Speaker 3 as Zoya", async ({ page }) => {
    await live(page);
    await transcript(page).getByRole("button", { name: "Speaker 3" }).first().click();
    const rename = popover(page, "Rename Speaker 3");
    await rename.getByRole("combobox", { name: "Name…" }).fill("Zoya");
    await expect(rename).toContainText("No one called “Zoya”");
    await expect(rename.getByRole("option", { name: "New Person “Zoya”…" })).toBeVisible();
    await page.keyboard.press("Enter"); // on New Person “Zoya”…
    for (const field of ["Name", "Email"]) await expect(rename.getByRole("textbox", { name: field })).toBeVisible();
    await expect(rename.getByRole("textbox", { name: "Role" })).toBeDisabled();
    await expect(rename.getByRole("textbox", { name: "Name" })).toHaveValue("Zoya");
    await expect(rename.getByRole("textbox", { name: "Name" })).toBeFocused(); // the list's combobox is gone: the form takes focus
    await rename.getByRole("textbox", { name: "Email" }).fill("zoya@example.com");
    await rename.getByRole("textbox", { name: "Name" }).press("Enter");

    expect(await sent(page, "transcript_rename_speaker")).toEqual([
      expect.objectContaining({ speaker_id: "spk_3", person: { type: "new", display_name: "Zoya", email: "zoya@example.com" } }),
    ]);
    await expect(strip(page)).toContainText(new RegExp(`You added Zoya and named Speaker 3 as Zoya · ${LINES.source}`));
    await expect(transcript(page).getByText("Speaker 3")).toHaveCount(0);
  });

  test("UI — duplicate path: Use remains available after the name field blurs", async ({ page }) => {
    await live(page);
    await transcript(page).getByRole("button", { name: "Speaker 3" }).first().click();
    const rename = popover(page, "Rename Speaker 3");
    const picker = rename.getByRole("combobox", { name: "Name…" });
    await picker.fill("Anna");
    await expect(rename.getByRole("option", { name: /^Anna/ }).first()).toBeVisible(); // the directory is loaded before the form opens
    await picker.fill("Zoya draft");
    await rename.getByRole("option", { name: /New Person/ }).click();
    await rename.getByRole("textbox", { name: "Name" }).fill("Anna Kuznetsova");
    await rename.getByRole("textbox", { name: "Name" }).press("Enter");
    const use = rename.getByRole("button", { name: /Use Anna/ });
    await expect(use).toBeVisible();
    await use.click();
    await expect.poll(async () => (await sent(page, "transcript_rename_speaker")).length).toBe(1);
    expect(((await sent(page, "transcript_rename_speaker"))[0].person as { type: string }).type).toBe("existing");
  });

  test("UI — duplicate path: Create Anyway remains available after the name field blurs", async ({ page }) => {
    await live(page);
    await transcript(page).getByRole("button", { name: "Speaker 3" }).first().click();
    const rename = popover(page, "Rename Speaker 3");
    const picker = rename.getByRole("combobox", { name: "Name…" });
    await picker.fill("Anna");
    await expect(rename.getByRole("option", { name: /^Anna/ }).first()).toBeVisible(); // the directory is loaded before the form opens
    await picker.fill("Zoya draft");
    await rename.getByRole("option", { name: /New Person/ }).click();
    await rename.getByRole("textbox", { name: "Name" }).fill("Anna Kuznetsova");
    await rename.getByRole("textbox", { name: "Name" }).press("Enter");
    const anyway = rename.getByRole("button", { name: "Create Anyway" });
    await expect(anyway).toBeVisible();
    await anyway.click();
    await expect.poll(async () => (await sent(page, "transcript_rename_speaker")).length).toBe(1);
    expect(((await sent(page, "transcript_rename_speaker"))[0].person as { type: string }).type).toBe("new");
  });

  test("UI — New person keyboard flow: ⌘N opens the form and Esc returns with the name", async ({ page }) => {
    await live(page);
    await transcript(page).getByRole("button", { name: "Speaker 3" }).first().click();
    const rename = popover(page, "Rename Speaker 3");
    await rename.getByRole("combobox", { name: "Name…" }).dispatchEvent("keydown", { key: "n", code: "KeyN", metaKey: true, bubbles: true });
    const name = rename.getByRole("textbox", { name: "Name" });
    await name.fill("Zoya draft");
    await rename.getByRole("textbox", { name: "Email" }).fill("draft@example.com");
    await page.keyboard.press("Escape");
    await expect(rename.getByRole("combobox", { name: "Name…" })).toHaveValue("Zoya draft");
  });

  test("UI — person picker Return selects a single matching person without ArrowDown", async ({ page }) => {
    await live(page);
    await transcript(page).getByRole("button", { name: "Speaker 3" }).first().click();
    const rename = popover(page, "Rename Speaker 3");
    const field = rename.getByRole("combobox", { name: "Name…" });
    await field.fill("Pavel Romanov");
    await expect(rename.getByRole("option", { selected: true })).toHaveCount(1);
    await page.keyboard.press("Enter");
    await expect.poll(async () => (await sent(page, "transcript_rename_speaker")).length).toBe(1);
    expect(((await sent(page, "transcript_rename_speaker"))[0].person as { type: string }).type).toBe("existing");
  });

  test("UI — error path: a failed rename keeps the draft and the focus, shows the error and retries only on Rename", async ({ page }) => {
    const steer = await live(page);
    await transcript(page).getByRole("button", { name: "Speaker 3" }).first().click();
    const rename = popover(page, "Rename Speaker 3");
    await rename.getByRole("combobox", { name: "Name…" }).fill("Pavel");
    await rename.getByRole("option", { name: /^Pavel/ }).click();
    await steer.failNext("transcript_rename_speaker", "not_found");
    await rename.getByRole("button", { name: "Rename" }).click();
    await expect(rename.getByRole("alert")).toBeVisible();
    await expect(rename.getByRole("combobox", { name: "Name…" })).toHaveValue(/Pavel/);
    expect(await sent(page, "transcript_rename_speaker")).toHaveLength(1); // no retry on its own
    await rename.getByRole("button", { name: "Rename" }).click();
    await expect.poll(async () => (await sent(page, "transcript_rename_speaker")).length).toBe(2);
  });

  test("UI — other path: Only this line renames that line and leaves the speaker's others as Speaker 3", async ({ page }) => {
    await live(page, (w) => {
      const snapshot = w.transcripts.find((x) => x.call_id === S.CALL)!;
      const source = snapshot.segments.find((x) => x.speaker.speaker_id === "spk_3")!;
      snapshot.segments.push({ ...structuredClone(source), id: "seg_live_999", t0_ms: source.t0_ms + 5000, t1_ms: source.t1_ms + 5000 });
      snapshot.speakers.find((x) => x.id === "spk_3")!.segment_count += 1;
    });
    const chosen = transcript(page).getByRole("button", { name: "Speaker 3" }).first();
    const line = chosen.locator("xpath=ancestor::*[@data-segment-id][1]");
    const segmentId = await line.getAttribute("data-segment-id");
    await chosen.click();
    const rename = popover(page, "Rename Speaker 3");
    await rename.getByRole("radio", { name: "Only this line" }).check();
    await rename.getByRole("option", { name: /^Pavel/ }).click();
    await rename.getByRole("button", { name: "Rename" }).click();
    expect(await sent(page, "transcript_rename_speaker")).toEqual([expect.objectContaining({ scope: expect.objectContaining({ type: "one_segment" }) })]);
    await expect(transcript(page).locator(`[data-segment-id="${segmentId}"]`)).toContainText("Pavel");
    await expect(transcript(page).getByText("Speaker 3", { exact: true })).toBeVisible();
  });
});

test.describe("cpt-noter-seq-call-page-name-speakers", () => {
  test("Re-run archive pass reports a conflict and keeps the transcript on screen", async ({ page }) => {
    const steer = await openWindow(page, "main", { world: W.idle });
    await navigate(page, "transcript", "call_backend");
    const body = page.locator('[data-region="PC-R5"]');
    await expect(body.getByText(/serving reads/i).first()).toBeVisible();
    const before = await body.innerText();
    await steer.failNext("archive_rerun", "conflict");
    await page.getByRole("button", { name: "More", exact: true }).click();
    await page.getByRole("menuitem", { name: "Re-run archive pass" }).click();
    await expect(page.getByRole("alert").filter({ hasText: "The archive could not be updated safely." })).toBeVisible();
    await expect.poll(() => body.innerText()).toBe(before);
    expect(await sent(page, "archive_rerun")).toEqual([expect.objectContaining({ call_id: "call_backend", expected_rev: expect.any(Number) })]);
  });

  const pick = async (row: Locator, q = "Pav") => {
    await row.getByRole("combobox", { name: "Name…" }).fill(q);
    await row.getByRole("option", { name: /^Pavel/ }).click();
  };
  const open = async (page: Page, world: (w: Parameters<typeof W.idle>[0]) => void = (w) => S.unnamed(w, 2)) => {
    const steer = await openWindow(page, "main", { world });
    await navigate(page, "transcript", S.CALL);
    await expect(page.locator('[data-region="PC-R5"]')).toBeVisible();
    return steer;
  };

  test("UI — happy path: Name speakers · 3 not named, Play Sample shows Playing…, typing Pav and picking Pavel fills Name…, Name says Named Speaker 3 as … · N lines with Undo", async ({ page }) => {
    await open(page);
    await expect(panel(page)).toContainText("Name speakers · 3 not named");
    const row = rowOf(page, "Speaker 3");
    await expect(row).toContainText(LINES);
    await row.getByRole("button", { name: "Play Sample" }).click();
    expect(await sent(page, "audio_play")).toEqual([expect.objectContaining({ call_id: S.CALL })]);
    await expect(row).toContainText("Playing…");

    await pick(row);
    await expect(row.getByRole("combobox", { name: "Name…" })).toHaveValue(/Pavel/);
    await row.getByRole("button", { name: "Name", exact: true }).click();
    expect(await sent(page, "transcript_name_speakers")).toEqual([
      expect.objectContaining({ call_id: S.CALL, assignments: [expect.objectContaining({ speaker_id: "spk_3", person: expect.objectContaining({ type: "existing" }) })] }),
    ]);
    await expect(page.getByText(new RegExp(`Named Speaker 3 as Pavel[^·]* · ${LINES.source}`))).toBeVisible();
    await expect(page.getByRole("button", { name: "Undo" })).toBeVisible();
    await expect(panel(page)).toContainText("Name speakers · 2 not named");
  });

  test("UI — error path: a refused sample returns the speaker row to Play Sample", async ({ page }) => {
    const steer = await open(page);
    await steer.failNext("audio_play", "internal");
    const row = rowOf(page, "Speaker 3");
    await row.getByRole("button", { name: "Play Sample" }).click();
    await expect.poll(async () => sent(page, "audio_play")).toHaveLength(1);
    await expect(row.getByRole("button", { name: "Play Sample" })).toBeVisible();
    await expect(row).not.toContainText("Playing…");
  });

  test("UI — happy path: the Summary tab shows the same Name speakers panel above the sections and naming there says Named Speaker 3 as Pavel", async ({ page }) => {
    await openWindow(page, "main", { world: (w) => S.unnamed(w, 2) });
    await navigate(page, "summary", S.CALL);
    await expect(panel(page)).toContainText("Name speakers · 3 not named");
    const row = rowOf(page, "Speaker 3");
    await pick(row);
    await row.getByRole("button", { name: "Name", exact: true }).click();
    await expect(page.getByText(new RegExp(`Named Speaker 3 as Pavel[^·]* · ${LINES.source}`))).toBeVisible();
    await expect(panel(page)).toContainText("Name speakers · 2 not named");
  });

  test("UI — switching calls resets hidden naming-panel state", async ({ page }) => {
    await openWindow(page, "main", { world: (w) => S.unnamed(w, 1) });
    await navigate(page, "summary", S.CALL);
    await expect(panel(page)).toContainText("Name speakers");
    await panel(page).getByRole("button", { name: "Hide ▴" }).click();
    await navigate(page, "summary", W.PAST_CALL);
    await navigate(page, "summary", S.CALL);
    await expect(panel(page)).toContainText("Name speakers");
  });

  test("UI — a speaker update keeps the naming panel hidden", async ({ page }) => {
    await openWindow(page, "main", { world: (w) => S.unnamed(w, 1), latency: 100 });
    await navigate(page, "summary", S.CALL);
    await expect(panel(page)).toContainText("Name speakers");
    await panel(page).getByRole("button", { name: "Hide ▴" }).click();
    await page.evaluate(async (callId) => {
      const args = { call_id: callId, assignments: [{ speaker_id: "spk_3", person: { type: "existing", person_id: "per_pavel" } }] };
      const g = globalThis as unknown as { __noterFake?: { invoke(command: string, args: unknown): Promise<unknown> }; __TAURI_INTERNALS__?: { invoke(command: string, payload: unknown): Promise<unknown> } };
      await (g.__noterFake ? g.__noterFake.invoke("transcript_name_speakers", args) : g.__TAURI_INTERNALS__!.invoke("transcript_name_speakers", { args }));
    }, S.CALL);
    await expect(panel(page)).toContainText("1 speaker not named");
    await expect(panel(page).getByRole("button", { name: "Show" })).toBeVisible();
  });

  test("UI — happy path: naming the last speaker says All speakers named · Undo, and Undo restores the row", async ({ page }) => {
    await open(page, () => {});
    await pick(rowOf(page, "Speaker 3"));
    await rowOf(page, "Speaker 3").getByRole("button", { name: "Name", exact: true }).click();
    await expect(panel(page)).toContainText("All speakers named");
    await page.getByRole("button", { name: "Undo" }).click();
    expect((await sent(page, "change_undo")).length).toBe(1);
    await expect(panel(page)).toContainText("Name speakers · 1 not named");
  });

  test("UI — empty path: Speaker skipped — Skip moves the row into Skipped (1), the count drops, Speaker 4 stays the label", async ({ page }) => {
    await open(page);
    await rowOf(page, "Speaker 4").getByRole("button", { name: "Skip" }).click();
    expect(await sent(page, "transcript_name_speakers")).toEqual([
      expect.objectContaining({ assignments: [expect.objectContaining({ speaker_id: "spk_4", person: null })] }),
    ]);
    await expect(panel(page)).toContainText("Skipped (1)");
    await expect(panel(page)).toContainText("Name speakers · 2 not named");
    await expect(rowOf(page, "Speaker 4")).toHaveCount(0);
  });

  test("UI — empty path: Audio no longer kept — no Play Sample, the first line and the count stay, typing and Name name the speaker from the text", async ({ page }) => {
    await open(page, (w) => (S.unnamed(w, 1), S.audioGone(w)));
    await expect(panel(page)).toContainText("Name speakers · 2 not named");
    await expect(panel(page).getByRole("button", { name: "Play Sample" })).toHaveCount(0);
    await expect(rowOf(page, "Speaker 3")).toContainText(LINES);
    await pick(rowOf(page, "Speaker 3"));
    await rowOf(page, "Speaker 3").getByRole("button", { name: "Name", exact: true }).click();
    expect(await sent(page, "audio_play")).toEqual([]);
    expect((await sent(page, "transcript_name_speakers")).length).toBe(1);
  });

  test("UI — other path: Name a skipped speaker later — Skipped (1) › Name… brings Speaker 4 back, typing opens the matches, Name says Named Speaker 4 as Pavel", async ({ page }) => {
    await open(page);
    await rowOf(page, "Speaker 4").getByRole("button", { name: "Skip" }).click();
    await panel(page).getByRole("button", { name: /Skipped \(1\)/ }).click();
    await panel(page).getByRole("button", { name: "Name…" }).click();
    const row = rowOf(page, "Speaker 4");
    await expect(row).toBeVisible();
    await pick(row);
    await row.getByRole("button", { name: "Name", exact: true }).click();
    await expect(page.getByText(new RegExp(`Named Speaker 4 as Pavel[^·]* · ${LINES.source}`))).toBeVisible();
  });

  test("UI — other path: Hide ▴ leaves 3 speakers not named · Show, Show brings the panel back", async ({ page }) => {
    await open(page);
    await panel(page).getByRole("button", { name: "Hide ▴" }).click();
    await expect(panel(page)).toContainText("3 speakers not named");
    await expect(panel(page).getByRole("button", { name: "Show" })).toBeVisible();
    await panel(page).getByRole("button", { name: "Show" }).click();
    await expect(panel(page)).toContainText("Name speakers · 3 not named");
  });

  test("UI — error path: a failed Name keeps the row with its chosen person and offers a retry", async ({ page }) => {
    const steer = await open(page);
    const row = rowOf(page, "Speaker 3");
    await pick(row);
    await steer.failNext("transcript_name_speakers", "not_found");
    await row.getByRole("button", { name: "Name", exact: true }).click();
    await expect(row.getByRole("alert")).toBeVisible();
    await expect(row.getByRole("combobox", { name: "Name…" })).toHaveValue(/Pavel/);
    expect(await sent(page, "transcript_name_speakers")).toHaveLength(1);
    await row.getByRole("button", { name: "Name", exact: true }).click();
    await expect.poll(async () => (await sent(page, "transcript_name_speakers")).length).toBe(2);
  });
});


test("cpt-noter-seq-call-page-name-speakers — selected text menu offers Copy and Fix Term…", async ({ page }) => {
  await openWindow(page, "main");
  await navigate(page, "transcript", S.CALL);
  const line = page.locator('[data-region="PC-R5"] .cw-seg').filter({ has: page.locator('.cw-seg__text') }).first();
  const text = line.locator('.cw-seg__text');
  await text.dblclick();
  const selected = await page.evaluate(() => getSelection()?.toString());
  expect(selected).toBeTruthy();
  await text.click({ button: "right" });
  const menu = page.getByRole("menu", { name: "Fix Term…" });
  await expect(menu.getByRole("menuitem", { name: "Copy", exact: true })).toBeVisible();
  await expect(menu.getByRole("menuitem", { name: "Fix Term…", exact: true })).toBeVisible();
  await expect(page.getByRole("dialog", { name: "Fix term", exact: true })).toHaveCount(0);
  await page.evaluate(() => {
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text: string) => { document.body.dataset.copied = text; } } });
  });
  await menu.getByRole("menuitem", { name: "Copy", exact: true }).click();
  await expect(menu).toHaveCount(0);
  expect(await page.locator("body").getAttribute("data-copied")).toBe(selected);
});

// split from the Copy test above: one long flow ran past the test budget on a loaded machine (#1659)
test("cpt-noter-seq-call-page-name-speakers — keyboard Fix Term on a selection fixes the line, Heard as reopens it and Undo restores it", async ({ page }) => {
  await openWindow(page, "main");
  await navigate(page, "transcript", S.CALL);
  const line = page.locator('[data-region="PC-R5"] .cw-seg').filter({ has: page.locator('.cw-seg__text') }).first();
  const text = line.locator('.cw-seg__text');
  const menu = page.getByRole("menu", { name: "Fix Term…" });
  await line.focus();
  await text.dblclick();
  const selected = await page.evaluate(() => getSelection()?.toString());
  expect(selected).toBeTruthy();
  await line.focus();
  await page.keyboard.press("Shift+F10");
  await expect(menu).toBeVisible();
  await menu.getByRole("menuitem", { name: "Fix Term…", exact: true }).click();
  const fix = page.getByRole("dialog", { name: "Fix term", exact: true });
  await expect(fix).toBeVisible();
  await expect(fix).toContainText(selected!);
  await expect(fix.getByRole("combobox", { name: "Language", exact: true })).toBeDisabled();
  await expect(fix.getByRole("textbox", { name: "Correct term" })).toHaveValue(selected!);
  await fix.getByRole("textbox", { name: "Correct term" }).fill("");
  await expect(fix.getByRole("button", { name: "Fix", exact: true })).toBeDisabled();
  await fix.getByRole("textbox", { name: "Correct term" }).fill("corrected");
  await fix.getByRole("button", { name: "Fix", exact: true }).click();
  await expect(fix).toHaveCount(0);
  await expect(text).toContainText("corrected");
  const corrected = text.getByRole("button", { name: "Heard as “" + selected + "”" });
  await expect(corrected).toBeVisible();
  await corrected.click();
  await expect(page.getByRole("dialog", { name: "Fix term", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  expect(await sent(page, "transcript_fix_term")).toEqual([expect.objectContaining({ replacement: "corrected" })]);
  await page.getByRole("button", { name: "Undo" }).click();
  await expect(text).not.toContainText("corrected");
  await expect(text).toContainText(selected!);
  expect((await sent(page, "change_undo")).length).toBe(1);
});

test("cpt-noter-seq-call-screen-name-speaker — live confirmed words offer Fix Term from the selection menu", async ({ page }) => {
  await live(page);
  const line = transcript(page).locator("[data-segment-id]").first();
  const text = line.locator(".cw-seg__text");
  await text.evaluate((el) => {
    const range = document.createRange();
    range.selectNodeContents(el.firstChild!);
    const selection = window.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(range);
    el.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2 }));
  });
  const menu = page.getByRole("menu", { name: "Fix Term…" });
  await expect(menu.getByRole("menuitem", { name: "Fix Term…", exact: true })).toBeVisible();
  await menu.getByRole("menuitem", { name: "Fix Term…", exact: true }).click();
  await expect(page.getByRole("dialog", { name: "Fix term", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
});

/** No scripted lines after the snapshot: S.CALL is the live call, whose script the fake streams into the transcript (the real core plays none). */
const still = (w: Parameters<typeof W.idle>[0]) => void (process.env.NOTER_CORE !== "stdio" && ((w as unknown as { live_script: unknown[] }).live_script = []));

test("cpt-noter-flow-ui-live-transcript-stored — the stored transcript is one Tab stop; ↑/↓, Home/End and ⌘↑/⌘↓ move between lines", async ({ page }) => {
  await openWindow(page, "main", { world: still }); // "the last line" must not move while the keys walk
  await navigate(page, "transcript", S.CALL);
  const lines = page.locator('[data-region="PC-R5"] [data-segment-id]');
  const stops = page.locator('[data-region="PC-R5"] [data-segment-id][tabindex="0"]');
  await expect(lines.nth(1)).toBeVisible();
  await expect(stops).toHaveCount(1);
  await expect(lines.first()).toHaveAttribute("tabindex", "0");
  await lines.first().focus();
  await page.keyboard.press("ArrowDown");
  await expect(lines.nth(1)).toBeFocused();
  await expect(lines.nth(1)).toHaveAttribute("tabindex", "0"); // the stop follows focus
  await expect(stops).toHaveCount(1);
  await page.keyboard.press("ArrowUp");
  await expect(lines.first()).toBeFocused();
  await page.keyboard.press("Meta+ArrowDown");
  await expect(lines.last()).toBeFocused();
  await page.keyboard.press("Meta+ArrowUp");
  await expect(lines.first()).toBeFocused();
  await page.keyboard.press("End");
  await expect(lines.last()).toBeFocused();
  await page.keyboard.press("Home");
  await expect(lines.first()).toBeFocused();
  await page.keyboard.press("Meta+KeyF");
  const find = page.getByPlaceholder("Find in transcript");
  await expect(find).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(lines.first()).toBeFocused();
});

test("cpt-noter-flow-ui-live-transcript-stored — Esc on the find bar returns focus to the line it was opened from, not the first line", async ({ page }) => {
  await openWindow(page, "main", { world: still });
  await navigate(page, "transcript", S.CALL);
  const lines = page.locator('[data-region="PC-R5"] [data-segment-id]');
  await expect(lines.nth(1)).toBeVisible();
  await lines.first().focus();
  await page.keyboard.press("ArrowDown");
  await expect(lines.nth(1)).toBeFocused();
  await page.keyboard.press("Meta+KeyF");
  await expect(page.getByPlaceholder("Find in transcript")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(lines.nth(1)).toBeFocused();
});

test("cpt-noter-flow-ui-speakers-fix-term — Esc on the Fix Term menu and on the popover returns focus to the line", async ({ page }) => {
  await openWindow(page, "main");
  await navigate(page, "transcript", S.CALL);
  const line = page.locator('[data-region="PC-R5"] .cw-seg').filter({ has: page.locator('.cw-seg__text') }).first();
  await line.locator(".cw-seg__text").dblclick();
  await line.focus();
  await page.keyboard.press("Shift+F10");
  const menu = page.getByRole("menu", { name: "Fix Term…" });
  await expect(menu).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(menu).toHaveCount(0);
  await expect(line).toBeFocused();
  await line.locator(".cw-seg__text").dblclick(); // the click moved the selection and focus
  await line.focus();
  await page.keyboard.press("Shift+F10");
  await expect(menu).toBeVisible();
  await menu.getByRole("menuitem", { name: "Fix Term…", exact: true }).click();
  const fix = page.getByRole("dialog", { name: "Fix term", exact: true });
  await expect(fix).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(fix).toHaveCount(0);
  await expect(line).toBeFocused();
});

test("cpt-noter-seq-call-page-name-speakers — the native Edit menu's Fix Term… follows the selected words", async ({ page }) => {
  await openWindow(page, "main");
  await navigate(page, "transcript", S.CALL);
  const text = page.locator('[data-region="PC-R5"] .cw-seg .cw-seg__text').first();
  const lastEnabled = async () => (await sent(page, "window_set_fix_term_enabled")).at(-1);
  await text.dblclick();
  await expect.poll(lastEnabled).toEqual({ enabled: true });
  await page.evaluate(() => getSelection()?.removeAllRanges());
  await expect.poll(lastEnabled).toEqual({ enabled: false });
});

test("cpt-noter-seq-call-page-name-speakers — stale Fix Term refreshes the span and requires reselection", async ({ page }) => {
  const steer = await openWindow(page, "main");
  await navigate(page, "transcript", S.CALL);
  const text = page.locator('[data-region="PC-R5"] .cw-seg__text').first();
  await text.dblclick();
  await text.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Fix Term…", exact: true }).click();
  const fix = page.getByRole("dialog", { name: "Fix term", exact: true });
  const draft = fix.getByRole("textbox", { name: "Correct term" });
  await draft.fill("corrected");
  await steer.failNext("transcript_fix_term", "invalid_input");
  await fix.getByRole("button", { name: "Fix", exact: true }).click();
  await expect(fix).toContainText("Select the words again");
  await expect(draft).toHaveValue("corrected");
  await expect(fix.getByRole("button", { name: "Fix", exact: true })).toBeDisabled();
  expect(await sent(page, "transcript_span")).toHaveLength(1);
  await draft.fill("another correction");
  await draft.press("Enter");
  await expect(fix).toContainText("Select the words again");
  expect(await sent(page, "transcript_fix_term")).toHaveLength(1);
});

test("cpt-noter-seq-call-page-split-line — split a stored line, read History, then undo", async ({ page }) => {
  await openWindow(page, "main");
  await navigate(page, "transcript", W.PAST_CALL);
  const row = page.locator('[data-segment-id="seg_backend_001"]');
  const text = row.locator(".cw-seg__text");
  const original = "Давайте начнём с ostor: что с бакетами после рестарта?";
  await expect(text).toHaveText(original);
  const word = await text.evaluate((el) => {
    const word = document.createRange();
    word.setStart(el.firstChild!, 8);
    word.setEnd(el.firstChild!, 14);
    const box = word.getBoundingClientRect();
    return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
  });
  await page.mouse.click(word.x, word.y, { button: "right" });
  await page.getByRole("menuitem", { name: "Split Line Here", exact: true }).click();
  const split = popover(page, /^Split line at /);
  await expect(split.getByRole("combobox", { name: "Second part" })).toHaveValue("new");
  await split.getByRole("button", { name: "Split", exact: true }).click();
  await expect(text).toHaveText("Давайте");
  await expect(page.locator('[data-region="PC-R5"] .cw-seg__text').getByText(original.slice(8), { exact: true })).toBeVisible();
  await expect.poll(async () => (await sent(page, "transcript_split_segment")).length).toBe(1);
  const undo = page.getByRole("button", { name: "Undo", exact: true });
  await expect(undo).toBeVisible();
  await undo.click();
  await expect(text).toHaveText(original);
  await navigate(page, "history", W.PAST_CALL);
  await expect(page.getByText(/Split a line at/).first()).toBeVisible();
});


test("cpt-noter-seq-call-page-split-line — a stale preview asks the user to pick a word again", async ({ page }) => {
  const core = await openWindow(page, "main");
  await navigate(page, "transcript", W.PAST_CALL);
  const row = page.locator('[data-segment-id="seg_backend_001"]');
  const text = row.locator(".cw-seg__text");
  await expect(text).toContainText("Давайте начнём");
  await row.focus();
  await text.evaluate((el) => getSelection()!.setBaseAndExtent(el.firstChild!, 8, el.firstChild!, 14));
  await page.keyboard.press("Shift+F10");
  await page.getByRole("menuitem", { name: "Split Line Here", exact: true }).click();
  const split = popover(page, /^Split line at /);
  await expect(split).toBeVisible();
  await core.invoke("transcript_fix_term", {
    call_id: W.PAST_CALL, segment_id: "seg_backend_001", range: { start: 0, end: 7 },
    replacement: "Сначала", add_to_glossary: false,
  });
  await split.getByRole("button", { name: "Split", exact: true }).click();
  await expect(page.getByRole("alert").getByText(/Choose a word in the current transcript/)).toBeVisible();
  await expect(text).toContainText("Сначала начнём");
});
