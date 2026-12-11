// Settings › External Agents (docs/features/ui/external-agents.md): the grants, Add Grant… and the one-time token with
// its connection instructions. Level changes and revocation are a later slice.
import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import { createPortal } from "react-dom";

import { useWindow } from "../../app/use-window";
import type { ExternalGrant, ExternalGrantLevel, PrivacyMode, UiPrefs } from "../../core/bindings";
import { t } from "../../i18n/format";
import { Icon } from "../../ui/icons";
import { InlineBanner } from "../../ui/feedback/inline-banner";
import { EmptyState } from "../../ui/feedback/empty-state";
import { Link } from "../../ui/primitives/link";
import { PushButton } from "../../ui/primitives/push-button";
import { RadioGroup } from "../../ui/primitives/radio-group";
import { Sheet, SheetFooter } from "../../ui/primitives/sheet";
import { TextField } from "../../ui/primitives/text-field";
import { Group, Row } from "../settings/form";
import "./external-agents.css";
import type { PaneProps } from "../settings/pane-props";
import { createGrant, loadGrants } from "./actions";
import { CLIENT_KEY, CLIENTS, copyInstructions, creationStep, INITIAL_CREATION, instructionsFor, lastUseText, LEVEL_KEY, LEVEL_NOTE_KEY, LEVELS, listState, type Client, type Creation, type ListState } from "./grants";

const MODE_KEY = { cloud_allowed: "settings.privacy.mode_cloud", cloud_redacted: "settings.privacy.mode_redacted", local_only: "settings.privacy.mode_local" } as const satisfies Record<PrivacyMode, string>;

const SEP = " · ";

export interface ExternalAgentsViewProps {
  state: ListState;
  mode: PrivacyMode;
  prefs: UiPrefs | undefined;
  onAdd: () => void;
  onRetry: () => void;
  onPrivacy: () => void;
  /** The window's ST-R3 banner slot, above the pane title; without it the banner sits in the pane. */
  bannerSlot?: Element | null;
}

// @cpt-algo:cpt-noter-algo-ui-external-agents-load-pane:p7
/** The pane's markup for a list state; data and commands stay with `ExternalAgentsPane`. */
export function ExternalAgentsView({ state, mode, prefs, onAdd, onRetry, onPrivacy, bannerSlot }: ExternalAgentsViewProps) {
  // @cpt-begin:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-read-privacy
  const modeText = t(MODE_KEY[mode]);
  // @cpt-end:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-read-privacy
  // @cpt-begin:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-if-load-failed
  const failed = state.phase === "LOAD_ERROR";
  // @cpt-end:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-if-load-failed
  // @cpt-begin:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-if-empty
  const empty = state.phase === "EMPTY";
  // @cpt-end:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-if-empty
  if (failed) {
    // @cpt-begin:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-return-load-error
    const banner = (
      <div className="st-banner">
        <InlineBanner banner={{ id: "external-load-error", severity: "error", text: t("external.load_error"), actions: [{ label: t("action.try_again"), onAction: onRetry }] }} />
      </div>
    );
    return bannerSlot ? createPortal(banner, bannerSlot) : banner;
    // @cpt-end:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-return-load-error
  }
  if (state.phase === "LOADING") return null;
  const link = <Link label={t("external.privacy_link")} onAction={onPrivacy} />;
  // @cpt-begin:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-for-each-grant
  const rows = state.phase === "READY" ? state.grants.map((g) => <GrantRow key={g.id} grant={g} modeText={modeText} prefs={prefs} />) : null;
  // @cpt-end:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-for-each-grant
  return (
    <>
      {empty ? (
        // @cpt-begin:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-return-empty
        <EmptyState variant="first-use" icon="terminal" title={t("external.empty")} body={t("external.empty_body")} actionLabel={t("external.add")} onAction={onAdd} linkLabel={t("external.privacy_link")} onLink={onPrivacy} />
        // @cpt-end:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-return-empty
      ) : (
        // @cpt-begin:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-return-rows
        <>
          <Group title={t("external.title")}>
            {rows}
          </Group>
          <div className="ee-actions"><PushButton label={t("external.add")} onAction={onAdd} /></div>
          <div>{link}</div>
        </>
        // @cpt-end:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-return-rows
      )}
      <div className="np-dim">{t("external.audit_line")}</div>
    </>
  );
}

function GrantRow({ grant, modeText, prefs }: { grant: ExternalGrant; modeText: string; prefs: UiPrefs | undefined }) {
  // @cpt-begin:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-show-grant
  // @cpt-begin:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-show-never-used
  const note = <>{[modeText, t("external.sensitive_blocked"), lastUseText(grant, prefs)].map((x, i, all) => <span key={i} className="ee-nb">{x}{i < all.length - 1 && SEP}</span>)}</>;
  // @cpt-end:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-show-never-used
  return (
    <Row label={grant.client_label} note={note}>
      <span>{t(LEVEL_KEY[grant.access_level])}</span>
    </Row>
  );
  // @cpt-end:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-show-grant
}

export interface CreationBodyProps {
  creation: Creation;
  onEdit: (patch: { name?: string; level?: ExternalGrantLevel }) => void;
  onSubmit: () => void;
  onCopy: (client: Client) => void;
}

// @cpt-dod:cpt-noter-dod-ui-external-agents-token:p7
/** What the creation sheet shows in its FORM, CREATING and REVEALED phases. */
export function CreationBody({ creation, onEdit, onSubmit, onCopy }: CreationBodyProps) {
  if (creation.phase === "FORM" || creation.phase === "CREATING") {
    const busy = creation.phase === "CREATING";
    const error = creation.phase === "FORM" ? creation.error : null;
    // @cpt-begin:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-open-form
    // @cpt-begin:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-show-levels
    // @cpt-begin:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-explain-levels
    return (
      <>
        <TextField label={t("external.name")} showLabel placeholder={t("external.name_placeholder")} value={creation.name} disabled={busy} onChange={(name) => onEdit({ name })} onEnter={onSubmit} />
        <RadioGroup name="external-level" label={t("external.level_label")} value={creation.level} options={LEVELS.map((l) => ({ value: l, label: t(LEVEL_KEY[l]), note: t(LEVEL_NOTE_KEY[l]), disabled: busy }))} onAction={(level) => onEdit({ level: level as ExternalGrantLevel })} />
        <div className="np-dim">{t("external.levels_note")}</div>
        {error && <div role="alert" className="it-row__error">{t(error)}</div>}
      </>
    );
    // @cpt-end:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-explain-levels
    // @cpt-end:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-show-levels
    // @cpt-end:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-open-form
  }
  if (creation.phase !== "REVEALED") return null;
  const { token, copied, copyError } = creation;
  // @cpt-begin:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-show-token
  // @cpt-begin:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-connect-client
  // @cpt-begin:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-use-client
  return (
    <>
      <div>{t("external.token_once")}</div>
      <TextField variant="multi" rows={Math.max(1, Math.ceil(token.length / 44))} ariaLabel={t("external.token")} readonly mono value={token} cls="ee-token" />
      <div className="np-dim"><Icon name="warning" size={12} /> {t("external.copy_warning")}</div>
      {CLIENTS.map((client) => (
        <section key={client}>
          <h4>{t(CLIENT_KEY[client])}</h4>
          <pre className="np-mono ee-steps" tabIndex={0}>{instructionsFor(client, token)}</pre>
          {/* @cpt-begin:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-if-copy */}
          <PushButton label={t("external.copy_for", { client: t(CLIENT_KEY[client]) })} size="small" disabled={copied !== null} onAction={() => onCopy(client)} />
          {/* @cpt-end:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-if-copy */}
          {copied === client && <div role="status" className="ee-feedback">{t("external.copied", { client: t(CLIENT_KEY[client]) })}</div>}
          {copyError === client && <div role="alert" className="it-row__error ee-feedback">{t("external.copy_failed")}</div>}
        </section>
      ))}
    </>
  );
  // @cpt-end:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-use-client
  // @cpt-end:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-connect-client
  // @cpt-end:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-show-token
}

// @cpt-component:cpt-noter-component-ui-external-agents-pane:p7
export function ExternalAgentsPane({ bridge, settings }: PaneProps) {
  const prefs = useWindow(bridge, (s) => s.app?.prefs);
  const [state, setState] = useState<ListState>({ phase: "LOADING" });
  const [creation, dispatch] = useReducer(creationStep, INITIAL_CREATION);
  const [, setNow] = useState(0);
  const [slot, setSlot] = useState<Element | null>(null);
  useEffect(() => {
    const found = globalThis.document?.querySelector('[data-region="ST-R3-slot"]');
    if (found) setSlot(found);
  }, []);
  const alive = useRef(true);
  // set again on mount: the development double mount runs the cleanup first
  useEffect(() => ((alive.current = true), () => void (alive.current = false)), []);

  // @cpt-begin:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-load-pane
  const load = useCallback(async () => {
    const read = await loadGrants(bridge);
    if (alive.current) setState(listState(read));
  }, [bridge]);
  // once per instance: a development remount must not ask the core twice
  const asked = useRef(false);
  useEffect(() => {
    if (!asked.current) void load();
    asked.current = true;
  }, [load]);
  // @cpt-end:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-load-pane
  // @cpt-begin:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-refresh-last-use
  // @cpt-begin:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-return-last-use
  // coming back to the window rereads the grants for their last use; the rows stay while it reads
  useEffect(() => {
    const on = () => void load();
    globalThis.addEventListener?.("focus", on);
    return () => globalThis.removeEventListener?.("focus", on);
  }, [load]);
  // @cpt-end:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-return-last-use
  // @cpt-end:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-refresh-last-use

  const submit = async () => {
    if (creation.phase !== "FORM" || !creation.name.trim()) return;
    const { name, level } = creation;
    dispatch({ t: "submit" });
    const res = await createGrant(bridge, name.trim(), level);
    if (!alive.current) return;
    if ("created" in res) {
      dispatch({ t: "created", grant: res.created.grant, token: res.created.token });
      void load();
    } else dispatch({ t: "refused", error: res.error });
  };
  const copy = async (client: Client) => {
    if (creation.phase !== "REVEALED") return;
    // @cpt-begin:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-copy-instructions
    dispatch({ t: "copy", client, result: await copyInstructions(client, creation.token, (text) => globalThis.navigator.clipboard.writeText(text)) });
    // @cpt-end:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-copy-instructions
    setNow((n) => n + 1);
  };
  // @cpt-begin:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-clear-token
  const close = () => dispatch({ t: "dismiss" });
  // @cpt-end:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-clear-token
  const heading = creation.phase === "REVEALED" ? t("external.created_title", { name: creation.grant.client_label }) : t("external.sheet_title");
  const privacy = () => void bridge.act("window:navigate", "window_navigate", () => bridge.core.windowNavigate({ target: { type: "settings", pane: "privacy" } }));

  return (
    <>
      <ExternalAgentsView state={state} mode={settings.privacy.mode} prefs={prefs} onAdd={() => dispatch({ t: "open" })} onRetry={() => void load()} onPrivacy={privacy} bannerSlot={slot} />
      {creation.phase !== "CLOSED" && (
        <Sheet title={heading} width={520} busy={creation.phase === "CREATING"} onCancel={close} onDefault={() => (creation.phase === "REVEALED" ? close() : void submit())}>
          <div className="np-sheet__head">
            <div className="np-sheet__title">{heading}</div>
          </div>
          <div className="np-sheet__body">
            <CreationBody creation={creation} onEdit={(patch) => dispatch({ t: "edit", ...patch })} onSubmit={() => void submit()} onCopy={(c) => void copy(c)} />
          </div>
          <SheetFooter
            defaultButton={creation.phase === "REVEALED"
              ? <PushButton label={t("external.done")} variant="primary" onAction={close} />
              : <PushButton label={t("external.create")} variant="primary" disabled={creation.phase !== "FORM" || !creation.name.trim()} loading={creation.phase === "CREATING"} onAction={() => void submit()} />}
          >
            {creation.phase !== "REVEALED" && <PushButton label={t("external.cancel")} onAction={close} />}
          </SheetFooter>
        </Sheet>
      )}
    </>
  );
}
