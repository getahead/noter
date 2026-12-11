// Acceptance criteria 4-7 of docs/features/ui/activity.md: keyboard roving, announcements and timers, failure recovery
// without retries or text in log_ui, and the Maintenance defaults. German wrap is checked in tests/visual/activity.spec.ts.
import type { Page } from "@playwright/test";
import { sent } from "./support/call-page";
import { expect, test } from "./support/fixtures";
import { button, command, openStory } from "./support/activity-story";

const review = "cpt-noter-seq-activity-review-proposals";
const proposals = (page: Page) => page.locator('[data-component="cpt-noter-component-ui-proposal-row"]');
const ostor = (page: Page) => proposals(page).filter({ hasText: /ostor/i });
const diff = '[data-component="cpt-noter-component-ui-diff-view"]';
const strip = '[data-component="cpt-noter-component-ui-undo-strip"]';

test(`${review} — Keys: ↑/↓ rove, Return expands, A R T U act only on a focused row, Tab leaves the list`, async ({ page }) => {
  await openStory(page, "activity-proposals", { write: "proposal_decide" });
  const rows = proposals(page);
  await expect(rows).toHaveCount(3);
  await expect(page.locator('.ac-prop[tabindex="0"]')).toHaveCount(1); // one tab stop for the whole list
  await rows.first().focus();
  await page.keyboard.press("ArrowDown");
  await expect(rows.nth(1)).toBeFocused();
  await page.keyboard.press("ArrowUp");
  await expect(rows.first()).toBeFocused();
  await ostor(page).press("Enter");
  await expect(ostor(page).locator(diff).first()).toBeVisible();
  // outside a row, in an editor, the same keys are only text
  await page.getByRole("searchbox").focus();
  for (const key of ["a", "r", "t", "u"]) await page.keyboard.press(key);
  await page.waitForTimeout(300);
  expect(await sent(page, "proposal_decide")).toHaveLength(0);
  expect(await sent(page, "change_undo")).toHaveLength(0);
  await expect(page.getByText(/glossary rule/i)).toHaveCount(0);
  // Tab leaves the list instead of walking its rows
  await rows.last().focus();
  const inside = () => page.evaluate(() => !!document.activeElement?.closest('[data-component="cpt-noter-component-screen-activity"]'));
  let left = false;
  for (let i = 0; i < 25 && !left; i++) (await page.keyboard.press("Tab"), (left = !(await inside())));
  expect(left).toBe(true);
});

test(`${review} — Outcomes announce politely, hold while focused, and the strip never covers the row`, async ({ page }) => {
  test.setTimeout(60_000);
  await openStory(page, "activity-proposals", { write: "proposal_decide" });
  const row = ostor(page);
  await row.press("a");
  await expect(page.locator('[data-live="polite"]')).toContainText(/accepted/i);
  await expect(page.locator(strip)).toBeVisible();
  const [r, s] = [await row.boundingBox(), await page.locator(strip).boundingBox()];
  expect(r && s && r.y < s.y + s.height && s.y < r.y + r.height && r.x < s.x + s.width && s.x < r.x + r.width, "strip covers the row").toBeFalsy();
  // focus on the row holds the 10 s outcome past its time
  await page.waitForTimeout(10_500);
  await expect(row).toContainText(/accepted/i);
  await expect(button(row, "Undo")).toBeVisible();
});

test(`${review} — Failures: Try Again is offered, nothing retries by itself, and log_ui carries no row text`, async ({ page }) => {
  const steer = await openStory(page, "activity-proposals", { write: "proposal_decide" });
  const row = ostor(page);
  await row.press("Enter");
  await expect(row.locator(diff).first()).toBeVisible();
  await steer.failNext("proposal_decide", "internal");
  await row.press("a");
  await expect(row).toContainText(/couldn.t apply/i);
  await expect(button(row, "Try Again")).toBeVisible();
  await page.waitForTimeout(1_500);
  expect(await sent(page, "proposal_decide")).toHaveLength(1);
  const logs = await sent(page, "log_ui");
  expect(logs.length, "the failure is logged").toBeGreaterThan(0);
  const logged = JSON.stringify(logs);
  for (const text of ["ostor", "o-store", "o store", "21 spans", "14 transcripts"]) expect(logged.toLowerCase()).not.toContain(text);
  const spans = ((await command(page, "proposals_list", { kinds: [], page: {} })).rows.find((p) => p.term === "ostor") as unknown as { spans: { after: string; before: string }[] }).spans;
  for (const s of spans.slice(0, 5)) (expect(logged).not.toContain(s.after), expect(logged).not.toContain(s.before));
});

test(`${review} — Maintenance: the core's defaults (work waiting through live capture: maintenance-view.test.tsx and conformance m5-jobs)`, async ({ page }) => {
  await openStory(page, "activity-batch-37", { window: "settings" });
  await page.getByRole("option", { name: "Maintenance" }).click();
  await expect(page.getByRole("textbox", { name: "Window starts" })).toHaveValue("02:00");
  await expect(page.getByRole("textbox", { name: "Window ends" })).toHaveValue("05:00");
  await expect(page.getByRole("checkbox", { name: "Allow on battery" })).not.toBeChecked();
  await expect(page.getByRole("spinbutton", { name: "Backups kept" })).toHaveValue("7");
});
