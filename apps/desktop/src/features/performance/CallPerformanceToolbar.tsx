// PCP-R1: Back (the shell's), the call's title, its date and length, and Open Call.
import { locale, t } from "../../i18n/format";
import { PushButton } from "../../ui/primitives/push-button";
import type { PageToolbarProps } from "../shell/pages";
import { MainToolbar } from "../shell/toolbar";
import { useCallPerf } from "./call-actions";

/** "{date} · {length} · Call performance"; the length only when the core sent it. */
export function callSubtitle(perf: { call: { started_at: number }; duration_ms?: number | null }): string {
  const date = new Intl.DateTimeFormat(locale(), { dateStyle: "medium" }).format(perf.call.started_at);
  const length = perf.duration_ms == null ? null : t("perf.call.minutes", { count: Math.max(1, Math.round(perf.duration_ms / 60_000)) });
  return [date, length, t("perf.call.title")].filter(Boolean).join(" · ");
}

export function CallPerformanceToolbar({ base, bridge }: PageToolbarProps) {
  const perf = useCallPerf().perf;
  // @cpt-begin:cpt-noter-flow-ui-performance-call:p6:inst-open-call
  const open = () => perf && void bridge.act("window:navigate", "window_navigate", () => bridge.core.windowNavigate({ target: { type: "call_page", call_id: perf.call.id, tab: "summary" } }));
  // @cpt-end:cpt-noter-flow-ui-performance-call:p6:inst-open-call
  // @cpt-begin:cpt-noter-flow-ui-performance-call:p6:inst-head
  return <MainToolbar {...base} region="PCP-R1" title={perf?.call.title ?? t("perf.call.title")} subtitle={perf ? callSubtitle(perf) : undefined} hasSearch={false} trailing={<PushButton label={t("perf.call.open")} disabled={!perf} onAction={open} />} />;
  // @cpt-end:cpt-noter-flow-ui-performance-call:p6:inst-head
}
