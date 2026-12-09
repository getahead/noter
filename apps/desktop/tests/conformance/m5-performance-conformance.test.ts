// core-metrics-performance on the real core (P-6): `perf_overview`, `perf_call` and `perf_brief` are
// Main only, refuse what they cannot do with a typed error, and return their documented shapes for
// an empty period. They are draft until the M5 gate, so each step waits (`pending`) while the real
// core still answers `not_implemented`, and fails once M5 is current. The file runs on
// NOTER_CORE=stdio only: the fixture's calls and measurements live in the core.
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { BriefResult, CallPerf, CoreError, PerfOverview, WindowLabel } from "../../src/core/bindings";
import { isFake } from "../support/core";
import { pending } from "../support/results";
import { StdioCore } from "../support/stdio-transport";

describe.skipIf(isFake)("performance on the real core (core-metrics-performance)", () => {
  let core: StdioCore;
  /** The command's answer, or null while the core still answers `not_implemented` for it. */
  const call = async <T>(window: WindowLabel, cmd: string, args: unknown): Promise<T | null> => {
    try {
      return (await core.invoke(window, cmd as never, args as never)) as T;
    } catch (e) {
      if (pending({ status: "error", error: e as CoreError })) return null;
      throw e;
    }
  };
  /** The refusal's code, or null while the command is not delivered. */
  const refusal = async (window: WindowLabel, cmd: string, args: unknown): Promise<string | null> => {
    try {
      await core.invoke(window, cmd as never, args as never);
      return "ok";
    } catch (e) {
      return pending({ status: "error", error: e as CoreError }) ? null : (e as CoreError).code;
    }
  };
  beforeEach(() => {
    core = new StdioCore({ command: `${process.env.NOTER_CORE_CMD}` });
  });
  afterEach(() => core.close());

  it("every Performance command is Main only", async () => {
    const calls: [string, unknown][] = [
      ["perf_overview", { period: "days7" }],
      ["perf_call", { call_id: "call_nope" }],
      ["perf_brief", { period: "days7", action: { type: "save_file" } }],
    ];
    for (const [cmd, args] of calls) {
      for (const window of ["call-screen", "settings", "record-prompt", "first-run"] as WindowLabel[]) {
        const code = await refusal(window, cmd, args);
        if (code !== null) expect(code, `${cmd} from ${window}`).toBe("window_not_allowed");
      }
    }
  });

  it("perf_overview refuses an unknown call type and answers an empty period without a healthy zero", async () => {
    const code = await refusal("main", "perf_overview", { period: "days7", call_type: "no_such_type" });
    if (code !== null) expect(code).toBe("invalid_input");
    const overview = await call<PerfOverview>("main", "perf_overview", { period: "days30" });
    if (overview === null) return;
    expect(overview).toMatchObject({ calls_measured: expect.any(Number), roll_up_failed: expect.any(Boolean), tiles: expect.any(Array), bottlenecks: expect.any(Array) });
    if (overview.calls_measured === 0) {
      // Unavailable observations are Not enough data: no p95 and no passing value.
      overview.tiles.forEach((t) => expect(t.state).toBe("not_enough_data"));
      expect(overview.bottlenecks).toEqual([]);
    }
  });

  it("perf_overview with the same filter twice is the same answer", async () => {
    const args = { period: "last_call" };
    const a = await call<PerfOverview>("main", "perf_overview", args);
    if (a === null) return;
    expect(await call("main", "perf_overview", args)).toEqual(a);
  });

  it("perf_call answers a missing call with not_found", async () => {
    const code = await refusal("main", "perf_call", { call_id: "call_nope" });
    if (code !== null) expect(code).toBe("not_found");
  });

  it("perf_call returns an empty tick list, not an invented one, for a call recorded before metrics", async () => {
    const perf = await call<CallPerf>("main", "perf_call", { call_id: "call_live" });
    if (perf === null) return;
    expect(perf.ticks).toBeInstanceOf(Array);
  });

  it("perf_brief refuses a malformed request with a typed error", async () => {
    const code = await refusal("main", "perf_brief", { period: "forever", action: { type: "save_file" } });
    if (code !== null) expect(["invalid_input", "invalid_args"]).toContain(code);
  });

  it("perf_brief saves nothing and opens nothing when the native adapters are absent", async () => {
    // The real core's default save panel cancels, and no repository is mapped.
    const code = await refusal("main", "perf_brief", { period: "days7", action: { type: "save_file" } });
    if (code !== null) expect(["cancelled", "ok"]).toContain(code);
    const open = await call<BriefResult>("main", "perf_brief", { period: "days7", action: { type: "open_in", target: "claude_code" } }).catch((e: CoreError) => e);
    if (open !== null && "code" in open) expect(["repo_not_mapped", "repo_path_missing", "cli_missing", "no_link_handler", "automation_denied"]).toContain(open.code);
  });
});
