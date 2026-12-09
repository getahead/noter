import { readFile } from "node:fs/promises";
import type { CommandName, Result } from "../../src/core/bindings";
import { ok } from "../support/results";
import { PAST_CALL } from "../support/world-presets";
import { expect, test } from "./support/fixtures";
import { pending } from "./support/milestone-pending";

function answer<T>(command: CommandName, result: Result<T>): T {
  if (result.status === "error" && result.error.code === "not_implemented" && result.error.message === command) pending(command, "M5");
  return ok(result);
}

test("cpt-noter-seq-performance-find-bottleneck — perf_overview reads the selected seven-day scope", async ({ scenario }) => {
  const overview = answer("perf_overview", await scenario.core("main").perfOverview({ period: "days7" }));
  expect(overview.calls_measured).toBeGreaterThanOrEqual(0);
  expect(overview.tiles).toEqual(expect.any(Array));
  expect(overview.bottlenecks).toEqual(expect.any(Array));
});

test("cpt-noter-seq-performance-find-bottleneck — perf_call opens the saved call by ID", async ({ scenario }) => {
  const detail = answer("perf_call", await scenario.core("main").perfCall({ call_id: PAST_CALL }));
  expect(detail.call.id).toBe(PAST_CALL);
  expect(detail.ticks.map((tick) => tick.at_ms)).toEqual(detail.ticks.map((tick) => tick.at_ms).sort((a, b) => a - b));
});

test("cpt-noter-seq-performance-export-brief — perf_brief saves seven days of Markdown", async ({ scenario }) => {
  const saved = answer("perf_brief", await scenario.core("main").perfBrief({ period: "days7", action: { type: "save_file" } }));
  expect(saved.path).toMatch(/\.md$/i);
  expect(saved.opened_with).toBeNull();
  if (scenario.target === "stdio") expect(await readFile(saved.path, "utf8")).toMatch(/^#.+/m);
});
