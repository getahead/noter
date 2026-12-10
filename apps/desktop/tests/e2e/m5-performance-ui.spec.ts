import type { CallPerf, CallRow, CoreError, Page as CorePage } from "../../src/core/bindings";
import { calls } from "./support/app";
import { openSummary, sent } from "./support/call-page";
import { expect, test } from "./support/fixtures";
import { pending } from "./support/milestone-pending";
import { openPerformance, overview, seed, tile } from "./support/performance-world";

// @cpt-seq:cpt-noter-seq-performance-find-bottleneck:p1
test.describe("cpt-noter-seq-performance-find-bottleneck", () => {
  test("perf_overview and perf_call — filter the over-budget Answer card and inspect its late ticks", async ({ page }) => {
    const steer = await openPerformance(page, "bottleneck");
    await page.getByRole("tab", { name: "7 Days" }).click();
    const answer = tile(page, "Answer card");
    await expect(answer).toContainText(/9\.8\s*s/);
    await expect(answer).toContainText(/(?:≤|target)\s*9\s*s/i);
    await expect(answer).toContainText(/\bOver\b/);

    const timeline = page.locator('[data-component="cpt-noter-component-ui-stage-timeline"][data-variant="aggregate"]');
    if (!await timeline.count()) pending("F-1 aggregate stage timeline", "M5");
    const view = await overview(steer);
    const bottlenecks = page.locator('[data-component="cpt-noter-component-ui-bottleneck-row"]');
    await expect(bottlenecks).toHaveCount(view.bottlenecks.length);
    await answer.click();
    await expect(page.getByText(/filtered to Answer card/i)).toBeVisible();
    await expect(page.getByRole("button", { name: "Clear", exact: true })).toBeVisible();
    const stageRow = timeline.locator("button").filter({ hasText: "Claude first token" });
    await expect(stageRow).toContainText(/4\.4\s*s/);
    await expect(stageRow).toContainText(/1\.5/);
    await expect(stageRow).toHaveAttribute("data-state", /over/);
    await expect(stageRow.locator(".e-stl__fill")).toHaveCSS("background-image", /repeating-linear-gradient/);

    const matching = view.bottlenecks.filter((row) => "metrics" in row && Array.isArray(row.metrics) && row.metrics.includes("answer_card"));
    await expect(bottlenecks).toHaveCount(matching.length);
    const ranked = bottlenecks.first();
    await expect(ranked).toContainText("Claude first token after session reset");
    const example = matching[0]!.example_calls[0]!;
    const link = ranked.getByText(example.title, { exact: false });
    if (!await link.count()) pending("F-2 example-call drill-down", "M5");
    let detail: CallPerf;
    try {
      detail = await steer.invoke("perf_call", { call_id: example.id }) as CallPerf;
    } catch (error) {
      if ((error as CoreError).code === "not_implemented") pending("P-4 perf_call", "M5");
      throw error;
    }
    const late = detail.ticks.filter((tick) => tick.late);
    expect(late.length).toBeGreaterThan(0);
    expect(late.length).toBeLessThan(detail.ticks.length);
    await link.click();
    await expect.poll(() => sent(page, "perf_call")).toContainEqual({ call_id: example.id });
    const rows = page.getByRole("table").locator("tbody tr");
    await expect(rows).toHaveCount(detail.ticks.length);
    const all = await rows.allTextContents();
    const marked = all.filter((text, i) => {
      expect(/over budget/i.test(text)).toBe(detail.ticks[i]!.late);
      return detail.ticks[i]!.late;
    });
    await page.getByRole("checkbox", { name: "Over budget only" }).check({ force: true });
    await expect(rows).toHaveText(marked);
    await page.getByRole("button", { name: "Back", exact: true }).click();
    await expect(page.getByText(/filtered to Answer card/i)).toBeVisible();
  });

  test("no calls yet — the machine stays visible and measurements replace the empty page", async ({ page }) => {
    const steer = await openPerformance(page, "empty");
    await expect(page.getByText("Performance appears after your first call.", { exact: true })).toBeVisible();
    await expect(page.getByText("Noter measures every stage of each call on this Mac and compares it with the targets in the PRD.")).toBeVisible();
    await expect(tile(page, "Answer card")).toHaveCount(0);
    const view = await overview(steer);
    if (!("machine" in view) || !view.machine) pending("C-7 machine profile", "M5");
    if (await page.getByRole("toolbar").getByText("0 calls measured", { exact: true }).count()) pending("F-1 machine subtitle", "M5");
    await expect(page.getByRole("toolbar")).toContainText(/MacBook Pro M5.*24 GB.*macOS 15/);
    await seed(steer, "two-calls");
    await page.getByRole("tab", { name: "Last Call" }).click();
    await expect(tile(page, "Answer card")).toBeVisible();
    await expect(page.getByText("Performance appears after your first call.")).toHaveCount(0);
  });

  test("not enough data — two sparse tiles report three needed calls and Last Call has no trends", async ({ page }) => {
    const steer = await openPerformance(page, "two-calls");
    await expect(tile(page, "Answer card")).toContainText(/\d[\d.]*\s*s/);
    if (await page.locator('li[data-component="cpt-noter-component-ui-metric-tile"]:not(:has(button))').count()) pending("F-1 interactive tiles and needed-call counts", "M5");
    const tiles = page.locator('[data-component="cpt-noter-component-ui-metric-tile"]');
    await expect(tiles).toHaveCount(6);
    await expect(tiles.filter({ hasText: "Not enough data" })).toHaveCount(2);
    for (const label of ["Outputs ready, cloud", "Confirmed text lag"]) {
      await expect(tile(page, label)).toContainText("Not enough data");
      await expect(tile(page, label)).toContainText("Needs 3 more calls");
    }
    await page.getByRole("tab", { name: "Last Call" }).click();
    await expect.poll(async () => (await calls(page)).some((call) => call.name === "perf_overview" && call.completed && (call.args as { period: string }).period === "last_call")).toBe(true);
    expect(await steer.invoke("perf_overview", { period: "last_call" })).toMatchObject({ calls_measured: 1 });
    await expect(tile(page, "Answer card")).toBeVisible();
    await expect(page.locator('[data-component="cpt-noter-component-ui-metric-tile"] .e-tile__trend')).toHaveCount(0);
    await expect(tile(page, "Answer card")).not.toContainText(/trend|better|worse|steady/i);
  });

  test("roll-up failed — Run Now reports progress and rereads the seven-day measurements", async ({ page }) => {
    const steer = await openPerformance(page, "failed-rollup");
    expect((await overview(steer)).roll_up_failed).toBe(true);
    const banner = page.locator('[data-region="MW-R5"]');
    const run = banner.getByRole("button", { name: "Run Now" });
    if (!await run.count()) pending("F-3 roll-up retry", "M5");
    await expect(banner).toContainText(/Last night['’]s roll-up failed/i);
    const reads = (await sent(page, "perf_overview")).length;
    await run.click();
    await expect.poll(() => sent(page, "job_run_now")).toHaveLength(1);
    await expect(banner).toContainText(/running|progress|\d+\s*%/i);
    await expect.poll(async () => (await sent(page, "perf_overview")).length).toBeGreaterThan(reads);
    await expect(run).toHaveCount(0);
    expect((await overview(steer)).roll_up_failed).toBe(false);
    await expect(tile(page, "Answer card")).toBeVisible();
    await expect(page.locator('[data-component="cpt-noter-component-ui-bottleneck-row"]').first()).toBeVisible();
  });

  test("no late ticks in a call — Show Performance, Over budget only, then Show All Ticks", async ({ page }) => {
    const steer = await openPerformance(page, "bottleneck");
    const list = await steer.invoke("calls_list", { filter: { call_types: ["one_on_one"] }, sort: "newest", page: {} }) as CorePage<CallRow>;
    const call = list.rows.find((row) => row.id === "call_1on1_anna");
    expect(call, "the story's on-budget 1:1 call").toBeDefined();
    await openSummary(page, call!.id);
    await page.getByRole("button", { name: "More", exact: true }).click();
    const show = page.getByRole("menuitem", { name: "Show Performance" });
    if (!await show.count()) pending("F-2 Call page action", "M5");
    await show.click();
    const rows = page.getByRole("table").locator("tbody tr");
    await expect(rows.first()).toBeVisible();
    const before = await rows.allTextContents();
    await page.getByRole("checkbox", { name: "Over budget only" }).check({ force: true });
    await expect(page.getByText("No ticks over budget in this call", { exact: true })).toBeVisible();
    await expect(rows).toHaveCount(0);
    await page.getByRole("button", { name: "Show All Ticks" }).click();
    await expect(rows).toHaveText(before);
    await expect(rows.filter({ hasText: /over budget/i })).toHaveCount(0);
    await expect(rows.locator('[data-variant="mini-per-tick"]')).toHaveCount(before.length);
  });
});
