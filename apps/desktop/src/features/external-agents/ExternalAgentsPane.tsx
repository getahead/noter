// Settings › External Agents (docs/features/ui/external-agents.md).
import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import { createPortal } from "react-dom";

import { useWindow } from "../../app/use-window";
import type { ExternalGrant, ExternalGrantLevel, PrivacyMode, UiPrefs } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { t } from "../../i18n/format";
import { Icon } from "../../ui/icons";
import { InlineBanner } from "../../ui/feedback/inline-banner";
import { EmptyState } from "../../ui/feedback/empty-state";
import { Link } from "../../ui/primitives/link";
import { askAlert } from "../../ui/dialogs/alerts";
import { PopupButton } from "../../ui/primitives/popup-button";
import { PushButton } from "../../ui/primitives/push-button";
import { RadioGroup } from "../../ui/primitives/radio-group";
import { Sheet, SheetFooter } from "../../ui/primitives/sheet";
import { TextField } from "../../ui/primitives/text-field";
import { Group, Row } from "../settings/form";
import "./external-agents.css";
import type { PaneProps } from "../settings/pane-props";
import { createGrant, grantError, loadGrants, revokeGrant, setGrantLevel } from "./actions";
import { CLIENT_KEY, CLIENTS, copyInstructions, creationStep, INITIAL_CREATION, instructionsFor, lastUseText, LEVEL_KEY, LEVEL_NOTE_KEY, LEVELS, listState, type Client, type Creation, type ListState } from "./grants";

const MODE_KEY = { cloud_allowed: "settings.privacy.mode_cloud", cloud_redacted: "settings.privacy.mode_redacted", local_only: "settings.privacy.mode_local" } as const satisfies Record<PrivacyMode, string>;

const SEP = " · ";
const ADD_GRANT_ID = "external-add-grant";
const LEVEL_ID_PREFIX = "external-level-";
const REVOKE_ID_PREFIX = "external-revoke-";
const levelId = (id: ExternalGrant["id"]) => `${LEVEL_ID_PREFIX}${id}`;
const revokeId = (id: ExternalGrant["id"]) => `${REVOKE_ID_PREFIX}${id}`;

type GrantRowState =
  | { phase: "ACTIVE"; error?: MsgKey; refreshRev?: number }
  | { phase: "CHANGING_LEVEL" | "CONFIRMING_REVOKE" | "REVOKING" | "REMOVED" };

interface GrantManagement {
  rows: Readonly<Record<string, GrantRowState>>;
  changeLevel: (grant: ExternalGrant, level: ExternalGrantLevel) => void;
  revoke: (grant: ExternalGrant) => void;
  retryRefresh: (grant: ExternalGrant, revision: number) => void;
}

export interface ExternalAgentsViewProps {
  state: ListState;
  mode: PrivacyMode;
  prefs: UiPrefs | undefined;
  onAdd: () => void;
  onRetry: () => void;
  onPrivacy: () => void;
  management: GrantManagement;
  /** The window's ST-R3 banner slot, above the pane title; without it the banner sits in the pane. */
  bannerSlot?: Element | null;
}

// @cpt-algo:cpt-noter-algo-ui-external-agents-load-pane:p7
/** The pane's markup for a list state; data and commands stay with `ExternalAgentsPane`. */
export function ExternalAgentsView({ state, mode, prefs, onAdd, onRetry, onPrivacy, management, bannerSlot }: ExternalAgentsViewProps) {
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
  const rows = state.phase === "READY" ? state.grants.map((g) => <GrantRow key={g.id} grant={g} modeText={modeText} prefs={prefs} management={management} />) : null;
  // @cpt-end:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-for-each-grant
  return (
    <>
      {empty ? (
        // @cpt-begin:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-return-empty
        <EmptyState variant="first-use" icon="terminal" title={t("external.empty")} body={t("external.empty_body")} actionId={ADD_GRANT_ID} actionLabel={t("external.add")} onAction={onAdd} linkLabel={t("external.privacy_link")} onLink={onPrivacy} />
        // @cpt-end:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-return-empty
      ) : (
        // @cpt-begin:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-return-rows
        <>
          <Group title={t("external.title")}>
            {rows}
          </Group>
          <div className="ee-actions"><PushButton id={ADD_GRANT_ID} label={t("external.add")} onAction={onAdd} /></div>
          <div>{link}</div>
        </>
        // @cpt-end:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-return-rows
      )}
      <div className="np-dim">{t("external.audit_line")}</div>
    </>
  );
}

// @cpt-state:cpt-noter-state-ui-external-agents-grant-row:p7
function GrantRow({ grant, modeText, prefs, management }: { grant: ExternalGrant; modeText: string; prefs: UiPrefs | undefined; management: GrantManagement }) {
  const state = management.rows[grant.id] ?? { phase: "ACTIVE" };
  const error = state.phase === "ACTIVE" ? state.error : undefined;
  const refreshRev = state.phase === "ACTIVE" ? state.refreshRev : undefined;
  const busy = state.phase !== "ACTIVE";
  // @cpt-begin:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-show-grant
  // @cpt-begin:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-show-never-used
  const note = <>{[modeText, t("external.sensitive_blocked"), lastUseText(grant, prefs)].map((x, i, all) => <span key={i} className="ee-nb">{x}{i < all.length - 1 && SEP}</span>)}</>;
  // @cpt-end:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-show-never-used
  return (
    <Row label={grant.client_label} note={note} error={error && t(error)}>
      <div className="ee-row-controls" aria-busy={busy || undefined}>
        {/* @cpt-begin:cpt-noter-flow-ui-external-agents-change-level:p7:inst-await-level */}
        <PopupButton id={levelId(grant.id)} label={t("external.level_for", { name: grant.client_label })}
          options={LEVELS.map((value) => ({ value, label: t(LEVEL_KEY[value]) }))}
          value={grant.access_level} disabled={busy || refreshRev !== undefined}
          onAction={(value) => management.changeLevel(grant, value as ExternalGrantLevel)} />
        {/* @cpt-end:cpt-noter-flow-ui-external-agents-change-level:p7:inst-await-level */}
        <PushButton id={revokeId(grant.id)} label={t("external.revoke")} variant="quiet" disabled={busy}
          onAction={() => management.revoke(grant)} />
        {(state.phase === "CHANGING_LEVEL" || state.phase === "REVOKING") && <span className="np-spin" aria-hidden="true" />}
        {refreshRev !== undefined && <PushButton label={t("action.try_again")} onAction={() => management.retryRefresh(grant, refreshRev)} />}
      </div>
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
  const [rows, setRows] = useState<Record<string, GrantRowState>>({});
  const [announcement, announce] = useState("");
  const focusTarget = useRef<string | { preceding: ReadonlySet<ExternalGrant["id"]> } | null>(null);
  const pending = useRef(new Set<ExternalGrant["id"]>());
  const reading = useRef(false);
  const refreshAfterRead = useRef(false);
  useEffect(() => {
    const request = focusTarget.current;
    if (!request) return;
    focusTarget.current = null;

    let target: HTMLElement | null | undefined;
    if (typeof request === "string") {
      target = document.getElementById(request);
    } else if (state.phase === "READY") {
      target = state.grants
        .filter((row) => !request.preceding.has(row.id))
        .map((row) => document.getElementById(revokeId(row.id)))
        .find((button) => button instanceof HTMLButtonElement && !button.disabled);
    }
    (target ?? document.getElementById(ADD_GRANT_ID))?.focus();
  }, [state, rows]);
  const [slot, setSlot] = useState<Element | null>(null);
  useEffect(() => {
    const found = globalThis.document?.querySelector('[data-region="ST-R3-slot"]');
    if (found) setSlot(found);
  }, []);
  const alive = useRef(true);
  // set again on mount: the development double mount runs the cleanup first
  useEffect(() => ((alive.current = true), () => void (alive.current = false)), []);

  // @cpt-begin:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-load-pane
  const load = useCallback(async (restoreFocus?: string) => {
    if (reading.current) return;
    reading.current = true;
    // @cpt-begin:cpt-noter-state-ui-external-agents-grant-list:p7:inst-retry-load
    // @cpt-begin:cpt-noter-state-ui-external-agents-grant-list:p7:inst-reload-grants
    setState({ phase: "LOADING" });
    // @cpt-end:cpt-noter-state-ui-external-agents-grant-list:p7:inst-reload-grants
    // @cpt-end:cpt-noter-state-ui-external-agents-grant-list:p7:inst-retry-load
    let read;
    do {
      refreshAfterRead.current = false;
      read = await loadGrants(bridge);
    } while (alive.current && refreshAfterRead.current);
    reading.current = false;
    if (alive.current) {
      if (restoreFocus && read && document.activeElement === document.body) focusTarget.current = restoreFocus;
      setState(listState(read));
      if (read) setRows({});
    }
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
  useEffect(() => {
    // The native alert also returns focus to the window. Keep pending controls mounted.
    const on = () => {
      if (!pending.current.size && creation.phase === "CLOSED") {
        if (reading.current) {
          refreshAfterRead.current = true;
          return;
        }
        const activeId = document.activeElement?.id;
        if (activeId === ADD_GRANT_ID || activeId?.startsWith(REVOKE_ID_PREFIX) || activeId?.startsWith(LEVEL_ID_PREFIX)) {
          // Restore the focused grant control after the refresh renders.
          void load(activeId);
        } else {
          void load();
        }
      }
    };
    globalThis.addEventListener?.("focus", on);
    return () => globalThis.removeEventListener?.("focus", on);
  }, [load, creation.phase]);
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
      // @cpt-begin:cpt-noter-state-ui-external-agents-grant-list:p7:inst-add-first-grant
      setState((list) => listState({ grants: [...(list.phase === "READY" ? list.grants : []), res.created.grant] }));
      // @cpt-end:cpt-noter-state-ui-external-agents-grant-list:p7:inst-add-first-grant
    } else dispatch({ t: "refused", error: res.error });
  };
  const setRow = (id: ExternalGrant["id"], next: GrantRowState) => {
    setRows((current) => ({ ...current, [id]: next }));
  };
  const start = (id: ExternalGrant["id"], phase: "CHANGING_LEVEL" | "CONFIRMING_REVOKE") => {
    if (pending.current.has(id)) return false;
    pending.current.add(id);
    setRow(id, { phase });
    announce("");
    return true;
  };
  const settle = (id: ExternalGrant["id"], next: GrantRowState) => {
    pending.current.delete(id);
    if (alive.current) setRow(id, next);
  };
  const updateGrant = (grant: ExternalGrant) => {
    setState((list) => list.phase === "READY"
      ? { ...list, grants: list.grants.map((row) => row.id === grant.id ? grant : row) }
      : list);
  };
  const refreshGrant = async (id: ExternalGrant["id"], revision: number) => {
    const read = await loadGrants(bridge);
    if (!alive.current) return;
    const grant = read?.grants.find((row) => row.id === id);
    if (grant && grant.rev >= revision) {
      updateGrant(grant);
      settle(id, { phase: "ACTIVE", error: "external.error.conflict" });
    } else {
      settle(id, {
        phase: "ACTIVE",
        error: read && !grant ? "external.error.missing" : "external.error.refresh",
        refreshRev: revision,
      });
    }
  };

  // @cpt-flow:cpt-noter-flow-ui-external-agents-change-level:p7
  const changeLevel = async (grant: ExternalGrant, level: ExternalGrantLevel) => {
    const { id } = grant;
    // @cpt-begin:cpt-noter-flow-ui-external-agents-change-level:p7:inst-select-level
    // @cpt-begin:cpt-noter-state-ui-external-agents-grant-row:p7:inst-start-level-change
    if (grant.access_level === level || !start(id, "CHANGING_LEVEL")) return;
    // @cpt-end:cpt-noter-state-ui-external-agents-grant-row:p7:inst-start-level-change
    // @cpt-end:cpt-noter-flow-ui-external-agents-change-level:p7:inst-select-level
    const result = await setGrantLevel(bridge, grant, level);
    if (!alive.current) return;
    // @cpt-begin:cpt-noter-state-ui-external-agents-grant-row:p7:inst-settle-level-change
    // @cpt-begin:cpt-noter-flow-ui-external-agents-change-level:p7:inst-if-level-refused
    if (result.status === "error") {
      // @cpt-begin:cpt-noter-flow-ui-external-agents-change-level:p7:inst-show-level-error
      const { code, detail } = result.error;
      if (code === "conflict" && detail?.type === "conflict") {
        await refreshGrant(id, detail.current_rev);
      } else {
        settle(id, { phase: "ACTIVE", error: grantError(code, "external.error.level") });
      }
      return;
      // @cpt-end:cpt-noter-flow-ui-external-agents-change-level:p7:inst-show-level-error
    }
    // @cpt-end:cpt-noter-flow-ui-external-agents-change-level:p7:inst-if-level-refused
    // @cpt-begin:cpt-noter-flow-ui-external-agents-change-level:p7:inst-return-level
    updateGrant(result.data);
    settle(id, { phase: "ACTIVE" });
    announce(t("external.level_changed", { name: result.data.client_label, level: t(LEVEL_KEY[result.data.access_level]) }));
    // @cpt-end:cpt-noter-flow-ui-external-agents-change-level:p7:inst-return-level
    // @cpt-end:cpt-noter-state-ui-external-agents-grant-row:p7:inst-settle-level-change
  };

  // @cpt-flow:cpt-noter-flow-ui-external-agents-revoke:p7
  const revoke = async (grant: ExternalGrant) => {
    const { id, client_label: name } = grant;
    // @cpt-begin:cpt-noter-flow-ui-external-agents-revoke:p7:inst-choose-revoke
    // @cpt-begin:cpt-noter-state-ui-external-agents-grant-row:p7:inst-open-revoke-alert
    if (!start(id, "CONFIRMING_REVOKE")) return;
    // @cpt-end:cpt-noter-state-ui-external-agents-grant-row:p7:inst-open-revoke-alert
    // @cpt-end:cpt-noter-flow-ui-external-agents-revoke:p7:inst-choose-revoke
    // @cpt-begin:cpt-noter-flow-ui-external-agents-revoke:p7:inst-confirm-revoke
    const confirmed = await askAlert({
      title: t("external.revoke.title", { name }),
      message: t("external.revoke.message"),
      cancel: t("external.cancel"),
      confirm: t("external.revoke.confirm"),
      destructive: true,
    });
    // @cpt-end:cpt-noter-flow-ui-external-agents-revoke:p7:inst-confirm-revoke
    if (!alive.current) return;
    const previous = rows[id];
    // @cpt-begin:cpt-noter-flow-ui-external-agents-revoke:p7:inst-if-revoke-cancelled
    if (!confirmed) {
      // @cpt-begin:cpt-noter-flow-ui-external-agents-revoke:p7:inst-restore-row-focus
      // @cpt-begin:cpt-noter-state-ui-external-agents-grant-row:p7:inst-cancel-revoke
      focusTarget.current = revokeId(id);
      settle(id, previous?.phase === "ACTIVE" ? previous : { phase: "ACTIVE" });
      return;
      // @cpt-end:cpt-noter-state-ui-external-agents-grant-row:p7:inst-cancel-revoke
      // @cpt-end:cpt-noter-flow-ui-external-agents-revoke:p7:inst-restore-row-focus
    }
    // @cpt-end:cpt-noter-flow-ui-external-agents-revoke:p7:inst-if-revoke-cancelled
    // @cpt-begin:cpt-noter-state-ui-external-agents-grant-row:p7:inst-submit-revoke
    setRow(id, { phase: "REVOKING" });
    // @cpt-end:cpt-noter-state-ui-external-agents-grant-row:p7:inst-submit-revoke
    const result = await revokeGrant(bridge, id);
    if (!alive.current) return;
    // @cpt-begin:cpt-noter-flow-ui-external-agents-revoke:p7:inst-if-revoke-refused
    if (result.status === "error") {
      // @cpt-begin:cpt-noter-flow-ui-external-agents-revoke:p7:inst-show-revoke-error
      // @cpt-begin:cpt-noter-state-ui-external-agents-grant-row:p7:inst-retain-grant
      focusTarget.current = revokeId(id);
      settle(id, {
        phase: "ACTIVE",
        error: grantError(result.error.code, "external.error.revoke"),
        refreshRev: previous?.phase === "ACTIVE" ? previous.refreshRev : undefined,
      });
      return;
      // @cpt-end:cpt-noter-state-ui-external-agents-grant-row:p7:inst-retain-grant
      // @cpt-end:cpt-noter-flow-ui-external-agents-revoke:p7:inst-show-revoke-error
    }
    // @cpt-end:cpt-noter-flow-ui-external-agents-revoke:p7:inst-if-revoke-refused
    // @cpt-begin:cpt-noter-flow-ui-external-agents-revoke:p7:inst-remove-row
    // @cpt-begin:cpt-noter-state-ui-external-agents-grant-list:p7:inst-revoke-last-grant
    setState((list) => list.phase === "READY" ? listState({ grants: list.grants.filter((row) => row.id !== id) }) : list);
    // @cpt-end:cpt-noter-state-ui-external-agents-grant-list:p7:inst-revoke-last-grant
    // @cpt-begin:cpt-noter-state-ui-external-agents-grant-row:p7:inst-complete-revoke
    settle(id, { phase: "REMOVED" });
    // @cpt-end:cpt-noter-state-ui-external-agents-grant-row:p7:inst-complete-revoke
    announce(t("external.revoked", { name }));
    // @cpt-end:cpt-noter-flow-ui-external-agents-revoke:p7:inst-remove-row
    // @cpt-begin:cpt-noter-flow-ui-external-agents-revoke:p7:inst-return-grants
    const grants = state.phase === "READY" ? state.grants : [];
    const throughRevoked = grants.slice(0, grants.findIndex((row) => row.id === id) + 1);
    // Keep the row's position, then choose from the buttons that actually render after removal.
    focusTarget.current = { preceding: new Set(throughRevoked.map((row) => row.id)) };
    // @cpt-end:cpt-noter-flow-ui-external-agents-revoke:p7:inst-return-grants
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
      <div className="np-sr" role="status">{announcement}</div>
      <ExternalAgentsView management={{
        rows, changeLevel, revoke,
        retryRefresh: (grant, revision) => {
          if (start(grant.id, "CHANGING_LEVEL")) void refreshGrant(grant.id, revision);
        },
      }} state={state} mode={settings.privacy.mode} prefs={prefs} onAdd={() => dispatch({ t: "open" })} onRetry={() => void load()} onPrivacy={privacy} bannerSlot={slot} />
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
