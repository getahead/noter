// cpt-noter-seq-activity-review-proposals: after Accept or Reject the shared undo strip offers Undo for 10 s and ⌘Z
// reverses the decision (docs/DESIGN.md › Screen — Activity, AC-R2; ET #1572).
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
