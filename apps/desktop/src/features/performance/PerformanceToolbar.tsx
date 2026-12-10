// PF-R1: Performance's period and call-type scope, and the count of measured calls.
import type { CallTypeId, PerfOverview, PerfPeriod } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { t } from "../../i18n/format";
import { useEffect } from "react";
import { useSheet } from "../../ui/dialogs/host";
import { PushButton } from "../../ui/primitives/push-button";
import { PopupButton } from "../../ui/primitives/popup-button";
import { SegmentedControl } from "../../ui/primitives/segmented-control";
import type { PageToolbarProps } from "../shell/pages";
import { MainToolbar } from "../shell/toolbar";
import { chooseScope, usePerformance } from "./actions";
import { BriefSheet } from "./BriefSheet";
import { openBrief } from "./brief-actions";

const ALL = "all";
const PERIODS: [PerfPeriod, MsgKey][] = [["last_call", "perf.period.last_call"], ["days7", "perf.period.days7"], ["days30", "perf.period.days30"]];

/** The count of measured calls and, when the core sent it, the machine they were measured on. */
export function subtitleOf(overview: PerfOverview | null): string | undefined {
  if (!overview) return undefined;
  const count = t("perf.subtitle", { count: overview.calls_measured });
  const m = overview.machine;
  return m ? t("perf.subtitle_machine", { count, machine: t("perf.machine_line", { chip: m.chip, memory: m.memory_gb, os: m.os_version }) }) : count;
}

export function PerformanceToolbar({ base, bridge }: PageToolbarProps) {
  const s = usePerformance();
  const sheets = useSheet();
  useEffect(() => void sheets.register("performance-brief", BriefSheet as never), [sheets]);
  // @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-open
  const exportBrief = () => {
    void openBrief(bridge, { period: s.period, callType: s.callType });
    sheets.open("performance-brief", {
      bridge,
      // Settings opens on Repositories with its Add Mapping dialog prefilled with Noter
      onAddMapping: () => void bridge.act("window:navigate", "window_navigate", () => bridge.core.windowNavigate({ target: { type: "settings", pane: "repositories", unmapped_key: "Noter" } })),
    });
  };
  // @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-open
  const trailing = (
    <>
      <SegmentedControl label={t("perf.period")} items={PERIODS.map(([value, key]) => ({ value, label: t(key) }))} value={s.period} onAction={(v) => void chooseScope(bridge, { period: v as PerfPeriod })} />
      <PopupButton variant="toolbar" label={t("perf.call_type")} options={[{ value: ALL, label: t("perf.all_calls") }, ...s.types.map((x) => ({ value: x.id, label: x.label }))]} value={s.callType ?? ALL} onAction={(v: string) => void chooseScope(bridge, { callType: v === ALL ? null : (v as CallTypeId) })} />
      <PushButton label={t("perf.brief.export")} onAction={exportBrief} />
    </>
  );
  return <MainToolbar {...base} region="PF-R1" title={t("perf.title")} subtitle={subtitleOf(s.overview)} hasSearch={false} trailing={trailing} />;
}
