import { describe, expect, it } from "vitest";

import type { PerfOverview } from "../../core/bindings";
import { isCompact, narrowActions, shellBase, subtitleOf } from "./PerformanceToolbar";

const ov = (o: Partial<PerfOverview> = {}): PerfOverview => ({ tiles: [], bottlenecks: [], calls_measured: 7, roll_up_failed: false, ...o });
const machine = { chip: "MacBook Pro M5", memory_gb: 24, os_version: "macOS 15" };

describe("Performance toolbar subtitle (cpt-noter-flow-ui-performance-bottleneck)", () => {
  it("is nothing before the first read", () => {
    expect(subtitleOf(null)).toBeUndefined();
  });
  it("is the machine the numbers were measured on (DESIGN), or the count of measured calls until the core sends it", () => {
    expect(subtitleOf(ov())).toBe("7 calls measured");
    expect(subtitleOf(ov({ machine }))).toBe("MacBook Pro M5 · 24 GB · macOS 15");
  });
  it("keeps the machine visible on the empty page", () => {
    expect(subtitleOf(ov({ calls_measured: 0, machine }))).toBe("MacBook Pro M5 · 24 GB · macOS 15");
  });
});

describe("Performance toolbar at Narrow (DESIGN 800: Back, title and the primary action never overflow)", () => {
  it("keeps Export as the one primary action and moves the period and call type into » with the current choice checked", () => {
    const calls: string[] = [];
    const acts = narrowActions({ period: "days7", callType: null, types: [{ id: "planning", label: "Planning" }] as never, exportBrief: () => calls.push("export"), choose: (p) => calls.push(JSON.stringify(p)) });
    expect(acts[0]).toMatchObject({ label: "Export Improvement Brief…", primary: true });
    expect(acts.filter((a) => a.primary)).toHaveLength(1);
    expect(acts.slice(1).map((a) => [a.label, !!a.checked])).toEqual([["Last Call", false], ["7 Days", true], ["30 Days", false], ["All calls", true], ["Planning", false]]);
    acts[0]!.onAction();
    acts[3]!.onAction();
    acts[5]!.onAction();
    expect(calls).toEqual(["export", '{"period":"days30"}', '{"callType":"planning"}']);
  });
});

describe("when the toolbar overflows (the title wins at Medium too)", () => {
  it("overflows at Narrow, and below a 1200 pt window where the controls would squeeze the title", () => {
    expect(isCompact(true, 1400)).toBe(true);
    expect(isCompact(false, 1000)).toBe(true);
    expect(isCompact(false, 1199)).toBe(true);
    expect(isCompact(false, 1200)).toBe(false);
    expect(isCompact(false, 1400)).toBe(false);
  });
});

describe("the shell overflows only when it is told it is narrow (ET/Designer round 3: Medium showed every pill inline)", () => {
  it("hands the shell narrow: true whenever the toolbar is compact, even below the shell's own breakpoint", () => {
    expect(shellBase({ narrow: false } as never, true).narrow).toBe(true);
    expect(shellBase({ narrow: false } as never, false).narrow).toBe(false);
    expect(shellBase({ narrow: true } as never, false).narrow).toBe(true);
  });
});
