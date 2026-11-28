// C.copilotCard and C.agentBadge of the prototype (src/js/20-b-components.js, 04-shared.js) as React: the same
// classes and data attributes; only content the core supplies is drawn (no placeholder quote or Why now).
import { useEffect, useState, type KeyboardEvent } from "react";

import type { Bridge } from "../../app/bridge/bridge";
import type { AgentRef, CardView, Rating } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { t } from "../../i18n/format";
import { Icon } from "../../ui/icons";
import { Badge } from "../../ui/primitives/badge";
import { cx } from "../../ui/primitives/attrs";
import { IconButton } from "../../ui/primitives/icon-button";
import { Menu } from "../../ui/primitives/menu";
import { Popover } from "../../ui/primitives/popover";
import { Progress } from "../../ui/primitives/progress";
import { PushButton } from "../../ui/primitives/push-button";
import { ProvenanceChip } from "../items/ProvenanceChip";
import { langAttr } from "../transcript/model";
import { cardAge, cardLabel, kindLabel, type Legend } from "./model";

/** The agent badge (static on read-only cards); names over 16 characters keep 15 and an ellipsis. */
// @cpt-component:cpt-noter-component-ui-agent-badge:p1
export function AgentBadge({ agent, merged, onMute, onSettings }: { agent: AgentRef; merged: AgentRef[]; onMute?: () => void; onSettings?: () => void }) {
  const [anchor, setAnchor] = useState<HTMLElement | null>(null);
  const close = () => setAnchor(null);
  const name = agent.name.length > 16 ? `${agent.name.slice(0, 15)}…` : agent.name;
  const extra = merged.length > 0 && <span className="np-agent__merged">{t("copilot.merged_short", { names: merged.map((a) => a.name).join(", ") })}</span>;
  if (!onMute)
    return (
      <span className="np-agent" data-component="cpt-noter-component-ui-agent-badge" data-variant="static" title={agent.name}>
        {name}
        {extra}
      </span>
    );
  // @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-agent-menu
  return (
    <>
      <button
        type="button"
        className="np-agent np-agent--btn"
        data-component="cpt-noter-component-ui-agent-badge"
        data-variant="interactive"
        title={agent.name}
        aria-label={t("copilot.agent_options", { name: agent.name })}
        aria-haspopup="menu"
        aria-expanded={anchor !== null}
        onClick={(e) => setAnchor(anchor ? null : e.currentTarget)}
      >
        {name}
      </button>
      {extra}
      {anchor && (
        <Popover variant="item-menu" anchor={anchor} label={t("copilot.agent_options", { name: agent.name })} onClose={close}>
          <Menu
            items={[
              { label: t("copilot.mute_agent", { name: agent.name }), onSelect: onMute },
              { label: t("copilot.agent_settings"), onSelect: onSettings },
            ]}
            label={t("copilot.agent_options", { name: agent.name })}
            onClose={close}
          />
        </Popover>
      )}
    </>
  );
  // @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-agent-menu
}

const OUTCOME: Partial<Record<CardView["state"], MsgKey>> = {
  pinned: "copilot.outcome.pinned",
  dismissed: "copilot.outcome.dismissed",
  expired: "copilot.outcome.expired",
};

export interface CardHandlers {
  hold: (held: boolean) => void;
  pin: () => void;
  dismiss: () => void;
  rate: (rating: Rating | null) => void;
  copy: () => void;
  carry: (answer: "landed" | "keep_open" | "reopen") => void;
  muteAgent: (agent: AgentRef) => void;
  agentSettings: (agent: AgentRef) => void;
}

/** The source line: partial (**Finding the source…**), a guess, a time in a call, or the named source. */
function Source({ bridge, card }: { bridge: Bridge; card: CardView }) {
  const p = card.provenance;
  if (!p) return card.state === "streaming" ? <span className="np-prov is-disabled" data-state="loading">{t("copilot.finding_source")}</span> : null;
  if (p.type === "this_call" || p.type === "past_call") return <ProvenanceChip bridge={bridge} span={p.span} variant="chip" />;
  if (p.type === "model_guess")
    return (
      <span className="np-prov np-prov--guess" data-variant="unverified">
        <Icon name="warning" size={11} />
        {t("copilot.model_guess")}
      </span>
    );
  const text = p.type === "jira" ? p.key : p.type === "document" ? p.title : p.type === "live_lookup" ? p.server : p.label;
  return <span className="np-prov np-prov--chip"><span className="np-prov__text">{text}</span></span>;
}

// @cpt-component:cpt-noter-component-ui-copilot-card:p1
// @cpt-state:cpt-noter-state-ui-copilot-card:p1
export function CopilotCard({ bridge, card, variant, single, now, legend, question, isNew, on }: {
  bridge: Bridge;
  card: CardView;
  variant: "call" | "floating" | "read-only";
  single: boolean;
  now: number;
  /** The key legend: the number badge shows only with it. */
  legend: Legend | null;
  /** The question this solicited Answer replies to. */
  question?: string;
  isNew?: boolean;
  on?: CardHandlers;
}) {
  const [hover, setHover] = useState(false);
  const [focus, setFocus] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [copied, setCopied] = useState(false);
  const live = variant !== "read-only" && !!on;
  const held = live && (hover || focus || expanded);
  // @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-hold
  // @cpt-begin:cpt-noter-state-ui-copilot-card:p1:inst-held
  // @cpt-begin:cpt-noter-state-ui-copilot-card:p1:inst-release
  // held while hovered, focused or expanded; released when all three end (or the card goes)
  useEffect(() => {
    if (!held) return;
    on?.hold(true);
    return () => on?.hold(false);
    // one hold per held span, not per render
  }, [held, card.id]);
  // @cpt-end:cpt-noter-state-ui-copilot-card:p1:inst-release
  // @cpt-end:cpt-noter-state-ui-copilot-card:p1:inst-held
  // @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-hold
  useEffect(() => {
    if (!copied) return;
    const id = setTimeout(() => setCopied(false), 2000);
    return () => clearTimeout(id);
  }, [copied]);

  const age = cardAge(card.created_at, now);
  const writing = card.kind === "catch_up" && card.state === "streaming";
  const kindVariant = card.carry_forward ? "carry-forward" : card.kind === "answer" && card.solicited ? "solicited-answer" : card.kind.replace("_", "-");
  const state = writing || (card.state === "streaming" && !card.provenance) ? "partial" : expanded ? "expanded" : age.aged ? "aged" : "fresh";
  const showNum = live && legend !== null && card.number !== null;
  const outcome = variant === "read-only" ? (card.used ? "copilot.outcome.used" : OUTCOME[card.state]) : undefined;

  // @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-user-hold
  const toggle = () => live && setExpanded((x) => !x);
  const onKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    if (e.target !== e.currentTarget) return;
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      toggle();
    } else if (e.key === "Escape" && expanded) {
      e.stopPropagation();
      setExpanded(false);
    }
  };
  // @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-user-hold

  const actions = live && !writing && (
    <>
      {/* @cpt-begin:cpt-noter-flow-ui-copilot-card-action:p1:inst-carry */}
      {card.carry_forward?.type === "evidence_closure" ? (
        <PushButton label={t("copilot.reopen")} size="small" onAction={() => on.carry("reopen")} />
      ) : card.carry_forward ? (
        <>
          <PushButton label={t("copilot.landed")} size="small" onAction={() => on.carry("landed")} />
          <PushButton label={t("copilot.keep_open")} size="small" variant="quiet" onAction={() => on.carry("keep_open")} />
        </>
      ) : (
        // @cpt-end:cpt-noter-flow-ui-copilot-card-action:p1:inst-carry
        // @cpt-begin:cpt-noter-flow-ui-copilot-card-action:p1:inst-user-action
        <>
          {card.kind !== "catch_up" && <PushButton label={t(card.kind === "pin" ? "copilot.pin_action" : "copilot.pin")} size="small" onAction={on.pin} />}
          <PushButton label={t("copilot.dismiss")} size="small" variant="quiet" onAction={on.dismiss} />
        </>
        // @cpt-end:cpt-noter-flow-ui-copilot-card-action:p1:inst-user-action
      )}
    </>
  );

  return (
    <article
      data-component="cpt-noter-component-ui-copilot-card"
      data-variant={variant === "read-only" ? "read-only" : kindVariant}
      data-state={state}
      data-layout={variant}
      className={cx("cw-card", `cw-card--${variant}`, age.aged && "is-aged", isNew && "is-new", expanded && "is-expanded")}
      tabIndex={0}
      aria-label={cardLabel(card, age.text)}
      aria-expanded={live ? expanded : undefined}
      lang={langAttr(card.lang)}
      onMouseEnter={() => setHover(true)}
      onMouseLeave={() => setHover(false)}
      onFocus={() => setFocus(true)}
      onBlur={(e) => !e.currentTarget.contains(e.relatedTarget as Node | null) && setFocus(false)}
      onKeyDown={onKeyDown}
    >
      {/* @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-render */}
      <div className="cw-card__head">
        {!single && (
          <AgentBadge agent={card.agent} merged={card.merged_agents} onMute={live ? () => on.muteAgent(card.agent) : undefined} onSettings={live ? () => on.agentSettings(card.agent) : undefined} />
        )}
        <span className="cw-card__kind">{kindLabel(card)}</span>
        <span className="cw-card__age np-dim">· {age.text}</span>
        <span className="np-tb__spacer" />
        {showNum && (
          <span
            className="cw-num"
            data-component="cpt-noter-component-ui-primitives"
            data-primitive="key-cap"
            data-variant="number-badge"
            title={legend.dismiss ? t("copilot.pin_dismiss_help", { key: `${legend.pin}${card.number}`, dismiss: `${legend.dismiss}${card.number}` }) : t("copilot.pin_help", { key: `${legend.pin}${card.number}` })}
          >
            {card.number}
          </span>
        )}
        {outcome && <Badge text={t(outcome)} tone={card.state === "pinned" || card.used ? "success" : "neutral"} />}
      </div>
      {/* @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-render */}
      {/* @cpt-begin:cpt-noter-flow-ui-copilot-catch-up-ask:p1:inst-partial */}
      {writing ? (
        <div className="cw-card__body np-muted">
          <div>{card.title}</div>
          <div className="cw-card__writing">
            <Progress variant="spinner" label={t("copilot.writing")} />
            {t("copilot.writing")}
          </div>
        </div>
      ) : (
        // @cpt-end:cpt-noter-flow-ui-copilot-catch-up-ask:p1:inst-partial
        // @cpt-begin:cpt-noter-flow-ui-copilot-catch-up-ask:p1:inst-complete
        <div className="cw-card__body" onClick={toggle}>
          {question && <div className="cw-card__q">“{question}”</div>}
          {card.title}
          {card.body && <> {card.body}</>}
        </div>
        // @cpt-end:cpt-noter-flow-ui-copilot-catch-up-ask:p1:inst-complete
      )}
      <div className="cw-card__foot">
        <span className="cw-card__prov">
          <Source bridge={bridge} card={card} />
        </span>
        <span className="np-tb__spacer" />
        {actions}
      </div>
      {/* @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-expand */}
      {expanded && live && (
        <div className="cw-card__exp">
          {card.merged_agents.length > 0 && <div className="np-dim">{t("copilot.merged", { names: card.merged_agents.map((a) => a.name).join(", ") })}</div>}
          <div className="cw-card__fb">
            {/* @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-rate */}
            <IconButton icon="thumbUp" label={t("copilot.useful")} size="inline" pressed={card.rating === "up"} onAction={() => on.rate(card.rating === "up" ? null : "up")} />
            <IconButton icon="thumbDown" label={t("copilot.not_useful")} size="inline" pressed={card.rating === "down"} onAction={() => on.rate(card.rating === "down" ? null : "down")} />
            {/* @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-rate */}
            {/* @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-copy-source */}
            {card.kind === "answer" && (
              <PushButton
                label={t("copilot.copy")}
                size="small"
                variant="quiet"
                icon="copy"
                flash={copied ? t("copilot.copied") : undefined}
                onAction={() => {
                  on.copy();
                  setCopied(true);
                }}
              />
            )}
            {/* @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-copy-source */}
          </div>
        </div>
      )}
      {/* @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-expand */}
    </article>
  );
}
