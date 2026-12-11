import type { Page } from "@playwright/test";
import fixture from "../../../../../contracts/fixtures/world.json" with { type: "json" };
import type { CoreError, PerfOverview } from "../../../src/core/bindings";
import type { World } from "../../support/scenario";
import { idle } from "../../support/world-presets";
import { openWindow, type Steer } from "./app";
import { windowReady } from "./call-page";
import { expect } from "./fixtures";
import { pending } from "./milestone-pending";

export const real = process.env.NOTER_CORE === "stdio";
export const week = { period: "days7" } as const;
export type State = "bottleneck" | "empty" | "two-calls" | "failed-rollup";

export function fakeWorld(w: World, state: State) {
  idle(w);
  const view = w.performance;
  const baseline = structuredClone(fixture.performance) as PerfOverview;
  const sample = baseline.bottlenecks[0]!.example_calls[0]!;
  const oneOnOne = w.today.today.find((call) => call.last_time?.call.id === "call_1on1_anna")!.last_time!.call;
  if (!w.calls.some((call) => call.id === oneOnOne.id)) {
    const saved = w.calls.find((call) => call.id === sample.id)!;
    const detail = structuredClone(w.call_details.find((row) => row.call.id === saved.id)!);
    Object.assign(detail.call, oneOnOne);
    w.call_details.push(detail);
    w.calls.push({ ...saved, ...oneOnOne });
  }
  const answer = { ...baseline.tiles.find((tile) => tile.metric === "answer_card")!, p95: 9.8, target: 9, state: "over" as const, trend_word: "worse" as const };
  const machine = { chip: "MacBook Pro M5", memory_gb: 24, os_version: "macOS 15" };
  Object.assign(view, { machine, stages: [{ stage: "first_token", p50_ms: 1600, p95_ms: 4400, budget_ms: 1500, state: "over" }] });
  view.calls_measured = state === "empty" ? 0 : state === "two-calls" ? 2 : 11;
  view.roll_up_failed = state === "failed-rollup";
  view.tiles = state === "empty" ? [] : [answer];
  const reset = { stage: "first_token", component: "copilot", cause: "slow_first_token" as const, metrics: ["answer_card"], agent: null, over: 7, near: 0, example_calls: [sample] };
  view.bottlenecks = state === "empty" ? [] : [reset, ...baseline.bottlenecks];
  if (state === "two-calls") {
    const healthy = { ...answer, state: "ok" as const, trend: [], trend_word: null };
    view.tiles.push({ ...healthy, metric: "hypothesis_lag", label: "Hypothesis lag", p95: 1.4, target: 2 });
    for (const [metric, label, target] of [["calls_without_dropouts", "Calls without dropouts", 0.99], ["cloud_requests_logged", "Cloud requests logged", 1]] as const) {
      // rates are fractions from 0 to 1; the page shows them as whole percents
      view.tiles.push({ ...healthy, metric, label, unit: "%", p95: 1, p50: 0.98, target, higher_is_better: true, blocker: true });
    }
    for (const [metric, label, target] of [["outputs_ready_cloud", "Outputs ready, cloud", 120], ["confirmed_lag", "Confirmed text lag", 4]] as const) {
      const sparse = { ...answer, metric, label, target, p95: null, trend: [], trend_word: null, calls_needed: 3, state: "not_enough_data" as const };
      view.tiles.push(sparse);
    }
  }
  if (state === "failed-rollup" && !w.jobs.jobs.some((job) => job.kind === "metrics_roll_up")) {
    w.jobs.jobs.push({ ...w.jobs.jobs[0]!, id: "job_rollup", kind: "metrics_roll_up", name: "Metrics roll-up", last_run: null, running: false, blocked_by_call: false });
  }
}

export async function overview(steer: Steer): Promise<PerfOverview> {
  try {
    return await steer.invoke("perf_overview", week) as PerfOverview;
  } catch (error) {
    const refusal = error as CoreError;
    if (refusal.code === "not_implemented" && refusal.message === "perf_overview") pending("P-3 perf_overview", "M5");
    throw error;
  }
}

export async function seed(steer: Steer, state: State) {
  if (!real) return steer.change((w) => fakeWorld(w, state));
  const name = `performance-${state}`;
  try {
    await steer.invoke("harness.scenario", { name });
  } catch (error) {
    const refusal = error as CoreError;
    if (refusal.code === "invalid_input" && (refusal.message === "no control harness.scenario" || refusal.message.startsWith(`unknown scenario ${name}; known:`))) {
      pending(`X-4 ${name}`, "M5");
    }
    throw error;
  }
}

export async function openPerformance(page: Page, state: State) {
  const steer = await openWindow(page, "main", { fixedClock: true });
  await windowReady(page);
  if (real) await overview(steer);
  await seed(steer, state);
  await page.getByRole("listitem", { name: /^Performance/ }).click();
  await expect(page.getByRole("main", { name: "Performance" })).toBeVisible();
  if (await page.getByRole("heading", { name: "Performance is not built yet" }).isVisible()) pending("F-1 Performance page", "M5");
  await expect(page.locator('[data-component="cpt-noter-component-screen-performance"]')).toHaveAttribute("data-state", /^(ready|empty|rollup_failed)$/);
  return steer;
}

export const tile = (page: Page, name: string) => page.locator('[data-component="cpt-noter-component-ui-metric-tile"]').filter({ hasText: name });
