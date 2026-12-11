// Settings › Maintenance: the nightly window, the jobs with Run Now and Cancel, and the evidence sources. The core
// owns every run and detection; this pane shows what `jobs_list` and `jobs:progress` say and sends wanted values.
import { Icon } from "../../ui/icons";
import { useCallback, useEffect, useState } from "react";

import { useWindow } from "../../app/use-window";
import type { JobList, JobRow, JobRunRow, MaintenanceSettings, UiPrefs } from "../../core/bindings";
import { t } from "../../i18n/format";
import { InlineBanner } from "../../ui/feedback/inline-banner";
import { Checkbox } from "../../ui/primitives/checkbox";
import { Link } from "../../ui/primitives/link";
import { PushButton } from "../../ui/primitives/push-button";
import { TextField } from "../../ui/primitives/text-field";
import { saveSection, useRowErrors } from "../settings/actions";
import { Group, Row } from "../settings/form";
import type { PaneProps } from "../settings/pane-props";
import { backupsValid, jobState, latestRun, runDetail, timeValid, type JobState } from "./maintenance";

const STATE_KEY = { IDLE: "maintenance.state.IDLE", OFF: "maintenance.state.OFF", WAITING: "maintenance.state.WAITING", RUNNING: "maintenance.state.RUNNING", PAUSED: "maintenance.state.PAUSED", SUCCEEDED: "maintenance.state.SUCCEEDED", FAILED: "maintenance.state.FAILED", CANCELLED: "maintenance.state.CANCELLED" } as const;
const EVIDENCE = [["jira", "maintenance.jira", "acli"], ["bitbucket", "maintenance.bitbucket", "bkt"], ["github", "maintenance.github", "gh"], ["later_calls", "maintenance.later_calls", null]] as const;

// @cpt-dod:cpt-noter-dod-ui-activity-maintenance:p6
export function MaintenancePane({ bridge, settings }: PaneProps) {
  const [list, setList] = useState<JobList | null>(null);
  const [failed, setFailed] = useState(false);
  const [refused, setRefused] = useState<string | null>(null);
  const runs = useWindow(bridge, (s) => s.jobs);
  const prefs = useWindow(bridge, (s) => s.app?.prefs);
  const rowError = useRowErrors(bridge);

  // @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-read
  const load = useCallback(async () => {
    const res = await bridge.act("jobs:list", "jobs_list", () => bridge.core.jobsList({}));
    setFailed(res.status !== "ok");
    if (res.status === "ok") setList(res.data);
  }, [bridge]);
  useEffect(() => void load(), [load]);
  // @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-read
  // @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-finish
  // a terminal run event rereads the list; the UI never decides a failure is resolved
  const terminal = Object.values(runs).filter((r) => r.status === "succeeded" || r.status === "failed" || r.status === "cancelled").length;
  useEffect(() => void (terminal && load()), [terminal, load]);
  // @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-finish

  const act = async (job: JobRow, run: () => ReturnType<typeof bridge.act>) => {
    const res = await run();
    setRefused(res.status === "ok" || res.error.code === "job_blocked" ? null : job.name);
    await load();
  };
  // @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-run
  const runNow = (j: JobRow) => void act(j, () => bridge.act("jobs:run", "job_run_now", () => bridge.core.jobRunNow({ job_id: j.id })));
  // @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-run
  // @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-progress
  const cancel = (j: JobRow) => void act(j, () => bridge.act("jobs:cancel", "job_cancel", () => bridge.core.jobCancel({ job_id: j.id })));
  // @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-progress
  // @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-update
  const enable = (j: JobRow, enabled: boolean) => void act(j, () => bridge.act("jobs:update", "job_update", () => bridge.core.jobUpdate({ job_id: j.id, enabled })));
  // @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-update
  // @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-policy
  const showActivity = () => void bridge.act("window:navigate", "window_navigate", () => bridge.core.windowNavigate({ target: { type: "activity" } }));
  // @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-policy

  return (
    <MaintenanceView
      m={settings.maintenance}
      evidence={settings.evidence}
      // @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-return
      list={list}
      // @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-return
      failed={failed}
      refused={refused}
      runs={runs}
      prefs={prefs}
      rowError={(path) => rowError("maintenance", path)}
      onSave={(edits) => void saveSection(bridge, "maintenance", edits)}
      onEvidence={(key, on) => void saveSection(bridge, "evidence", { [key]: on })}
      onEnable={enable}
      onRun={runNow}
      onCancel={cancel}
      // @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-check
      onCheck={() => void load()}
      // @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-check
      onShowActivity={showActivity}
    />
  );
}

export interface MaintenanceViewProps {
  m: MaintenanceSettings;
  evidence: Record<(typeof EVIDENCE)[number][0], boolean>;
  list: JobList | null;
  failed: boolean;
  refused: string | null;
  runs: Record<string, JobRunRow>;
  prefs?: UiPrefs;
  rowError: (path: string) => string | null;
  onSave: (edits: Partial<MaintenanceSettings>) => void;
  onEvidence: (key: (typeof EVIDENCE)[number][0], on: boolean) => void;
  onEnable: (job: JobRow, enabled: boolean) => void;
  onRun: (job: JobRow) => void;
  onCancel: (job: JobRow) => void;
  onCheck: () => void;
  onShowActivity: () => void;
}

/** Validates on blur: a bad value stays in the field with its message and nothing is sent. */
function Field({ label, value, valid, message, onCommit, number }: { label: string; value: string; valid: (s: string) => boolean; message: string; onCommit: (s: string) => void; number?: boolean }) {
  const [text, setText] = useState<string | null>(null);
  const bad = text !== null && !valid(text);
  const commit = () => {
    if (text !== null && valid(text) && text !== value) onCommit(text);
    if (text === null || valid(text)) setText(null);
  };
  return (
    <>
      <span onBlur={commit}>
        <TextField variant={number ? "number" : "single"} ariaLabel={label} cls="st-num" value={text ?? value} invalid={bad} onChange={setText} onEnter={commit} />
      </span>
      {bad && <span className="st-row__err" role="alert">{message}</span>}
    </>
  );
}

export function MaintenanceView(p: MaintenanceViewProps) {
  return (
    <>
      <Group title={t("maintenance.schedule")}>
        <Row label={t("maintenance.window")}>
          <Field label={t("maintenance.window_start")} value={p.m.window_start} valid={timeValid} message={t("maintenance.bad_time")} onCommit={(s) => p.onSave({ window_start: s })} />
          <Field label={t("maintenance.window_end")} value={p.m.window_end} valid={timeValid} message={t("maintenance.bad_time")} onCommit={(s) => p.onSave({ window_end: s })} />
        </Row>
        <Row error={p.rowError("allow_on_battery")}>
          <Checkbox label={t("maintenance.battery")} checked={p.m.allow_on_battery} onAction={(on) => p.onSave({ allow_on_battery: on })} />
        </Row>
        <Row label={t("maintenance.backups")}>
          <Field label={t("maintenance.backups")} number value={String(p.m.backups_kept)} valid={(s) => backupsValid(Number(s))} message={t("maintenance.bad_backups")} onCommit={(s) => p.onSave({ backups_kept: Number(s) })} />
        </Row>
      </Group>
      <Group title={t("maintenance.jobs")}>
        {p.failed && <InlineBanner banner={{ id: "jobs-error", severity: "error", text: t("maintenance.read_error"), actions: [{ label: t("action.try_again"), onAction: p.onCheck }] }} />}
        {p.refused && <InlineBanner banner={{ id: "job-refused", severity: "error", text: t("maintenance.run_failed", { name: p.refused }) }} />}
        {(p.list?.jobs ?? []).map((j) => {
          // @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-else-running
          const run = latestRun(j, p.runs);
          // @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-else-running
          // @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-blocked
          const state: JobState = jobState(j, run);
          // @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-blocked
          // @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-if-blocked
          const active = state === "RUNNING" || state === "PAUSED" || (state === "WAITING" && !j.blocked_by_call);
          // @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-if-blocked
          return (
            <Row key={j.id} label={j.name} note={<>{state === "WAITING" && <Icon name="clock" size={12} />}{[t(STATE_KEY[state]), ...runDetail(run, p.prefs), j.trigger, j.blocked_by_call && t("maintenance.call_block")].filter(Boolean).join(" · ")}</>}>
              <Checkbox ariaLabel={j.name} checked={j.enabled} onAction={(on) => p.onEnable(j, on)} />
              {active ? (
                <PushButton label={t("maintenance.cancel")} size="small" onAction={() => p.onCancel(j)} />
              ) : (
                <PushButton label={t("maintenance.run_now")} size="small" disabled={j.blocked_by_call} onAction={() => p.onRun(j)} />
              )}
            </Row>
          );
        })}
      </Group>
      <Group title={t("maintenance.evidence")} foot={t("maintenance.policy")}>
        {EVIDENCE.map(([key, label, tool]) => {
          // the core names each evidence tool's state in `jobs_list` (CliTool acli, bkt, gh)
          // @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-tools
          // @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-if-missing
          const info = tool && p.list?.evidence_tools.find((x) => x.tool === tool);
          // @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-if-missing
          // @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-tools
          return (
            <Row key={key} note={tool && info ? (info.installed ? [t("maintenance.tool_detected"), info.version].filter(Boolean).join(" · ") : t("maintenance.tool_missing", { tool })) : undefined}>
              <Checkbox label={t(label)} checked={p.evidence[key]} onAction={(on) => p.onEvidence(key, on)} />
            </Row>
          );
        })}
        <Row>
          <PushButton label={t("maintenance.check_again")} onAction={p.onCheck} />
          <Link label={t("maintenance.show_activity")} onAction={p.onShowActivity} />
        </Row>
      </Group>
    </>
  );
}
