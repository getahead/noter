import { describe, expect, it } from "vitest";

import type { PerfOverview } from "../../core/bindings";
import { subtitleOf } from "./PerformanceToolbar";

const ov = (o: Partial<PerfOverview> = {}): PerfOverview => ({ tiles: [], bottlenecks: [], calls_measured: 7, roll_up_failed: false, ...o });
const machine = { chip: "MacBook Pro M5", memory_gb: 24, os_version: "macOS 15" };

describe("Performance toolbar subtitle (cpt-noter-flow-ui-performance-bottleneck)", () => {
  it("is nothing before the first read", () => {
    expect(subtitleOf(null)).toBeUndefined();
  });
  it("counts the measured calls, and adds the machine the numbers were measured on when the core sent it", () => {
    expect(subtitleOf(ov())).toBe("7 calls measured");
    expect(subtitleOf(ov({ machine }))).toBe("7 calls measured · MacBook Pro M5 · 24 GB · macOS 15");
  });
  it("keeps the machine visible on the empty page", () => {
    expect(subtitleOf(ov({ calls_measured: 0, machine }))).toBe("0 calls measured · MacBook Pro M5 · 24 GB · macOS 15");
  });
});
