import type { Locator, Page } from "@playwright/test";
import type { CommandArgs, CommandName, CommandResults, CoreError, FakeWorld, WindowLabel } from "../../../src/core/bindings";
import { openWindow, steerFor } from "./app";
import { answered, awaitingM5, selectFixture, type ActivitySeed } from "./activity-m5";
import { fakeActivityFixture } from "./activity-world";
import { expect } from "./fixtures";

export const button = (inScope: Locator | Page, name: string | RegExp) => inScope.getByRole("button", { name, exact: true });

export async function command<C extends CommandName>(page: Page, cmd: C, args: CommandArgs[C], win?: WindowLabel): Promise<CommandResults[C]> {
  try {
    return await steerFor(page).invoke(cmd, args, win) as CommandResults[C];
  } catch (error) {
    if ((error as Partial<CoreError>).code === "not_implemented") return answered(cmd, { status: "error", error: error as CoreError });
    throw error;
  }
}

/** A read-only A-1 proposal template has no disclosure or decision controls. */
async function requireDecisions(page: Page) {
  const row = page.locator('[data-component="cpt-noter-component-ui-proposal-row"]').first();
  await expect(row).toBeVisible();
  if (await row.locator(".pc-chg__what").count() && !await row.locator("button, [aria-expanded]").count()
    && await row.getAttribute("aria-expanded") === null) awaitingM5("A-2 proposal controls");
}

export async function visit(page: Page, section: "Activity" | "Performance") {
  await page.getByRole("listitem", { name: new RegExp(`^${section}\\b`) }).click();
  const surface = page.getByRole("main", { name: section });
  const placeholder = surface.getByRole("heading", { name: `${section} is not built yet` });
  const feature = page.locator(`[data-component="cpt-noter-component-screen-${section.toLowerCase()}"]`);
  await expect(placeholder.or(feature).first()).toBeVisible();
  if (await placeholder.isVisible()) awaitingM5(`Waiting for the ${section} page`);
}

interface StoryOptions {
  change?: (w: FakeWorld) => void;
  window?: "main" | "settings";
  write?: "proposal_decide" | "proposal_always_for_term" | "job_run_now";
}

export async function openStory(page: Page, name: ActivitySeed, { change, window = "main", write }: StoryOptions = {}) {
  const steer = await openWindow(page, window, { fixedClock: true });
  await expect(page.getByRole(window === "main" ? "listitem" : "option").first()).toBeVisible();
  if (process.env.NOTER_CORE === "stdio") {
    await selectFixture(name, () => steer.invoke("harness.scenario", { name }));
    if (change) await selectFixture(name, () => steer.change(change));
    // The read and write sides land separately. A missing ID checks the write command
    // without changing the seeded story or counting a page invocation.
    if (write) {
      try {
        if (write === "proposal_decide") await command(page, write, { proposal_id: "chg_absent", rev: 1, decision: "reject" }, window);
        else if (write === "proposal_always_for_term") await command(page, write, { proposal_id: "chg_absent", always: true }, window);
        else await command(page, write, { job_id: "job_absent" }, window);
        throw new Error(`${write} accepted a missing record`);
      } catch (error) {
        if ((error as Partial<CoreError>).code !== "not_found") throw error;
      }
    }
  } else {
    await steer.change(w => {
      fakeActivityFixture(w, name);
      change?.(w);
      w.app.proposals.waiting = w.proposals.length;
      w.app.proposals.needs_attention = w.jobs.jobs.filter(j => j.last_run?.status === "failed").length;
    });
  }
  if (window === "settings") {
    await page.getByRole("option", { name: "Maintenance" }).click();
    const placeholder = page.getByText(/^Maintenance arrives in a later version/);
    await expect(placeholder.or(page.getByText("Nightly window", { exact: true })).first()).toBeVisible();
    if (await placeholder.isVisible()) awaitingM5("Waiting for the Maintenance pane");
    await command(page, "jobs_list", {});
  } else if (name === "activity-failed-rollup") {
    await command(page, "perf_overview", { period: "days7" });
    await visit(page, "Performance");
  } else {
    await command(page, "activity_get", { actor: "all" });
    await visit(page, "Activity");
    if (name === "activity-proposals") await requireDecisions(page);
  }
  return steer;
}
