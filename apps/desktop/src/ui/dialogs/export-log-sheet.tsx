// **Export Log…** (`dlg-export-log`): the call's change log as Markdown or JSON; the core owns the save panel.
import { useState } from "react";
import type { Bridge } from "../../app/bridge/bridge";
import type { LogFormat } from "../../core/bindings";
import { t } from "../../i18n/format";
import { InlineBanner } from "../feedback/inline-banner";
import { PushButton } from "../primitives/push-button";
import { RadioGroup } from "../primitives/radio-group";
import { Sheet, SheetFooter } from "../primitives/sheet";
import type { SheetProps } from "./sheets";

type Period = "today" | "last7_days" | "last30_days";
const PERIODS: [Period, "activity.period.today" | "activity.period.last7_days" | "activity.period.last30_days"][] = [["today", "activity.period.today"], ["last7_days", "activity.period.last7_days"], ["last30_days", "activity.period.last30_days"]];
// Without a call the sheet exports a period of the whole log (Activity).
type Props = SheetProps & { bridge: Bridge; callId?: string; callTitle?: string; onExported: (path: string) => void };

// @cpt-flow:cpt-noter-flow-ui-history-undo-export:p1
export function ExportLogSheet({ close, bridge, callId, callTitle, onExported }: Props) {
  const [period, setPeriod] = useState<Period>("today");
  const [format, setFormat] = useState<LogFormat>("markdown");
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);

  async function run() {
    setBusy(true);
    // @cpt-begin:cpt-noter-flow-ui-history-undo-export:p1:inst-export
    // @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-export-command
    const res = await bridge.act("history:export", "history_export", () => bridge.core.historyExport({ scope: callId ? { type: "call", call_id: callId } : { type: period }, format }), { screen: "export-log" });
    // @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-export-command
    // @cpt-end:cpt-noter-flow-ui-history-undo-export:p1:inst-export
    setBusy(false);
    if (res.status === "ok") {
      // @cpt-begin:cpt-noter-flow-ui-history-undo-export:p1:inst-done
      onExported(res.data.path);
      close();
      // @cpt-end:cpt-noter-flow-ui-history-undo-export:p1:inst-done
    } else if (res.error.code === "cancelled") {
      // @cpt-begin:cpt-noter-flow-ui-history-undo-export:p1:inst-cancel
      close(); // the save panel was cancelled: back to History, no status
      // @cpt-end:cpt-noter-flow-ui-history-undo-export:p1:inst-cancel
    } else {
      // @cpt-begin:cpt-noter-flow-ui-history-undo-export:p1:inst-error
      setFailed(true); // the sheet and the chosen format stay for another try
      // @cpt-end:cpt-noter-flow-ui-history-undo-export:p1:inst-error
    }
  }

  return (
    <Sheet title={t("dialogs.export_log.title")} width={480} busy={busy} onCancel={close} onDefault={() => void run()}>
      <div className="np-sheet__head">
        <div className="np-sheet__title">{t("dialogs.export_log.title")}</div>
        {callId && <div className="np-dim">{t("dialogs.export_log.call", { title: callTitle ?? "" })}</div>}
      </div>
      <div className="np-sheet__body">
        {/* @cpt-begin:cpt-noter-flow-ui-history-undo-export:p1:inst-choose */}
        {callId ? (
          <p>{t("dialogs.export_log.period")}</p>
        ) : (
          <RadioGroup name="export-log-period" label={t("dialogs.export_log.period_label")} value={period} options={PERIODS.map(([value, label]) => ({ value, label: t(label) }))} onAction={(v) => setPeriod(v as Period)} />
        )}
        <RadioGroup
          name="export-log-format"
          label={t("dialogs.export_log.format")}
          value={format}
          options={[
            { value: "markdown", label: t("dialogs.export_log.markdown"), note: t("dialogs.export_log.markdown_note") },
            { value: "json", label: t("dialogs.export_log.json"), note: t("dialogs.export_log.json_note") },
          ]}
          onAction={(v) => setFormat(v as LogFormat)}
        />
        {/* @cpt-end:cpt-noter-flow-ui-history-undo-export:p1:inst-choose */}
        {failed && <InlineBanner banner={{ id: "export-log-error", severity: "error", text: t("dialogs.export_log.error"), actions: [{ label: t("action.try_again"), onAction: () => void run() }] }} />}
      </div>
      <SheetFooter defaultButton={<PushButton label={t("dialogs.export_log.confirm")} variant="primary" submit loading={busy} onAction={() => void run()} />}>
        <PushButton label={t("dialogs.cancel")} onAction={close} />
      </SheetFooter>
    </Sheet>
  );
}
