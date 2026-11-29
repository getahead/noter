// Transcript view (DESIGN › Transcript view; prototype src/js/20-b-components.js C.transcriptView): the virtualised log
// of a call in its live, tail and stored variants. It follows live speech while the user is at the end, detaches with
// Jump to Live when they scroll up, and draws only the rows in view. It owns no segments and never announces lines.
import { useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";

import type { SegmentView, SpeakerView, TextRange } from "../../core/bindings";
import { t } from "../../i18n/format";
import { useWindowShortcuts, type ShortcutTable } from "../../app/a11y/keys";
import { IconButton } from "../../ui/primitives/icon-button";
import { LevelMeter } from "../../ui/primitives/level-meter";
import { PushButton } from "../../ui/primitives/push-button";
import { SearchField } from "../../ui/primitives/search-field";
import { atEnd, holdFollow, LogScroller, newLines, onScroll, viewState, type Follow, type RowList } from "./follow";
import { findMatches, lineKey, meterLevel, tabStop, type Row, type Variant } from "./model";
import type { PlayControl } from "./play-control";
import { SegmentRow } from "./segment-row";
import "./transcript.css";

/** Estimated row heights until a row is measured (Call transcript 22 pt line, stored 19 pt, tail 17 pt, plus padding). */
const EST: Record<Variant, number> = { live: 32, stored: 29, tail: 19 };
const SKELETON_ROWS = 5;

export interface TranscriptViewProps {
  variant: Variant;
  rows: Row[];
  speakers: readonly SpeakerView[];
  /** Nothing loaded yet, and it has taken longer than 300 ms: skeleton rows. */
  loading?: boolean;
  loaded: boolean;
  /** A popover is anchored to a row (the live rename): the log stops following while it is open and resumes after. */
  holdFollow?: boolean;
  /** A live call before its first speech: the two meters and **Waiting for speech…**. */
  waiting?: boolean;
  levels?: { mic_db: number | null; sys_db: number | null } | null;
  /** The view body's inline banner when the stored transcript fails to load. */
  error?: ReactNode;
  /** The stored variant's header line about the audio. */
  header?: ReactNode;
  control?: (row: Row) => PlayControl | undefined;
  playingKey?: string | null;
  /** Evidence rows (3 s); the first takes focus. */
  highlight?: readonly string[];
  timeHelp?: string;
  /** A refused `audio_play`: its reason as the row's inline status. */
  refused?: { key: string; text: string } | null;
  onRefusedDone?: () => void;
  onPlay?: (seg: SegmentView) => void;
  onRename?: (speakerId: string, seg: SegmentView, anchor: HTMLElement) => void;
  onFixTerm?: (seg: SegmentView, range: TextRange, anchor: HTMLElement) => void;
  onSplitMenu?: (seg: SegmentView, range: TextRange, anchor: HTMLElement, at: number) => void;
  onReopenFixTerm?: (seg: SegmentView, range: TextRange, anchor: HTMLElement) => void;
}

const smooth = (): ScrollBehavior => (globalThis.matchMedia?.("(prefers-reduced-motion: reduce)").matches ? "instant" : "smooth");
const segments = (rows: readonly Row[]) => rows.reduce((n, r) => n + (r.kind === "segment" ? 1 : 0), 0);

export function moveLineFocus(e: Pick<KeyboardEvent, "key" | "metaKey" | "target" | "preventDefault">, rows: readonly Row[], keys: readonly string[], log: LogScroller, area: HTMLDivElement, setPos: (pos: { top: number; height: number }) => void): void {
  const key = lineKey(e);
  const lines = rows.filter((r) => r.kind === "segment");
  const from = lines.findIndex((r) => r.key === (e.target as HTMLElement).closest("[data-segment-id]")?.getAttribute("data-segment-id"));
  const to = key === "Home" ? 0 : key === "End" ? lines.length - 1 : key === "ArrowUp" ? Math.max(0, from - 1) : key === "ArrowDown" ? Math.min(lines.length - 1, from + 1) : -1;
  if (to >= 0 && lines[to]) {
    e.preventDefault();
    log.focusKey = lines[to]!.key;
    log.scrollToRow(area, keys, lines[to]!.key, "instant");
    setPos({ top: area.scrollTop, height: area.clientHeight });
  }
}

// @cpt-component:cpt-noter-component-ui-transcript-view:p1
// @cpt-dod:cpt-noter-dod-ui-live-transcript-view:p1
// @cpt-flow:cpt-noter-flow-ui-live-transcript-follow:p1
export function TranscriptView(p: TranscriptViewProps) {
  const { variant, rows } = p;
  const live = variant === "live";
  const scroller = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const log = useRef<LogScroller>(null as unknown as LogScroller);
  log.current ??= new LogScroller(EST[variant]);
  const [pos, setPos] = useState({ top: 0, height: 800 });
  const confirmed = segments(rows);
  const [follow, setFollow] = useState<Follow>({ following: live, base: confirmed });
  const held = holdFollow(follow, !!p.holdFollow, confirmed); // what the view shows; the real follow state resumes when the hold ends
  const [find, setFind] = useState<{ query: string; at: number } | null>(null);
  const [lastFocus, setLastFocus] = useState<string | null>(null);
  const findReturn = useRef<string | null>(null);
  // ⌘F's handler lives in a memoised shortcut table: it reads the focused line from here, not from its render's state
  const lastFocusRef = useRef<string | null>(null);
  const [status, setStatus] = useState<{ key: string; text: string } | null>(null);
  const keys = useMemo(() => rows.map((r) => r.key), [rows]);
  const matches = useMemo(() => (find ? findMatches(rows, find.query) : []), [rows, find]);
  const current = matches.length ? matches[(((find?.at ?? 0) % matches.length) + matches.length) % matches.length] : undefined;
  const state = viewState({ error: !!p.error, loaded: p.loaded, waiting: !!p.waiting, follow: held, find: !!find });
  const el = () => scroller.current;

  // @cpt-begin:cpt-noter-flow-ui-live-transcript-replay-line:p1:inst-jump
  const jump = () => {
    // @cpt-begin:cpt-noter-flow-ui-live-transcript-replay-line:p1:inst-return-replay
    setFollow({ following: true, base: confirmed });
    // @cpt-end:cpt-noter-flow-ui-live-transcript-replay-line:p1:inst-return-replay
    log.current.arrived();
    if (el()) log.current.toEnd(el()!, smooth());
  };
  // @cpt-end:cpt-noter-flow-ui-live-transcript-replay-line:p1:inst-jump
  const moveMatch = (by: number) => setFind((f) => f && { ...f, at: f.at + by });
  const openFind = () => setFind((f) => {
    if (!f) findReturn.current = lastFocusRef.current ?? rows.find((r) => r.kind === "segment")?.key ?? null;
    return f ?? { query: "", at: 0 };
  });
  const closeFind = () => {
    setFind(null);
    const key = findReturn.current;
    if (key && el()) {
      log.current.focusKey = key;
      log.current.scrollToRow(el()!, keys, key, "instant");
      setPos({ top: el()!.scrollTop, height: el()!.clientHeight });
      requestAnimationFrame(() => Array.from(list.current?.querySelectorAll<HTMLElement>("[data-segment-id]") ?? []).find((row) => row.dataset.segmentId === key)?.focus({ preventScroll: true }));
    }
  };
  useWindowShortcuts(useMemo((): ShortcutTable => (live ? { "Meta+KeyJ": jump } : variant === "stored" && p.loaded ? { "Meta+KeyF": openFind } : {}), [live, variant, p.loaded, confirmed]), variant === "stored"); // stored: ⌘F is the find bar here, not the shell's search

  // After every render: measure the drawn rows, keep the rows in view where they were, and keep the end in view while following.
  useLayoutEffect(() => {
    const area = el();
    if (!area || !list.current) return;
    const changed = log.current.afterRender(area, list.current as unknown as RowList, keys, held.following && live, smooth());
    if (changed || area.clientHeight !== pos.height) setPos({ top: area.scrollTop, height: area.clientHeight });
  });

  // @cpt-begin:cpt-noter-flow-ui-live-transcript-stored:p1:inst-span
  const first = p.highlight?.[0];
  useLayoutEffect(() => {
    if (!first) return;
    log.current.focusKey = first;
    if (el()) log.current.scrollToRow(el()!, keys, first, smooth());
  }, [first]);
  // @cpt-end:cpt-noter-flow-ui-live-transcript-stored:p1:inst-span
  useLayoutEffect(() => void (current && el() && log.current.scrollToRow(el()!, keys, current, "instant")), [current]);

  if (state === "WAITING_FOR_SPEECH") {
    // @cpt-begin:cpt-noter-flow-ui-live-transcript-follow:p1:inst-waiting
    return (
      <div data-component="cpt-noter-component-ui-transcript-view" data-variant={variant} data-state="waiting-for-speech" className={`cw-tv cw-tv--${variant}`}>
        <div className="cw-tv__waiting">
          <div className="cw-meters">
            <span>{t("transcript.meter.you")}</span>
            <LevelMeter level={meterLevel(p.levels?.mic_db)} label={t("transcript.meter.mic")} />
            <span>{t("transcript.meter.others")}</span>
            <LevelMeter level={meterLevel(p.levels?.sys_db)} label={t("transcript.meter.sys")} />
          </div>
          <div className="np-muted">{t("transcript.waiting")}</div>
        </div>
      </div>
    );
    // @cpt-end:cpt-noter-flow-ui-live-transcript-follow:p1:inst-waiting
  }

  const win = variant === "tail" ? { start: 0, end: rows.length, before: 0, after: 0 } : log.current.window(keys, pos.top, pos.height);
  const pinnedIndex = lastFocus ? keys.indexOf(lastFocus) : -1;
  const shown = rows.slice(win.start, win.end);
  const pinned = pinnedIndex >= 0 && (pinnedIndex < win.start || pinnedIndex >= win.end) && rows[pinnedIndex]?.kind === "segment" ? rows[pinnedIndex] : null;
  const pinnedTop = pinned ? log.current.sizes(keys.slice(0, pinnedIndex)).reduce((n, h) => n + h, 0) : 0;
  const stopKey = pinned ? pinned.key : tabStop(shown, lastFocus);
  const count = newLines(held, confirmed);
  // @cpt-begin:cpt-noter-flow-ui-live-transcript-replay-line:p1:inst-user-scroll
  // @cpt-begin:cpt-noter-flow-ui-live-transcript-follow:p1:inst-follow
  const scroll = () => {
    const area = el()!;
    const at = { scrollTop: area.scrollTop, clientHeight: area.clientHeight, scrollHeight: area.scrollHeight };
    const previousTop = log.current.prevTop;
    log.current.prevTop = at.scrollTop;
    if (atEnd(at, 0) || at.scrollTop < previousTop) log.current.arrived(); // there, or the user took over
    const estimate = log.current.est;
    // Native notifications can share a render; compose from the latest queued follow state.
    setFollow((current) => onScroll(current, at, previousTop, estimate, confirmed));
    setPos({ top: at.scrollTop, height: at.clientHeight });
  };
  // @cpt-end:cpt-noter-flow-ui-live-transcript-follow:p1:inst-follow
  // @cpt-end:cpt-noter-flow-ui-live-transcript-replay-line:p1:inst-user-scroll
  const onFindKey = (e: KeyboardEvent) => {
    // @cpt-begin:cpt-noter-flow-ui-live-transcript-stored:p1:inst-find
    if (e.key === "Enter") moveMatch(e.shiftKey ? -1 : 1);
    // @cpt-end:cpt-noter-flow-ui-live-transcript-stored:p1:inst-find
    else if (e.key === "Escape") closeFind();
  };
  // @cpt-begin:cpt-noter-flow-ui-live-transcript-follow:p1:inst-return-follow
  return (
    <div
      data-component="cpt-noter-component-ui-transcript-view"
      data-variant={variant}
      data-state={state === "DETACHED" ? "detached" : state === "FIND_ACTIVE" ? "find-active" : variant === "stored" ? "default" : "following"}
      className={`cw-tv cw-tv--${variant === "stored" ? "post-call" : variant}`}
      role="log"
      aria-live="off"
      aria-label={t("transcript.label")}
    >
      {/* @cpt-begin:cpt-noter-flow-ui-live-transcript-stored:p1:inst-user-find */}
      {find && (
        <div className="cw-tv__find" onKeyDown={onFindKey}>
          <AutoFocus>
            <SearchField placeholder={t("transcript.find")} value={find.query} onChange={(query) => setFind({ query, at: 0 })} />
          </AutoFocus>
          <span className="np-dim np-tnum">{find.query.trim() ? t("transcript.find.count", { matches: matches.length, count: confirmed }) : ""}</span>
          <IconButton icon="chevronUp" label={t("transcript.find.previous")} size="inline" onAction={() => moveMatch(-1)} />
          <IconButton icon="chevronDown" label={t("transcript.find.next")} size="inline" onAction={() => moveMatch(1)} />
          <span className="np-tb__spacer" />
          <IconButton icon="x" label={t("transcript.find.close")} size="inline" onAction={closeFind} />
        </div>
      )}
      {/* @cpt-end:cpt-noter-flow-ui-live-transcript-stored:p1:inst-user-find */}
      {p.header && <div className="cw-tv__header np-dim">{p.header}</div>}
      {p.error}
      {p.loading && !p.loaded && (
        <div className="pc-skel" aria-hidden="true">
          {Array.from({ length: SKELETON_ROWS }, (_, i) => (
            <div key={i} className="pc-skel__line" />
          ))}
        </div>
      )}
      <div className="cw-tv__scroll" ref={scroller} onScroll={scroll}
        onKeyDown={(e) => moveLineFocus(e, rows, keys, log.current, el()!, setPos)}
        onFocus={(e) => { const key = (e.target as HTMLElement).closest("[data-segment-id]")?.getAttribute("data-segment-id"); if (key) { lastFocusRef.current = key; setLastFocus(key); } }}>
        <div
          ref={list}
          className="cw-tv__rows"
          style={{ paddingTop: win.before, paddingBottom: win.after }}
        >
          {shown.map((row) => (
            <SegmentRow
              key={row.key}
              row={row}
              variant={variant}
              speakers={p.speakers}
              control={p.control?.(row)}
              playing={p.playingKey === row.key}
              highlighted={p.highlight?.includes(row.key)}
              find={find?.query}
              current={current === row.key}
              stop={row.key === stopKey}
              status={(status?.key === row.key ? status.text : undefined) ?? (p.refused?.key === row.key ? p.refused.text : undefined)}
              timeHelp={p.timeHelp}
              onPlay={p.onPlay}
              onRename={p.onRename}
              onFixTerm={p.onFixTerm}
              onSplitMenu={p.onSplitMenu}
              onReopenFixTerm={p.onReopenFixTerm}
              onReason={(key, text) => setStatus({ key, text })}
              onStatusDone={() => (setStatus(null), p.onRefusedDone?.())}
            />
          ))}
        </div>
        {pinned?.kind === "segment" && (
          <div className="cw-tv__pinned" style={{ top: pinnedTop }}>
            <SegmentRow row={pinned} variant={variant} speakers={p.speakers} control={p.control?.(pinned)} playing={p.playingKey === pinned.key} highlighted={p.highlight?.includes(pinned.key)} find={find?.query} current={current === pinned.key} stop timeHelp={p.timeHelp} onPlay={p.onPlay} onRename={p.onRename} onFixTerm={p.onFixTerm} onSplitMenu={p.onSplitMenu} onReopenFixTerm={p.onReopenFixTerm} />
          </div>
        )}
      </div>
      {/* @cpt-begin:cpt-noter-flow-ui-live-transcript-replay-line:p1:inst-detach */}
      {live && count > 0 && (
        <div className="cw-tv__jump">
          <PushButton label={t("transcript.jump", { count })} size="small" icon="chevronDown" cls="cw-jump" onAction={jump} />
        </div>
      )}
      {/* @cpt-end:cpt-noter-flow-ui-live-transcript-replay-line:p1:inst-detach */}
    </div>
  );
  // @cpt-end:cpt-noter-flow-ui-live-transcript-follow:p1:inst-return-follow
}

/** Focuses its input when it mounts (the find bar opened with ⌘F). */
function AutoFocus({ children }: { children: ReactNode }) {
  const ref = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => ref.current?.querySelector("input")?.focus(), []);
  return (
    <span ref={ref} className="cw-tv__findfield">
      {children}
    </span>
  );
}
