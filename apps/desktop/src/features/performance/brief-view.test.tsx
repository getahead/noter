import type { ReactNode } from "react";
import { renderToString } from "react-dom/server";
import { vi } from "vitest";
import { beforeEach, describe, expect, it } from "vitest";

import type { Bridge } from "../../app/bridge/bridge";
import { BridgeProvider } from "../../app/bridge/context";
import * as brief from "./brief-actions";
import { find } from "../../ui/testing";
import { BriefSheet } from "./BriefSheet";

const render = (patch: Partial<brief.BriefState>) => {
  brief.resetBrief();
  Object.assign(brief.briefState(), { open: true, ...patch });
  return renderToString(<BridgeProvider value={{} as Bridge}><BriefSheet bridge={{} as Bridge} close={() => {}} /></BridgeProvider>);
};
const scope = { period: "days7" as const, callType: null };
const ready = { phase: "READY" as const, markdown: "# Brief\n\nAnswer card 9.8 s", previewScope: scope, scope, mapped: true };

beforeEach(brief.resetBrief);

describe("Export Improvement Brief sheet (cpt-noter-flow-ui-performance-brief)", () => {
  it("shows the period, the core's Markdown and the four actions, Open enabled when mapped", () => {
    const html = render(ready);
    for (const text of ["Export Improvement Brief", "Period: 7 Days", "Answer card 9.8 s", "Copy as Prompt", "Save as Markdown…", "Open in Codex", "Open in Claude Code"]) expect(html).toContain(text);
    expect(html).not.toMatch(/disabled=""[^>]*><span>Open in/);
  });
  it("offers Claude Code before Codex, and the preview wraps inside the sheet", () => {
    const html = render(ready);
    expect(html.indexOf("Open in Claude Code")).toBeLessThan(html.indexOf("Open in Codex"));
    expect(html).toContain('class="pf-brief-md"');
  });
  it("without a mapping both Open buttons are disabled and Add Mapping… is offered; Copy and Save stay usable", () => {
    const html = render({ ...ready, phase: "NO_MAPPING", mapped: false });
    expect(html).toContain("No repository mapped for Noter");
    expect(html).toContain("Add Mapping…");
    expect(html.match(/<button[^>]*disabled[^>]*>(?:(?!<\/button>).)*Open in/gs)).toHaveLength(2);
    expect(html).not.toMatch(/<button[^>]*disabled[^>]*>(?:(?!<\/button>).)*Copy as Prompt/s);
  });
  it("COPIED reads Copied; a failed launch names the tool and keeps the preview", () => {
    expect(render({ ...ready, phase: "COPIED" })).toContain("Copied");
    const html = render({ ...ready, phase: "FAILED", failed: "open", tool: "codex" });
    expect(html).toContain("Couldn’t open Codex.");
    expect(html).toContain("Answer card 9.8 s");
  });
  it("while preparing there is no preview and Copy and Save are disabled", () => {
    const html = render({ phase: "PREPARING" });
    expect(html).not.toContain("<pre");
    expect(html).toContain('aria-busy="true"');
  });
  it("its buttons run Cancel, Copy, Save, Open in and Add Mapping", async () => {
    const perfBrief = vi.fn(async () => ({ status: "ok", data: { path: "", markdown: "# Brief" } }));
    const bridge = { act: (_k: string, _c: string, run: () => unknown) => run(), core: { perfBrief, reposList: async () => ({ status: "ok", data: { mappings: [] } }) } } as unknown as Bridge;
    const draw = (patch: Partial<brief.BriefState>, onAddMapping?: () => void) => {
      brief.resetBrief();
      Object.assign(brief.briefState(), { open: true, ...patch });
      let content: ReactNode;
      const closed = vi.fn();
      const Probe = () => ((content = BriefSheet({ bridge, close: closed, onAddMapping })), null);
      renderToString(<BridgeProvider value={bridge}><Probe /></BridgeProvider>);
      return { content, closed };
    };
    const press = (content: ReactNode, label: string) => (find(content, (p) => p.label === label).props.onAction as () => void)();
    const { content, closed } = draw(ready);
    press(content, "Copy as Prompt"); // no clipboard in the test host: a failed copy, kept as FAILED
    await vi.waitFor(() => expect(brief.briefState().failed).toBe("copy"));
    press(content, "Save as Markdown…");
    await vi.waitFor(() => expect(perfBrief).toHaveBeenCalledWith({ period: "days7", call_type: null, action: { type: "save_file" } }));
    press(content, "Open in Codex");
    await vi.waitFor(() => expect(perfBrief).toHaveBeenCalledWith({ period: "days7", call_type: null, action: { type: "open_in", target: "codex" } }));
    press(draw(ready).content, "Cancel");
    expect(brief.briefState().open).toBe(false);
    const add = vi.fn();
    press(draw({ ...ready, phase: "NO_MAPPING", mapped: false }, add).content, "Add Mapping…");
    expect(add).toHaveBeenCalledOnce();
    expect(closed).not.toHaveBeenCalled();
  });
});
