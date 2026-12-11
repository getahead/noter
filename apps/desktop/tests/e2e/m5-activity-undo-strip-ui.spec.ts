// cpt-noter-seq-activity-review-proposals: after Accept, Reject or Always for This Term the shared undo strip offers Undo for 10 s
// and ⌘Z reverses the decision (docs/DESIGN.md › Screen — Activity, AC-R2; ET #1572, #1645).
import type { Page } from "@playwright/test";
import { sent } from "./support/call-page";
import { expect, test } from "./support/fixtures";
import { button, command, openStory } from "./support/activity-story";

const review = "cpt-noter-seq-activity-review-proposals";
const proposals = (page: Page) => page.locator('[data-component="cpt-noter-component-ui-proposal-row"]');
const strip = (page: Page) => page.locator('[data-component="cpt-noter-component-ui-undo-strip"]');
const queue = async (page: Page) => (await command(page, "proposals_list", { kinds: [], page: {} })).rows;

test(`${review} — Undo strip: Accept shows the strip with Undo and ⌘Z undoes the decision`, async ({ page }) => {
  await openStory(page, "activity-proposals", { write: "proposal_decide" });
  const row = proposals(page).filter({ hasText: /10k/i });
  await row.press("a");
  await expect(strip(page)).toContainText(/accepted/i);
  await expect(button(strip(page), "Undo")).toBeVisible();
  await page.keyboard.press("Meta+z");
  await expect(strip(page)).toContainText(/undone/i);
  expect(await sent(page, "change_undo")).toHaveLength(1);
});

test(`${review} — Undo strip: Reject shows the strip and its Undo restores the proposal`, async ({ page }) => {
  await openStory(page, "activity-proposals", { write: "proposal_decide" });
  const row = proposals(page).filter({ hasText: /10k/i });
  const id = (await queue(page)).find((p) => /10k/i.test(p.target.label))!.id;
  await row.press("r");
  await expect(strip(page)).toContainText(/rejected/i);
  await button(strip(page), "Undo").click();
  await expect.poll(async () => (await queue(page)).map((p) => p.id)).toContain(id);
});

// #1645: undoing Always for This Term returns to the state before it; deciding again re-applies both
test(`${review} — Undo strip: ⌘Z after Always for This Term takes the rule back and the proposal waits again`, async ({ page }) => {
  await openStory(page, "activity-proposals", { write: "proposal_always_for_term" });
  const always = async () => (await command(page, "glossary_list", {})).terms.find((t) => t.term === "ostor")?.always_apply ?? false;
  const before = await always();
  const row = proposals(page).filter({ hasText: /ostor/i });
  const id = (await queue(page)).find((p) => p.term === "ostor")!.id;
  await row.press("t");
  await button(row, "Save Rule").click();
  await expect(button(strip(page), "Undo")).toBeVisible();
  expect(await always()).toBe(true);

  await page.keyboard.press("Meta+z");

  await expect(strip(page)).toContainText(/undone/i);
  await expect.poll(always).toBe(before);
  await expect.poll(async () => (await queue(page)).map((p) => p.id)).toContain(id);
  // Redo is deciding again: T and Save Rule re-apply both
  const again = proposals(page).filter({ hasText: /ostor/i });
  await again.press("t");
  await button(again, "Save Rule").click();
  await expect.poll(always).toBe(true);
  await expect.poll(async () => (await queue(page)).map((p) => p.id)).not.toContain(id);
});
