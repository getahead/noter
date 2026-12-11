// PF-R1: Performance's period and call-type scope, and the count of measured calls.
import type { CallTypeId, PerfOverview, PerfPeriod } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { t } from "../../i18n/format";
import { useEffect, useSyncExternalStore } from "react";
import { useSheet } from "../../ui/dialogs/host";
import { PushButton } from "../../ui/primitives/push-button";
import { PopupButton } from "../../ui/primitives/popup-button";
import { SegmentedControl } from "../../ui/primitives/segmented-control";
import type { PageDef, PageToolbarProps } from "../shell/pages";
import { MainToolbar } from "../shell/toolbar";
import { chooseScope, usePerformance } from "./actions";
import { BriefSheet } from "./BriefSheet";
import { exportBrief } from "./brief-actions";

const ALL = "all";
const PERIODS: [PerfPeriod, MsgKey][] = [["last_call", "perf.period.last_call"], ["days7", "perf.period.days7"], ["days30", "perf.period.days30"]];

/** The count of measured calls and, when the core sent it, the machine they were measured on. */
export function subtitleOf(overview: PerfOverview | null): string | undefined {
  if (!overview) return undefined;
  const m = overview.machine;
  return m ? t("perf.machine_line", { chip: m.chip, memory: m.memory_gb, os: m.os_version }) : t("perf.subtitle", { count: overview.calls_measured });
}

/** At Narrow the period and the call type leave the bar for the » menu; Export stays as the primary action. */
export function narrowActions(o: { period: PerfPeriod; callType: CallTypeId | null; types: { id: CallTypeId; label: string }[]; exportBrief: () => void; choose: (scope: { period?: PerfPeriod; callType?: CallTypeId | null }) => void }): NonNullable<PageDef["actions"]> {
  return [
    { label: t("perf.brief.export"), primary: true, onAction: o.exportBrief },
    ...PERIODS.map(([value, key]) => ({ label: t(key), checked: o.period === value, onAction: () => o.choose({ period: value }) })),
    { label: t("perf.all_calls"), checked: o.callType === null, onAction: () => o.choose({ callType: null }) },
    ...o.types.map((x) => ({ label: x.label, checked: o.callType === x.id, onAction: () => o.choose({ callType: x.id }) })),
  ];
}

/** The period, call type and Export need about 640 pt next to the title; below a 1200 pt window they overflow like at Narrow. */
export const isCompact = (narrow: boolean, windowWidth: number): boolean => narrow || windowWidth < 1200;
const subscribeResize = (l: () => void) => (window.addEventListener("resize", l), () => window.removeEventListener("resize", l));

/** The shell draws every action inline unless it is narrow: a compact toolbar tells it so, and the title keeps its room. */
export const shellBase = (base: PageToolbarProps["base"], compact: boolean): PageToolbarProps["base"] => (compact && !base.narrow ? { ...base, narrow: true } : base);

export function PerformanceToolbar({ base, bridge }: PageToolbarProps) {
  const s = usePerformance();
  const sheets = useSheet();
  const compact = isCompact(base.narrow, useSyncExternalStore(subscribeResize, () => window.innerWidth, () => 1400));
  useEffect(() => void sheets.register("performance-brief", BriefSheet as never), [sheets]);
  const openBrief = () => exportBrief(bridge, { period: s.period, callType: s.callType }, sheets);
  const choose = (scope: Partial<{ period: PerfPeriod; callType: CallTypeId | null }>) => void chooseScope(bridge, scope);
  const trailing = (
    <>
      <SegmentedControl label={t("perf.period")} items={PERIODS.map(([value, key]) => ({ value, label: t(key) }))} value={s.period} onAction={(v) => choose({ period: v as PerfPeriod })} />
      <PopupButton variant="toolbar" label={t("perf.call_type")} options={[{ value: ALL, label: t("perf.all_calls") }, ...s.types.map((x) => ({ value: x.id, label: x.label }))]} value={s.callType ?? ALL} onAction={(v: string) => choose({ callType: v === ALL ? null : (v as CallTypeId) })} />
      <PushButton label={t("perf.brief.export")} onAction={openBrief} />
    </>
  );
  const actions = compact ? narrowActions({ period: s.period, callType: s.callType, types: s.types, exportBrief: openBrief, choose }) : [];
  return <MainToolbar {...shellBase(base, compact)} region="PF-R1" title={t("perf.title")} subtitle={subtitleOf(s.overview)} hasSearch={false} actions={actions} trailing={compact ? undefined : trailing} />;
}
