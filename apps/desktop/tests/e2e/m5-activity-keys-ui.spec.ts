// cpt-noter-seq-activity-undo-batch: Return on the focused batch row expands it, as DESIGN says (Screen — Activity,
// responsibility scope; ET #1584).
import { expect, test } from "./support/fixtures";
import { button, openStory } from "./support/activity-story";

const undo = "cpt-noter-seq-activity-undo-batch";
const diff = '[data-component="cpt-noter-component-ui-diff-view"]';

test(`${undo} — Return expands the focused batch row to its 37 changes`, async ({ page }) => {
  await openStory(page, "activity-batch-37");
  await page.getByRole("radio", { name: "Jobs", exact: true }).click();
  const row = page.locator('[data-component="cpt-noter-component-ui-change-row"]').filter({ hasText: /shaman/i }).first();
  await row.focus();
  await row.press("Enter");
  await expect(page.locator(diff)).toHaveCount(37);
  await row.press("Enter");
  await expect(page.locator(diff)).toHaveCount(0);
  await expect(button(row, /show 37 changes/i)).toBeVisible();
});
