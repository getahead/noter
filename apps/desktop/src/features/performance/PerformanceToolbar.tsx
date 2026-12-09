// PF-R1: Performance's period and call-type scope, and the count of measured calls.
import type { CallTypeId, PerfPeriod } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { t } from "../../i18n/format";
import { PopupButton } from "../../ui/primitives/popup-button";
import { SegmentedControl } from "../../ui/primitives/segmented-control";
import type { PageToolbarProps } from "../shell/pages";
import { MainToolbar } from "../shell/toolbar";
import { chooseScope, usePerformance } from "./actions";

const ALL = "all";
const PERIODS: [PerfPeriod, MsgKey][] = [["last_call", "perf.period.last_call"], ["days7", "perf.period.days7"], ["days30", "perf.period.days30"]];

export function PerformanceToolbar({ base, bridge }: PageToolbarProps) {
  const s = usePerformance();
  const count = s.overview?.calls_measured;
  const trailing = (
    <>
      <SegmentedControl label={t("perf.period")} items={PERIODS.map(([value, key]) => ({ value, label: t(key) }))} value={s.period} onAction={(v) => void chooseScope(bridge, { period: v as PerfPeriod })} />
      <PopupButton variant="toolbar" label={t("perf.call_type")} options={[{ value: ALL, label: t("perf.all_calls") }, ...s.types.map((x) => ({ value: x.id, label: x.label }))]} value={s.callType ?? ALL} onAction={(v: string) => void chooseScope(bridge, { callType: v === ALL ? null : (v as CallTypeId) })} />
    </>
  );
  return <MainToolbar {...base} region="PF-R1" title={t("perf.title")} subtitle={count === undefined ? undefined : t("perf.subtitle", { count })} hasSearch={false} trailing={trailing} />;
}
