// The provenance chip (prototype C.provenanceChip): a time that opens its source. Click or Return resolves the span
// and opens the Transcript on it; the states while it does are on the chip itself.
import { useState } from "react";

import type { Bridge } from "../../app/bridge/bridge";
import type { TimeSpan } from "../../core/bindings";
import { t } from "../../i18n/format";
import { Icon, type IconName } from "../../ui/icons";
import { evidenceNotes, openEvidence, spanTime } from "./evidence";

type Phase = "idle" | "loading" | "gone" | "error";

// @cpt-component:cpt-noter-component-ui-provenance-chip:p1
export function ProvenanceChip({ bridge, span, variant = "timestamp", unverified = false, arrow = variant === "timestamp", text, glyph, cls }: { bridge: Bridge; span: TimeSpan; variant?: "chip" | "inline" | "timestamp"; unverified?: boolean; /** The timestamp's trailing ↗, as the prototype draws it on item, decision, question and search rows; Ask's citations have none. */ arrow?: boolean; /** The whole label in place of the bare time (a copilot card's **Backend sync · 2 Oct · 00:41:10**). */ text?: string; glyph?: IconName; cls?: string }) {
  const [phase, setPhase] = useState<Phase>("idle");
  const [notes, setNotes] = useState<ReturnType<typeof evidenceNotes> | null>(null);
  const open = async () => {
    setPhase("loading");
    const r = await openEvidence(bridge, span);
    if (r.status === "ok") setNotes(evidenceNotes(r.preview));
    setPhase(r.status === "ok" || r.status === "upgraded" ? "idle" : r.status); // upgraded: the Transcript opens and says so
  };
  const common = { "data-component": "cpt-noter-component-ui-provenance-chip", "data-variant": unverified ? "unverified" : variant, "data-state": phase } as const;
  if (phase === "gone") return <span {...common} className="np-prov is-gone">{t("items.source_deleted")}</span>;
  return (
    <>
      <button type="button" {...common} className={cls ? `np-prov ${cls}` : "np-prov"} disabled={phase === "loading"} aria-label={t("items.open_source", { at: text ?? spanTime(span) })} onClick={() => void open()}>
        {glyph && <Icon name={glyph} size={11} />}
        {phase === "loading" ? t("items.finding_source") : (text ?? spanTime(span))}
        {arrow && phase !== "loading" && <span aria-hidden="true">↗</span>}
      </button>
      {notes?.audioGone && <span role="status" className="np-dim">{t("items.audio_gone")}</span>}
      {notes?.archiveChanged && <span role="status" className="np-dim">{t("items.archive_changed")}</span>}
      {phase === "error" && (
        <span role="alert" className="np-prov__error">
          {t("items.source_error")} <button type="button" className="np-link" onClick={() => void open()}>{t("action.try_again")}</button>
        </span>
      )}
    </>
  );
}
