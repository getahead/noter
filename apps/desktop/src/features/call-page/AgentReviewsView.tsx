// The Agent Reviews view (PC-R7): one review per agent that wrote one for the call, with its meta line, versions and the
// thumbs Useful / Not Useful, then Cards from this call as read-only compact cards. Reviews come from `outputs_get`
// (`role_reviews.reviews`, kept as the call's own, whatever agents are enabled today), cards from `cards_subscribe`.
import { useEffect, useState } from "react";

import type { Bridge } from "../../app/bridge/bridge";
import { useWindow } from "../../app/use-window";
import type { Rating, RoleReview, UiPrefs } from "../../core/bindings";
import { clock, t } from "../../i18n/format";
import { IconButton } from "../../ui/primitives/icon-button";
import { AgentBadge, CopilotCard } from "../copilot/CopilotCard";
import { MarkdownBody } from "./markdown";
import { loadVersions, rateReview, readVersion, reviewsKey } from "./outputs-actions";
import { bodyOf, useOutputs, useVersions } from "./outputs-cache";
import { reviewVersionId, runtimeLabel, versionLabel } from "./outputs-logic";
import { VersionMenu } from "./VersionSwitcher";

export function ReviewRow({ bridge, review, prefs }: { bridge: Bridge; review: RoleReview; prefs: UiPrefs }) {
  const id = review.summary_id;
  const versions = useVersions(id);
  const [showing, setShowing] = useState<string | null>(null);
  const [menu, setMenu] = useState(false);
  const [failed, setFailed] = useState(false);
  const base = review.rating ?? null;
  // the answer of role_review_rate counts while the section still carries the rating it started from
  const [mine, setMine] = useState<{ base: Rating | null; rating: Rating | null } | null>(null);
  const rating = mine && mine.base === base ? mine.rating : base;
  useEffect(() => { if (!versions) void loadVersions(bridge, id); }, [bridge, id, versions]);
  const rate = async (next: Rating | null) => {
    const r = await rateReview(bridge, id, next);
    setFailed(r.status !== "ok");
    if (r.status === "ok") setMine({ base, rating: r.data.rating ?? null });
  };
  const show = async (versionId: string) => {
    if (await readVersion(bridge, id, versionId)) setShowing(versionId);
    setMenu(false);
  };
  const w = review.writer;
  const meta = [runtimeLabel(w.runtime), w.model, t("agentreviews.skill", { skill: w.skill, version: w.skill_version }), clock(w.generated_at, prefs)].join(" · ");
  const body = (showing && bodyOf(id, showing)?.body_md) || review.body_md;
  const list = versions?.versions ?? [];
  return (
    <section className="pc-sec" data-component="cpt-noter-component-ui-output-section" data-kind="role_reviews" aria-label={review.agent.name}>
      <div className="pc-sec__head">
        <span className="pc-sec__title"><AgentBadge agent={review.agent} merged={[]} /></span>
        <span className="pc-sec__actions">
          {list.length > 1 && (
            <VersionMenu id={reviewVersionId(id)} label={t("outputs.version")} open={menu} onToggle={() => setMenu(!menu)} onClose={() => setMenu(false)}
              items={list.map((v) => ({ label: versionLabel(v, prefs), ...(v.id === showing ? { checked: true } : {}), onSelect: () => void show(v.id) }))} />
          )}
          <IconButton icon="thumbUp" label={t("copilot.useful")} size="inline" pressed={rating === "up"} onAction={() => void rate(rating === "up" ? null : "up")} />
          <IconButton icon="thumbDown" label={t("copilot.not_useful")} size="inline" pressed={rating === "down"} onAction={() => void rate(rating === "down" ? null : "down")} />
        </span>
      </div>
      <div className="pc-sec__meta">{meta}</div>
      {failed && <div role="alert" className="pc-sec__error">{t("agentreviews.rate_error")}</div>}
      <div className="pc-sec__body"><MarkdownBody md={body} /></div>
    </section>
  );
}

// @cpt-flow:cpt-noter-flow-ui-copilot-read-cards:p1
export function AgentReviewsView({ bridge, callId }: { bridge: Bridge; callId: string }) {
  const outputs = useOutputs(callId);
  const sent = useWindow(bridge, (s) => s.sections[reviewsKey(callId)]);
  const prefs = useWindow(bridge, (s) => s.app?.prefs);
  const data = useWindow(bridge, (s) => s.streams.cards_subscribe?.data);
  const [now] = useState(Date.now);
  // @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-stored
  // a stored call answers with no stream; the snapshot is all there is
  useEffect(() => {
    void bridge.subscribe("cards_subscribe", { call_id: callId });
    return () => void bridge.unsubscribe("cards_subscribe");
  }, [bridge, callId]);
  const cards = data?.call_id === callId ? [...data.visible, ...data.earlier] : [];
  // @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-stored
  const reviews = (sent ?? outputs?.sections.find((s) => s.kind === "role_reviews"))?.reviews ?? [];
  if (!prefs) return null;
  return (
    <div className="pc-sum" data-region="PC-R7">
      {reviews.map((r) => <ReviewRow key={r.summary_id} bridge={bridge} review={r} prefs={prefs} />)}
      {cards.length > 0 && (
        <section className="pc-sec" aria-label={t("agentreviews.cards")}>
          <div className="pc-sec__head"><span className="pc-sec__title">{t("agentreviews.cards")}</span></div>
          <div role="list" className="pc-cards">
            {cards.map((c) => (
              <div role="listitem" key={c.id}>
                <CopilotCard bridge={bridge} card={c} variant="read-only" single={!!data?.status.single_agent} now={now} legend={null} />
              </div>
            ))}
          </div>
        </section>
      )}
      {!reviews.length && !cards.length && <p className="np-dim">{t("agentreviews.empty")}</p>}
    </div>
  );
}
