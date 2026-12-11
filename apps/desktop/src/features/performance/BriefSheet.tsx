// Export Improvement Brief (`dlg-brief`): the core's Markdown for the page's scope, to copy, save or open in Claude Code or Codex.
import { useEffect } from "react";

import type { Bridge } from "../../app/bridge/bridge";
import { useAnnounce } from "../../app/a11y/announce";
import type { HandoffTarget } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { t } from "../../i18n/format";
import type { SheetProps } from "../../ui/dialogs/sheets";
import { InlineBanner } from "../../ui/feedback/inline-banner";
import { PushButton } from "../../ui/primitives/push-button";
import { Sheet } from "../../ui/primitives/sheet";
import { openLabel, toolLabel } from "../handoff/controls";
import { closeBrief, copiedTimer, copyAndAnnounce, mappingWatch, openIn, saveBrief, useBrief } from "./brief-actions";
import { canOpen } from "./brief-model";

const PERIOD: Record<string, MsgKey> = { last_call: "perf.period.last_call", days7: "perf.period.days7", days30: "perf.period.days30" };
type Props = SheetProps & { bridge: Bridge; onAddMapping?: () => void };

// @cpt-flow:cpt-noter-flow-ui-performance-brief:p6
// @cpt-dod:cpt-noter-dod-ui-performance-brief:p6
export function BriefSheet({ close, bridge, onAddMapping }: Props) {
  const s = useBrief();
  const announce = useAnnounce(bridge);
  const dismiss = () => (closeBrief(), close());
  // the sheet closes itself once the core confirmed a launch
  useEffect(() => void (!s.open && close()), [s.open, close]);
  useEffect(() => copiedTimer(s.phase), [s.phase]);
  useEffect(() => mappingWatch(bridge, s.phase, window), [bridge, s.phase]);

  const busy = s.phase === "PREPARING" || s.phase === "SAVING" || s.phase === "OPENING";
  const open = canOpen({ phase: s.phase, mapped: s.mapped, previewScope: s.previewScope, scope: s.scope });
  // @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-if-copy
  const copy = () => copyAndAnnounce((text) => navigator.clipboard.writeText(text), () => void announce({ kind: "confirmation", text: t("perf.brief.copied"), key: "perf-brief-copied" }));
  // @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-if-copy
  // @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-if-open
  const tool = (target: HandoffTarget) => <PushButton key={target} label={openLabel(target)} disabled={!open} onAction={() => void openIn(bridge, target)} />;
  // @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-if-open
  // @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-error
  const failure = s.failed === "open" && s.tool ? t("perf.brief.open_failed", { tool: toolLabel(s.tool) }) : s.failed === "copy" ? t("perf.brief.copy_failed") : s.failed === "save" ? t("perf.brief.save_failed") : s.failed === "preview" ? t("perf.brief.preview_failed") : null;
  // @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-error

  // @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-sheet
  return (
    <Sheet title={t("perf.brief.title")} width={640} busy={busy} onCancel={dismiss}>
      <div className="np-sheet__head">
        <div className="np-sheet__title">{t("perf.brief.title")}</div>
        <div className="np-dim">{t("perf.brief.period", { period: t(PERIOD[s.scope.period] ?? "perf.period.days7") })}</div>
      </div>
      <div className="np-sheet__body" aria-busy={s.phase === "PREPARING"}>
        {s.markdown !== null && <pre className="pf-brief-md" aria-label={t("perf.brief.preview")}>{s.markdown}</pre>}
        {/* @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-no-map */}
        {s.phase === "NO_MAPPING" && (
          <p>
            {t("perf.brief.no_mapping")} <PushButton label={t("perf.brief.add_mapping")} size="small" variant="quiet" onAction={onAddMapping} />
          </p>
        )}
        {/* @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-no-map */}
        {failure && <InlineBanner banner={{ id: "perf-brief-error", severity: "error", text: failure }} />}
      </div>
      <div className="np-sheet__foot pf-brief-foot">
        <div>
          <PushButton label={t("dialogs.cancel")} onAction={dismiss} />
          <PushButton label={s.phase === "COPIED" ? t("perf.brief.copied") : t("perf.brief.copy")} disabled={s.markdown === null} onAction={() => void copy()} />
          {/* @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-if-save */}
          <PushButton label={t("perf.brief.save")} disabled={s.markdown === null || busy} onAction={() => void saveBrief(bridge)} />
          {/* @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-if-save */}
        </div>
        <div className="pf-brief-open">
          {tool("claude_code")}
          {tool("codex")}
        </div>
      </div>
    </Sheet>
  );
  // @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-sheet
}
