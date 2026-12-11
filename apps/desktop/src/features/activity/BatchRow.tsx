// A batch of the day log: one row that expands to its members, 50 at a time, each with its time, record and diff.
import { useState } from "react";
import type { Bridge } from "../../app/bridge/bridge";
import type { ChangeRow as Change, UiPrefs } from "../../core/bindings";
import { clock, t } from "../../i18n/format";
import { DiffView } from "../../ui/diff/DiffView";
import { InlineBanner } from "../../ui/feedback/inline-banner";
import { PushButton } from "../../ui/primitives/push-button";
import { ChangeRow } from "../history/ChangeRow";
import { readBatchPage } from "./batch";

export interface BatchRowProps {
  bridge: Bridge;
  row: Change;
  prefs: UiPrefs;
  busy: boolean;
  tabIndex: number;
  note?: string;
  lead?: string;
  onReverse: (row: Change, mode: "undo" | "redo") => void;
  /** Open on an evidence closure, beside the batch's own actions. */
  actionsExtra?: React.ReactNode;
}

// @cpt-dod:cpt-noter-dod-ui-activity-history:p6
export function BatchRow({ bridge, row, prefs, busy, tabIndex, note, lead, onReverse, actionsExtra }: BatchRowProps) {
  const [open, setOpen] = useState(false);
  const [rows, setRows] = useState<Change[]>([]);
  const [next, setNext] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const more = async (cursor?: string) => {
    const page = await readBatchPage(bridge, row.batch_id!, cursor);
    setFailed(!page);
    if (page) (setRows((x) => [...x, ...page.rows]), setNext(page.next));
  };
  // @cpt-begin:cpt-noter-flow-ui-activity-undo-batch:p6:inst-select
  const toggle = () => {
    if (!open && rows.length === 0) void more();
    setOpen(!open);
  };
  // @cpt-end:cpt-noter-flow-ui-activity-undo-batch:p6:inst-select
  return (
    <ChangeRow
      row={row}
      prefs={prefs}
      busy={busy}
      tabIndex={tabIndex}
      note={note}
      lead={lead}
      onActivate={toggle}
      onReverse={onReverse}
      actionsExtra={
        <>
          {actionsExtra}
          <PushButton label={open ? t("activity.hide_changes") : t("activity.show_changes", { count: row.batch_size })} size="small" variant="quiet" onAction={toggle} />
        </>
      }
    >
      {open && (
        <div className="ac-members">
          {rows.map((r) => (
            <div key={r.id} className="ac-member">
              <span className="np-dim np-tnum">{clock(r.at, prefs)}</span> <span>{r.entity.label}</span>
              {r.before !== null && r.after !== null && <DiffView before={r.before} after={r.after} />}
            </div>
          ))}
          {failed && <InlineBanner banner={{ id: "batch-error", severity: "error", text: t("activity.log_error"), actions: [{ label: t("action.try_again"), onAction: () => void more(next ?? undefined) }] }} />}
          {next && <PushButton label={t("activity.show_more")} size="small" onAction={() => void more(next)} />}
        </div>
      )}
    </ChangeRow>
  );
}
