import { renderToString } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { Bridge } from "../../app/bridge/bridge";
import type { ChangeRow, UiPrefs } from "../../core/bindings";
import { find, rendered } from "../../ui/testing";
import { BatchRow } from "./BatchRow";

const prefs: UiPrefs = { time_format: "h24", first_weekday: 1, time_zone: "UTC" };
const row = { id: "c1", at: 1, actor: { type: "job", job_id: "j", name: "Reconcile" }, entity: { id: "e", kind: "segment", label: "x" }, field: null, before: null, after: null, summary: "Corrected 37", reason: null, evidence: [], confidence: null, batch_id: "bat_1", batch_size: 37, status: "applied", undoable: true, redoable: false } as unknown as ChangeRow;
const stub = (): Bridge => ({ act: (_k: string, _c: string, run: () => unknown) => run(), core: { historyList: vi.fn(async () => ({ status: "ok", data: { rows: [], next_cursor: null } })) } }) as unknown as Bridge;

describe("BatchRow", () => {
  it("Return on the row expands it like Show 37 changes", async () => {
    const bridge = stub();
    const tree = rendered(BatchRow, { bridge, row, prefs, busy: false, tabIndex: 0, onReverse: vi.fn() });
    (tree.props.onActivate as () => void)();
    await new Promise((r) => setTimeout(r, 5));
    expect(bridge.core.historyList).toHaveBeenCalledWith(expect.objectContaining({ batch_id: "bat_1" }));
  });
  it("offers Show 37 changes, and the button reads the batch's first page", async () => {
    const bridge = stub();
    const props = { bridge, row, prefs, busy: false, tabIndex: 0, onReverse: vi.fn() };
    expect(renderToString(<BatchRow {...props} />)).toContain("Show 37 changes");
    (find(rendered(BatchRow, props).props.actionsExtra as React.ReactNode, (p) => p.label === "Show 37 changes").props.onAction as () => void)();
    await new Promise((r) => setTimeout(r, 5));
    expect(bridge.core.historyList).toHaveBeenCalledWith(expect.objectContaining({ batch_id: "bat_1" }));
  });
});
