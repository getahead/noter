// AG-R3 Skill view: the role's skill file read and saved through the core with its own revision.
import { useEffect, useState } from "react";

import type { Bridge } from "../../app/bridge/bridge";
import type { AgentView } from "../../core/bindings";
import { t } from "../../i18n/format";
import { EmptyState } from "../../ui/feedback/empty-state";
import { InlineBanner } from "../../ui/feedback/inline-banner";
import { PushButton } from "../../ui/primitives/push-button";
import { TextField } from "../../ui/primitives/text-field";
import { getSkill, resetSkill, saveSkill, SKILL_LOADING, type SkillState } from "./skill";

/** Unsaved skill text by agent: changing the selection keeps it (window lifetime). */
const drafts = new Map<string, string>();
export const skillDrafts = drafts;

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
    setS(next);
  };
  const restore = () => void run(() => resetSkill(bridge, s, a.id));
  return (
    <SkillBody
      agent={a}
      s={s}
      busy={busy}
      onEdit={(v) => (drafts.set(a.id, v), setS({ ...s, draft: v, reset: false }))}
      onSave={() => void run(() => saveSkill(bridge, s))}
      onRevert={() => (drafts.delete(a.id), setS({ ...s, draft: null, error: null }))}
      onRestore={restore}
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
  onRetry: () => void;
  onDismiss: () => void;
}

/** What the Skill view draws for each state: loading, ready with its editor, missing with Restore, or the read error. */
export function SkillBody({ agent: a, s, busy, onEdit, onSave, onRevert, onRestore, onRetry, onDismiss }: SkillBodyProps) {
  const text = s.draft ?? s.skill?.body_md ?? "";
  return (
    <div className="ag-skill" data-state={s.status.toLowerCase()}>
      <div className="ag-skill__bar">
        <span className="np-mono np-dim">{a.skill_path}</span>
        <span className="ag-spacer" />
        {a.builtin && s.status === "READY" && <PushButton label={t("agents.skill_reset")} size="small" disabled={busy} onAction={onRestore} />}
      </div>
      {s.reset && <InlineBanner banner={{ id: "ag-reset", severity: "success", text: t("agents.skill_reset_done", { name: a.name }), dismissible: false }} />}
      {s.error && <InlineBanner banner={{ id: "ag-skill-err", severity: "error", text: s.error }} onDismiss={onDismiss} />}
      {s.status === "MISSING" && (
        <>
          <InlineBanner banner={{ id: "ag-missing", severity: "error", text: t("agents.skill_missing"), actions: [{ label: t("agents.skill_restore"), onAction: onRestore }], dismissible: false }} />
          <EmptyState variant="section" title={t("agents.skill_empty")} />
        </>
      )}
      {s.status === "ERROR" && <InlineBanner banner={{ id: "ag-skill-read", severity: "error", text: t("agents.read_error"), actions: [{ label: t("action.try_again"), onAction: onRetry }] }} />}
      {s.status === "READY" && (
        <>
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
