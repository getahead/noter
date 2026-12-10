import type { ReactNode } from "react";
import { renderToString } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { Bridge } from "../../app/bridge/bridge";
import { DialogsProvider } from "../../ui/dialogs/host";
import { createSheets } from "../../ui/dialogs/sheets";
import { find } from "../../ui/testing";
import { resetBrief } from "./brief-actions";
import { PerformanceToolbar } from "./PerformanceToolbar";

describe("Export Improvement Brief… in the toolbar (cpt-noter-flow-ui-performance-brief)", () => {
  it("reads the brief for the page's scope and opens the sheet", async () => {
    resetBrief();
    const perfBrief = vi.fn(async () => ({ status: "ok", data: { path: "", markdown: "# Brief" } }));
    const bridge = { act: (_k: string, _c: string, run: () => unknown) => run(), core: { perfBrief, reposList: async () => ({ status: "ok", data: { mappings: [] } }) } } as unknown as Bridge;
    const sheets = createSheets();
    sheets.register("performance-brief", () => null);
    let content: ReactNode;
    const Probe = () => ((content = PerformanceToolbar({ route: { section: "performance", key: "root" }, bridge, base: {} as never, inspectorOpen: false, onToggleInspector() {} })), null);
    renderToString(<DialogsProvider sheets={sheets}><Probe /></DialogsProvider>);
    (find((content as { props: { trailing: ReactNode } }).props.trailing, (p) => p.label === "Export Improvement Brief…").props.onAction as () => void)();
    await vi.waitFor(() => expect(perfBrief).toHaveBeenCalledWith({ period: "days7", call_type: null, action: { type: "preview" } }));
    expect(sheets.current()?.id).toBe("performance-brief");
  });
});
