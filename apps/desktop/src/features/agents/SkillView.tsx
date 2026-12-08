// AG-R3 Skill view: the role's skill file read and saved through the core with its own revision.
import { useEffect, useState } from "react";

import type { Bridge } from "../../app/bridge/bridge";
import type { AgentView } from "../../core/bindings";
import { locale, t } from "../../i18n/format";
import { holdUndo } from "../history/undo";
import { EmptyState } from "../../ui/feedback/empty-state";
import { InlineBanner } from "../../ui/feedback/inline-banner";
import { PopupButton } from "../../ui/primitives/popup-button";
import { PushButton } from "../../ui/primitives/push-button";
import { TextField } from "../../ui/primitives/text-field";
import { getSkill, importSkill, lineDiff, pickVersion, resetSkill, saveSkill, SKILL_LOADING, toggleCompare, type SkillState } from "./skill";

/** Unsaved skill text by agent: changing the selection keeps it (window lifetime). */
const drafts = new Map<string, string>();

export function SkillView({ bridge, agent: a }: { bridge: Bridge; agent: AgentView }) {
  const [s, setS] = useState<SkillState>(SKILL_LOADING);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let live = true;
    void getSkill(bridge, a.id, { draft: drafts.get(a.id) ?? null }).then((next) => live && setS(next));
    return () => void (live = false);
  }, [bridge, a.id]);
  const run = async (f: () => Promise<SkillState>) => {
    setBusy(true);
    const next = await f();
    setBusy(false);
    if (next.draft === null) drafts.delete(a.id);
    else drafts.set(a.id, next.draft);
    const { undo, ...shown } = next;
    setS({ ...shown, undo: null });
    if (undo) holdUndo({ target: { type: "change", change_id: undo.change_id }, message: undo.message, refresh: () => getSkill(bridge, a.id).then((x) => setS(x)) });
  };
  const restore = () => void run(() => resetSkill(bridge, s, a.id, a.name));
  return (
    <SkillBody
      agent={a}
      s={s}
      busy={busy}
      onEdit={(v) => (drafts.set(a.id, v), setS({ ...s, draft: v, reset: false }))}
      onSave={() => void run(() => saveSkill(bridge, s))}
      onRevert={() => (drafts.delete(a.id), setS({ ...s, draft: null, error: null }))}
      onRestore={restore}
      onImport={() => void run(() => importSkill(bridge, s, a.name))}
      onVersion={(rev) => void run(() => pickVersion(bridge, s, rev))}
      onCompare={() => void run(() => toggleCompare(bridge, s))}
      onRetry={() => void run(() => getSkill(bridge, a.id, { draft: s.draft }))}
      onDismiss={() => setS({ ...s, error: null })}
    />
  );
}

export interface SkillBodyProps {
  agent: AgentView;
  s: SkillState;
  busy: boolean;
  onEdit: (body: string) => void;
  onSave: () => void;
  onRevert: () => void;
  onRestore: () => void;
  onImport: () => void;
  onVersion: (rev: number) => void;
  onCompare: () => void;
  onRetry: () => void;
  onDismiss: () => void;
}

/** What the Skill view draws for each state: loading, ready with its editor, missing with Restore, or the read error. */
export function SkillBody({ agent: a, s, busy, onEdit, onSave, onRevert, onRestore, onImport, onVersion, onCompare, onRetry, onDismiss }: SkillBodyProps) {
  const text = s.draft ?? s.skill?.body_md ?? "";
  return (
    <div className="ag-skill" data-state={s.status.toLowerCase()}>
      <div className="ag-skill__bar">
        <span className="np-mono np-dim">{a.skill_path}</span>
        <span className="ag-spacer" />
        {s.status === "READY" && s.versions.length > 0 && (
          <PopupButton
            label={t("agents.skill_version")}
            options={s.versions.map((v) => {
              const label = t("agents.skill_version_item", { kind: t(KIND[v.kind]), date: new Intl.DateTimeFormat(locale(), { dateStyle: "medium", timeStyle: "short" }).format(v.created_at) });
              return { value: String(v.rev), label: v.current ? t("agents.skill_current", { label }) : label };
            })}
            value={String(s.versions.find((v) => v.current)?.rev ?? "")}
            disabled={busy}
            onAction={(v) => onVersion(Number(v))}
          />
        )}
        {s.status === "READY" && <PushButton label={s.compare === null ? t("agents.skill_compare") : t("agents.skill_compare_off")} size="small" disabled={busy} onAction={onCompare} />}
        {s.status !== "LOADING" && s.status !== "ERROR" && <PushButton label={t("agents.skill_import")} size="small" disabled={busy} onAction={onImport} />}
        {a.builtin && s.status === "READY" && <PushButton label={t("agents.skill_reset")} size="small" disabled={busy} onAction={onRestore} />}
      </div>
      {s.reset && <InlineBanner banner={{ id: "ag-reset", severity: "success", text: t("agents.skill_reset_done", { name: a.name }), dismissible: false }} />}
      {s.error && <InlineBanner banner={{ id: "ag-skill-err", severity: "error", text: s.error }} onDismiss={onDismiss} />}
      {s.status === "MISSING" && (
        <>
          <InlineBanner banner={{ id: "ag-missing", severity: "error", text: t("agents.skill_missing"), actions: [{ label: t("agents.skill_restore"), onAction: onRestore }, { label: t("agents.skill_import"), onAction: onImport }], dismissible: false }} />
          <EmptyState variant="section" title={t("agents.skill_empty")} />
        </>
      )}
      {s.status === "ERROR" && <InlineBanner banner={{ id: "ag-skill-read", severity: "error", text: t("agents.read_error"), actions: [{ label: t("action.try_again"), onAction: onRetry }] }} />}
      {s.status === "READY" && (
        <>
          {s.compare !== null && <Diff from={s.compare} to={text} />}
          <TextField multiline mono rows={18} value={text} ariaLabel={t("agents.skill_label", { name: a.name })} onChange={onEdit} />
          <div className="ag-skill__acts">
            <PushButton label={t("agents.skill_revert")} disabled={s.draft === null || busy} onAction={onRevert} />
            <PushButton label={t("agents.skill_save")} variant="primary" disabled={s.draft === null} loading={busy} onAction={onSave} />
          </div>
        </>
      )}
    </div>
  );
}

const KIND = { built_in: "agents.skill_kind.built_in", user_edit: "agents.skill_kind.user_edit", imported: "agents.skill_kind.imported" } as const;
const MARK = { add: ["ag-diff__add", "+ "], del: ["ag-diff__del", "- "], same: ["ag-diff__same", "  "] } as const;
/** The shown skill text against the newest built-in text, one line per row. */
function Diff({ from, to }: { from: string; to: string }) {
  const lines = lineDiff(from, to);
  if (lines.every((l) => l.kind === "same")) return <div className="np-dim">{t("agents.skill_diff_same")}</div>;
  return (
    <pre className="ag-diff np-mono" aria-label={t("agents.skill_compare")}>
      {lines.map((l, i) => (
        <div key={i} className={MARK[l.kind][0]}>{MARK[l.kind][1] + l.text}</div>
      ))}
    </pre>
  );
}
