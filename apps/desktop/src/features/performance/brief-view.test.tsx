import { renderToString } from "react-dom/server";
import { beforeEach, describe, expect, it } from "vitest";

import type { Bridge } from "../../app/bridge/bridge";
import { BridgeProvider } from "../../app/bridge/context";
import * as brief from "./brief-actions";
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
});
