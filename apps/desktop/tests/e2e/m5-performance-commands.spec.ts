import { readFile } from "node:fs/promises";
import { ok } from "../support/results";
import { PAST_CALL } from "../support/world-presets";
import { expect, test } from "./support/fixtures";

test("cpt-noter-seq-performance-find-bottleneck — perf_overview reads the selected seven-day scope", async ({ scenario }) => {
  const overview = ok(await scenario.core("main").perfOverview({ period: "days7" }));
  expect(overview.calls_measured).toBeGreaterThanOrEqual(0);
  expect(overview.tiles).toEqual(expect.any(Array));
  expect(overview.bottlenecks).toEqual(expect.any(Array));
});

test("cpt-noter-seq-performance-find-bottleneck — perf_call opens the saved call by ID", async ({ scenario }) => {
  const detail = ok(await scenario.core("main").perfCall({ call_id: PAST_CALL }));
  expect(detail.call.id).toBe(PAST_CALL);
  expect(detail.ticks.map((tick) => tick.at_ms)).toEqual(detail.ticks.map((tick) => tick.at_ms).sort((a, b) => a - b));
});

test("cpt-noter-seq-performance-export-brief — perf_brief saves seven days of Markdown", async ({ scenario }) => {
  const saved = ok(await scenario.core("main").perfBrief({ period: "days7", action: { type: "save_file" } }));
  expect(saved.path).toMatch(/\.md$/i);
  expect(saved.opened_with).toBeNull();
  if (scenario.target === "stdio") expect(await readFile(saved.path, "utf8")).toMatch(/^#.+/m);
});
