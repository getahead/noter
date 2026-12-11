// MW-R5 on Performance: the app's banners and, when the core says last night's roll-up failed, its banner with Run Now.
import { useWindow } from "../../app/use-window";
import { useEffect } from "react";
import type { MsgKey } from "../../i18n/en";
import { t } from "../../i18n/format";
import { BannerSlot } from "../../ui/feedback/inline-banner";
import type { PageBannerProps } from "../shell/pages";
import { usePerformance } from "./actions";
import { followRun, runRollup, useRollup } from "./rollup-actions";
import { rollupView } from "./rollup-model";

const TEXT: Record<"failed" | "blocked" | "run_failed", MsgKey> = { failed: "perf.rollup.failed", blocked: "perf.rollup.blocked", run_failed: "perf.rollup.run_failed" };

// @cpt-flow:cpt-noter-flow-ui-performance-rollup:p6
export function PerformanceBanners({ bridge, appBannerList = [], onDismiss }: PageBannerProps) {
  const overview = usePerformance().overview;
  const st = useRollup();
  const run = useWindow(bridge, (s) => (st.runId ? Object.values(s.jobs).find((r) => r.id === st.runId) : undefined));
  useEffect(() => void followRun(bridge, run), [bridge, run?.status]);
  const view = rollupView(overview?.roll_up_failed === true, st, run);
  // @cpt-begin:cpt-noter-flow-ui-performance-rollup:p6:inst-progress
  const text = !view ? "" : view.kind === "running" ? (view.percent === null ? t("perf.rollup.running") : t("perf.rollup.progress", { percent: view.percent })) : t(TEXT[view.kind]);
  // @cpt-end:cpt-noter-flow-ui-performance-rollup:p6:inst-progress
  const banner = view ? [{ id: "perf-rollup", severity: "error" as const, text, actions: [{ label: t("perf.rollup.run"), loading: view.busy, onAction: () => void runRollup(bridge) }] }] : [];
  // @cpt-begin:cpt-noter-flow-ui-performance-rollup:p6:inst-return
  return <BannerSlot banners={[...appBannerList, ...banner]} region="MW-R5" onDismiss={onDismiss} />;
  // @cpt-end:cpt-noter-flow-ui-performance-rollup:p6:inst-return
}
PerformanceBanners.includesAppBanners = true;
