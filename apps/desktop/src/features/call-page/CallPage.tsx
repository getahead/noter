// The call page's body (PC-R5 and the page states): reads the call and the call types once, tells the core which
// call this window shows, and draws the PC-R5 header with the live-transcript feature's stored transcript under it.
// The toolbar, banner and Call info read the same call from the window store.
import { useEffect, useRef } from "react";

import type { Bridge } from "../../app/bridge/bridge";
import { useAfter } from "../../app/use-after";
import type { CallPageTab, TimeSpan } from "../../core/bindings";
import { useWindow } from "../../app/use-window";
import { t } from "../../i18n/format";
import { EmptyState } from "../../ui/feedback/empty-state";
import { InlineBanner } from "../../ui/feedback/inline-banner";
import { audioLine, StoredTranscript } from "../transcript/hosts";
import { LanguageTag } from "../transcript/labels";
import { deleteCall, openCallPage, pageKey, readCall, readKey, reportView } from "./actions";
import { holdDeleteError, useDeleteError, useExtras } from "./cache";
import { loadOutputs } from "./outputs-actions";
import { callViews, pageState } from "./logic";
import { useViews, views } from "./views";
import "./call-page.css";
import "./outputs.css";

// @cpt-component:cpt-noter-component-screen-call-page:p1
// @cpt-dod:cpt-noter-dod-ui-call-page-frame-frame:p2
export function CallPage({ bridge, callId, span, tab = "transcript" }: { bridge: Bridge; callId: string; span?: TimeSpan | null; tab?: CallPageTab }) {
  // @cpt-begin:cpt-noter-state-ui-call-page-frame-page:p1:inst-ready-ready
  // entity:changed replaces the stored call (title, type, sensitivity, audio): the page draws again from it
  const call = useWindow(bridge, (s) => s.entities.call[callId]);
  const offered = useViews(bridge);
  // @cpt-end:cpt-noter-state-ui-call-page-frame-page:p1:inst-ready-ready
  const read = useWindow(bridge, (s) => s.commands[readKey(callId)]);
  const prefs = useWindow(bridge, (s) => s.app?.prefs);
  const extras = useExtras(callId);
  const deleteError = useDeleteError(callId);
  const people = useWindow(bridge, (s) => s.identity.people);
  const asked = useRef<{ callId: string; people: number } | null>(null);

  // @cpt-begin:cpt-noter-flow-ui-call-page-frame-open:p1:inst-open-route
  // once per call and instance: a development remount must not ask the core twice
  useEffect(() => {
    if (asked.current?.callId !== callId) void openCallPage(bridge, callId);
    else if (asked.current.people !== people) void readCall(bridge, callId);
    asked.current = { callId, people };
  }, [bridge, callId, people]);
  // @cpt-end:cpt-noter-flow-ui-call-page-frame-open:p1:inst-open-route
  // the core sends no notification for the call this window shows; null once the page closes
  useEffect(() => {
    void reportView(bridge, callId);
    return () => void reportView(bridge, null);
  }, [bridge, callId]);
  useEffect(() => {
    const on = (e: KeyboardEvent) => pageKey(bridge, callId, e);
    globalThis.addEventListener?.("keydown", on);
    // a refusal belongs to this visit: the page opened again later shows no old error
    return () => (globalThis.removeEventListener?.("keydown", on), holdDeleteError(callId, null));
  }, [bridge, callId]);

  // @cpt-begin:cpt-noter-flow-ui-call-page-outputs-regenerate:p1:inst-power-refresh
  // The inspector is available on every tab. Read once on opening a past call and again on a job transition.
  const jobChange = useWindow(bridge, (s) => s.outputJobChanges[callId]);
  const showOutputs = !!call && (tab === "summary" || (call.status !== "recording" && call.status !== "paused"));
  const requested = useRef<{ callId: string; jobChange: typeof jobChange } | null>(null);
  useEffect(() => {
    if (!showOutputs) return;
    if (requested.current?.callId === callId && requested.current.jobChange === jobChange) return;
    requested.current = { callId, jobChange };
    void loadOutputs(bridge, callId);
  }, [bridge, callId, jobChange, showOutputs]);
  // @cpt-end:cpt-noter-flow-ui-call-page-outputs-regenerate:p1:inst-power-refresh

  const state = pageState(read, call !== undefined);
  const skeleton = useAfter(300, state === "LOADING");
  const tryAgain = () => void readCall(bridge, callId);

  // @cpt-begin:cpt-noter-flow-ui-call-page-frame-open:p1:inst-if-gone
  // @cpt-begin:cpt-noter-flow-ui-call-page-frame-open:p1:inst-return-gone
  // @cpt-begin:cpt-noter-flow-ui-call-page-outputs-notification:p1:inst-return
  if (state === "NOT_FOUND") return <EmptyState variant="large" heading icon="inbox" title={t("callpage.gone_title")} body={t("callpage.gone_body")} />;
  // @cpt-end:cpt-noter-flow-ui-call-page-outputs-notification:p1:inst-return
  // @cpt-end:cpt-noter-flow-ui-call-page-frame-open:p1:inst-return-gone
  // @cpt-end:cpt-noter-flow-ui-call-page-frame-open:p1:inst-if-gone
  if (state === "ERROR") return <InlineBanner banner={{ id: "call-error", severity: "error", text: t("callpage.error"), actions: [{ label: t("action.try_again"), onAction: tryAgain }] }} />;
  // @cpt-begin:cpt-noter-state-ui-call-page-frame-page:p1:inst-loading-ready
  if (state === "LOADING") return skeleton ? <Skeleton /> : null;
  // @cpt-end:cpt-noter-state-ui-call-page-frame-page:p1:inst-loading-ready

  const view = callViews(offered, tab).view;
  if (view !== "transcript" && call) return <div className={`pc pc--${view}`} data-state="ready">{views[view]!({ bridge, callId, callTitle: call.title })}</div>;

  // the page already read the call: the transcript asks the core for nothing more
  const detail = call ? { call, audio_not_stored: extras?.audio_not_stored ?? false } : null;
  const meta = audioLine(detail, prefs);
  // @cpt-begin:cpt-noter-flow-ui-call-page-frame-open:p1:inst-return-open
  return (
    <div className="pc pc--transcript" data-state="ready">
      {/* @cpt-begin:cpt-noter-flow-ui-dialogs-host-delete-call:p1:inst-return-delete-error */}
      {deleteError && (
        <InlineBanner
          banner={{
            id: "call-delete-error",
            severity: "error",
            text: deleteError.code === "already_recording" ? t("dialogs.delete_calls.recording") : t("callpage.delete_error"),
            actions: deleteError.retryable ? [{ label: t("action.try_again"), onAction: () => void deleteCall(bridge, callId) }] : [],
            dismissible: true,
          }}
          onDismiss={() => holdDeleteError(callId, null)}
        />
      )}
      {/* @cpt-end:cpt-noter-flow-ui-dialogs-host-delete-call:p1:inst-return-delete-error */}
      <section className="pc-tr" data-region="PC-R5" aria-label={t("callpage.transcript")}>
        <div className="pc-tr__head">
          <span className="t-headline">{t("callpage.transcript")}</span>
          {call?.languages.map((l) => <LanguageTag key={typeof l === "string" ? l : l.code} lang={l} variant="call" />)}
          {meta && <span className="np-dim">{meta}</span>}
        </div>
        {/* @cpt-begin:cpt-noter-flow-ui-call-page-frame-open:p1:inst-transcript */}
        {/* the header above carries the audio line, so the view draws none */}
        <StoredTranscript bridge={bridge} callId={callId} detail={detail} span={span} header={null} />
        {/* @cpt-end:cpt-noter-flow-ui-call-page-frame-open:p1:inst-transcript */}
      </section>
    </div>
  );
  // @cpt-end:cpt-noter-flow-ui-call-page-frame-open:p1:inst-return-open
}

/** Skeleton rows while the call is read. */
function Skeleton() {
  return (
    <div className="pc-skel" role="status" aria-label={t("callpage.loading")}>
      {[0, 1, 2, 3, 4].map((i) => (
        <div key={i} className="pc-skel__line" style={{ width: "94%" }} />
      ))}
    </div>
  );
}
