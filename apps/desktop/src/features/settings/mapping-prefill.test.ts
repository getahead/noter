import { describe, expect, it } from "vitest";

import type { NavTarget } from "../../core/bindings";
import { vi } from "vitest";
import type { Bridge } from "../../app/bridge/bridge";
import { mappingPrefill, openPrefilled } from "./mapping-prefill";

const nav = (o: Record<string, unknown> = {}) => ({ type: "settings", pane: "repositories", ...o }) as NavTarget;

describe("Add Mapping prefill from the deep link (cpt-noter-flow-ui-performance-brief)", () => {
  it("returns the key of a Repositories deep link, once per request", () => {
    const seen = new WeakSet<object>();
    const request = nav({ unmapped_key: "Noter" });
    expect(mappingPrefill(request, seen)).toBe("Noter");
    expect(mappingPrefill(request, seen)).toBeNull(); // the pane coming back does not reopen the dialog
    expect(mappingPrefill(nav({ unmapped_key: "Noter" }), seen)).toBe("Noter"); // a new request does
  });
  it("ignores other panes, a missing or blank key and other targets", () => {
    const seen = new WeakSet<object>();
    expect(mappingPrefill(nav({ pane: "privacy", unmapped_key: "Noter" }), seen)).toBeNull();
    expect(mappingPrefill(nav(), seen)).toBeNull();
    expect(mappingPrefill(nav({ unmapped_key: "  " }), seen)).toBeNull();
    expect(mappingPrefill({ type: "today" } as NavTarget, seen)).toBeNull();
    expect(mappingPrefill(null, seen)).toBeNull();
  });
  it("opens the Add Mapping dialog with the key once, and does nothing for other requests", () => {
    const seen = new WeakSet<object>();
    const open = vi.fn();
    const bridge = {} as Bridge;
    const request = nav({ unmapped_key: "Noter" });
    openPrefilled(request, seen, { open }, bridge);
    openPrefilled(request, seen, { open }, bridge);
    openPrefilled(nav(), seen, { open }, bridge);
    expect(open).toHaveBeenCalledOnce();
    expect(open).toHaveBeenCalledWith("add-mapping", { bridge, sourceKey: "Noter" });
  });
});
