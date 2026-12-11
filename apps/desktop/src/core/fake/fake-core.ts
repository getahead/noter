// Fake core: an in-memory implementation of the contract, so the UI can be
// built and tested before the Rust core exists (UI-first, DESIGN-core 4.1).
//
// It is a `Transport`, so the UI code is identical against the fake and the real core:
//   const core = createCore(new FakeCore({ window: "main" }));
//
// What it guarantees, because the contract tests depend on it:
// * window scoping: a command the window may not call rejects with `window_not_allowed`;
// * snapshot, then stream: Channel messages carry `seq` = last_seq + 1, + 2, …; like the real
//   core, the first message of a live transcript can arrive before the snapshot resolves
//   (the generated client buffers it, R23);
// * every rejection is a `CoreError` with a code from `ERROR_CODES`, `retryable` as the core sets it;
// * whole-state events carry a `version` that only grows;
// * every command has a handler; `not_implemented` is only what a story asks for with `failNext`.
//
// Scenario controls for stories and tests: `failNext`, `latency`, `emit`, `publish`, `push`,
// `setWorld`, `world`.

import {
  COMMANDS,
  type AccountProvider,
  DEFAULT_RETRYABLE,
  isCoreError,
  type CallWindowState,
  type CardView,
  type ChannelCommand,
  type ChannelMessages,
  type CommandArgs,
  type CommandName,
  type CommandResults,
  type CoreError,
  type ErrorCode,
  type ErrorDetail,
  type EventName,
  type EventPayloads,
  type ExternalGrant,
  type FakeWorld,
  type HandoffView,
  type KeyOutcome,
  type PlaybackState,
  type RuntimeChoice,
  type StreamEndReason,
  type Transport,
  type WindowLabel,
} from "../bindings";
import { createDefaultHandlers } from "./handlers";
import worldJson from "../../../../../contracts/fixtures/world.json";

export type World = FakeWorld;

/** Events whose payload is a whole state with a `version`. */
export const STATE_EVENTS = [
  "capture:state", "capture:detected", "copilot:status", "degraded:changed", "banners:changed", "proposals:counts",
  "setup:changed", "env:changed", "settings:changed", "privacy:changed", "accounts:changed", "hotkeys:changed",
  "playback:state", "window:call", "app:presenting",
] as const;
export type StateEvent = (typeof STATE_EVENTS)[number];

export interface HandlerCtx<K extends CommandName> {
  window: WindowLabel;
  world: World;
  fake: FakeCore;
  /** Send on this command's Channel (subscribing commands only). Prefer `fake.openChannel`. */
  send: K extends ChannelCommand ? (message: ChannelMessages[K]) => void : undefined;
  emit: <E extends EventName>(event: E, payload: EventPayloads[E]) => void;
  /** Stamp the next `version` on a whole-state slice of the world and emit it. */
  publish: (event: StateEvent) => void;
}

export type Handler<K extends CommandName> = (
  args: CommandArgs[K],
  ctx: HandlerCtx<K>,
) => CommandResults[K] | Promise<CommandResults[K]>;

export type Handlers = { [K in CommandName]?: Handler<K> };

/** A `CoreError` as the core builds it: `retryable` defaults to the generated `DEFAULT_RETRYABLE`. */
export function coreError(
  code: ErrorCode,
  message: string = code,
  detail: ErrorDetail | null = null,
  retryable: boolean = DEFAULT_RETRYABLE.includes(code),
): CoreError {
  return { code, message, retryable, detail };
}

export interface FakeCoreOptions {
  window: WindowLabel;
  /** Start from a modified copy of the fixture world. */
  world?: World;
  handlers?: Handlers;
  /** Artificial latency per command, in ms (default 0). */
  latency?: number;
}

type Listener = (payload: unknown) => void;

export interface HandlerState {
  counter: number;
  externalGrants: Map<string, ExternalGrant>;
  lastCardAction: { card_id: string; state: CardView["state"]; number: number | null; item_id: string | null; at: number } | null;
  handoffEdits: Map<string, string>;
  handoffRevs: Map<string, number>;
  handoffTargets: Map<string, HandoffView["target"]>;
  handoffGenerating: Map<string, FakeCore>;
  /** Each agent's skill versions, oldest first; absent until first read (then the built-in text). */
  skills: Map<string, { rev: number; kind: "built_in" | "user_edit" | "imported"; body: string; created_at: number }[]>;
  /** Agents whose skill file is missing on disk (scenarios add ids; a reset or import removes them). */
  missingSkills: Set<string>;
  shareWarningSeen: boolean;
  /** The account runtime new agents take (`account_bind_agents` with `default_for_new_agents`). */
  newAgentRuntime: RuntimeChoice | null;
  /** Providers whose personal-use confirmation is recorded; the core keeps it on its one connection until sign-out. */
  personalUse: Set<AccountProvider>;
}

function createHandlerState(): HandlerState {
  return { counter: 0, externalGrants: new Map(), lastCardAction: null, handoffEdits: new Map(), handoffRevs: new Map([["itm_replay", 1]]), handoffTargets: new Map(), handoffGenerating: new Map(), skills: new Map(), missingSkills: new Set(), shareWarningSeen: false, newAgentRuntime: null, personalUse: new Set() };
}

interface OpenChannel {
  cmd: ChannelCommand;
  send: (message: unknown) => void;
  seq: number;
  scope?: string;
}

const coresByWorld = new WeakMap<World, Set<FakeCore>>();

function registerCore(core: FakeCore, world: World): void {
  let cores = coresByWorld.get(world);
  if (!cores) coresByWorld.set(world, (cores = new Set()));
  cores.add(core);
}

type Versioned = { version: number };

/** A message of any Channel, without its `seq` (the fake stamps it). */
export type ChannelBody = { [K in ChannelCommand]: Omit<ChannelMessages[K], "seq"> }[ChannelCommand] & { seq?: number };

// @cpt-interface:cpt-noter-interface-ui-core-ipc:p1
export class FakeCore implements Transport {
  readonly window: WindowLabel;
  world: World;
  latency: number;
  /** Replay state (`playback:state`); the core keeps it, not the world. */
  playback: PlaybackState;
  /** The call window (`window:call`). */
  callWindow: CallWindowState;
  handlerState: HandlerState;
  private handlers: Handlers;
  private failures = new Map<CommandName, CoreError[]>();
  private timers = new Set<ReturnType<typeof setTimeout>>();
  private channels = new Map<string, OpenChannel>();
  private listeners = new Map<EventName, Set<Listener>>();

  constructor(opts: FakeCoreOptions) {
    this.window = opts.window;
    this.world = opts.world ?? structuredClone(worldJson as unknown as World);
    this.handlerState = [...(coresByWorld.get(this.world) ?? [])][0]?.handlerState ?? createHandlerState();
    registerCore(this, this.world);
    this.latency = opts.latency ?? 0;
    this.handlers = { ...createDefaultHandlers(this), ...opts.handlers };
    const cap = this.world.app.capture;
    this.playback = { version: 1, playing: false, call_id: null, position_ms: 0, to_ms: null, route: cap.output_route, stopped_reason: null };
    this.callWindow = { version: 1, visible: cap.phase === "recording", key: false, layout: "dedicated", collapsed: false, display_id: this.world.settings.call_screen.display_id ?? null, chosen_display_missing: false, show_share_warning: false, show_latency: this.world.settings.call_screen.show_latency, text_size_pct: this.world.settings.call_screen.text_size_pct };
  }

  /** The next self-test Channel stays open for manually injected scenario events. */
  holdSelfTest = false;

  /** The next `models_download` start/resume ends in `checksum_failed` once, like `harness.corrupt_next_download` on the real core. */
  corruptDownload = false;
  corruptNextDownload(): this {
    this.corruptDownload = true;
    return this;
  }

  /**
   * The next `models_download` start/resume stops at this percent until `releaseDownload()`,
   * like `harness.hold_next_download` and `harness.release_download` on the real core.
   */
  holdDownloadAt: number | null = null;
  /** Finishes the held download; set by the handler while one is held. */
  heldDownload: (() => void) | null = null;
  holdNextDownload(atPercent: number): this {
    this.holdDownloadAt = atPercent;
    return this;
  }
  releaseDownload(): void {
    this.heldDownload?.();
    this.heldDownload = null;
  }

  /** The next call of `cmd` rejects with this error (stories: "Key rejected", "Search failed", …). */
  failNext(cmd: CommandName, code: ErrorCode, detail: ErrorDetail | null = null): this {
    const list = this.failures.get(cmd) ?? [];
    list.push(coreError(code, `fake: forced ${code}`, detail));
    this.failures.set(cmd, list);
    return this;
  }

  /** Emit an event to every listener (all fake windows). */
  emit<E extends EventName>(event: E, payload: EventPayloads[E]): void {
    for (const core of coresByWorld.get(this.world) ?? [this])
      core.listeners.get(event)?.forEach((h) => h(structuredClone(payload)));
  }

  /** The world slice (or core state) a whole-state event carries. */
  slice(event: StateEvent): Versioned {
    const w = this.world;
    switch (event) {
      case "capture:state":
        return w.app.capture;
      case "capture:detected":
        return w.app.detection;
      case "copilot:status":
        return w.copilot;
      case "degraded:changed":
        return w.app.degraded;
      case "banners:changed":
        return w.app.banners;
      case "proposals:counts":
        return w.app.proposals;
      case "setup:changed":
        return w.app.setup;
      case "env:changed":
        return w.app.environment;
      case "settings:changed":
        return w.settings;
      case "privacy:changed":
        return w.app.privacy;
      case "accounts:changed":
        return w.app.accounts;
      case "hotkeys:changed":
        return w.hotkeys;
      case "playback:state":
        return this.playback;
      case "window:call":
        return this.callWindow;
      case "app:presenting":
        return w.app.presenting;
    }
  }

  /** Stamp the next version on a whole-state slice and emit it (R25: versions only grow). */
  publish(event: StateEvent): void {
    const s = this.slice(event);
    s.version += 1;
    if (event === "copilot:status") this.world.app.copilot = this.world.copilot;
    this.emit(event, s as never);
  }

  /**
   * Change the world the way the core would, and emit an event (with a new version) for every
   * whole-state slice that changed. Pass a mutator or a whole new world.
   */
  setWorld(change: World | ((world: World) => void)): this {
    const events: readonly StateEvent[] = STATE_EVENTS;
    const strip = (v: Versioned) => JSON.stringify({ ...v, version: 0 });
    const before = new Map(events.map((e) => [e, strip(this.slice(e))]));
    const versions = new Map(events.map((e) => [e, this.slice(e).version]));
    if (typeof change === "function") change(this.world);
    else {
      coresByWorld.get(this.world)?.delete(this);
      this.world = structuredClone(change);
      this.handlerState = [...(coresByWorld.get(this.world) ?? [])][0]?.handlerState ?? createHandlerState();
      registerCore(this, this.world);
    }
    for (const e of events) {
      const s = this.slice(e);
      if (s.version < versions.get(e)!) s.version = versions.get(e)!;
      if (strip(s) !== before.get(e)) this.publish(e);
    }
    return this;
  }

  /** Register a Channel opened by a subscribing command; messages start after `fromSeq`. */
  openChannel(subscription: string, cmd: ChannelCommand, send: (message: unknown) => void, fromSeq = 0, scope?: string): void {
    this.channels.set(subscription, { cmd, send, seq: fromSeq, scope });
  }

  /**
   * End a Channel; later pushes to it are ignored. With a `reason`, its last message is
   * `ended { reason }`, as the core's stream hub sends it (levels have no event to end with).
   */
  closeChannel(subscription: string, reason?: StreamEndReason): boolean {
    if (reason && this.channels.get(subscription)?.cmd !== "levels_subscribe") {
      this.push(subscription, { event: { type: "ended", reason } } as ChannelBody);
    }
    return this.channels.delete(subscription);
  }

  closeChannels(cmd: ChannelCommand, scope: string, reason: StreamEndReason): void {
    for (const core of coresByWorld.get(this.world) ?? [this])
      for (const [id, channel] of core.channels)
        if (channel.cmd === cmd && channel.scope === scope) core.closeChannel(id, reason);
  }

  /** The newest open subscription of a command, if any. */
  latestSubscription(cmd: ChannelCommand): string | null {
    let last: string | null = null;
    this.channels.forEach((c, id) => {
      if (c.cmd === cmd) last = id;
    });
    return last;
  }

  /**
   * Push a message on an existing Channel. `target` is a subscription id, or a subscribing
   * command name for its newest subscription. The fake stamps the next `seq`; pass `seq` in
   * the body to send a specific one (to test gaps and duplicates). Returns the seq, or null
   * when there is no such open Channel.
   */
  push<K extends ChannelCommand>(target: K, body: Omit<ChannelMessages[K], "seq"> & { seq?: number }): number | null;
  push(target: string, body: ChannelBody): number | null;
  push(target: string, body: ChannelBody): number | null {
    const id = this.channels.has(target) ? target : this.latestSubscription(target as ChannelCommand);
    const ch = id ? this.channels.get(id) : undefined;
    if (!ch) return null;
    const seq = body.seq ?? ch.seq + 1;
    ch.seq = Math.max(ch.seq, seq);
    ch.send(structuredClone({ ...body, seq }));
    return seq;
  }

  /** Schedule work that `dispose()` cancels. */
  later(ms: number, fn: () => void): ReturnType<typeof setTimeout> {
    const t = setTimeout(() => {
      this.timers.delete(t);
      fn();
    }, ms);
    this.timers.add(t);
    return t;
  }

  cancelLater(timer: ReturnType<typeof setTimeout>): void {
    clearTimeout(timer);
    this.timers.delete(timer);
  }

  /** Push one event to every matching subscription, as the real stream hub does. */
  pushAll(target: ChannelCommand, body: ChannelBody, scope?: string): number {
    let delivered = 0;
    for (const core of coresByWorld.get(this.world) ?? [this])
      for (const [id, channel] of core.channels)
        if (channel.cmd === target && (scope === undefined || channel.scope === scope) && core.push(id, body) !== null) delivered++;
    return delivered;
  }

  dispose(): void {
    this.timers.forEach(clearTimeout);
    this.timers.clear();
    for (const [item, owner] of this.handlerState.handoffGenerating)
      if (owner === this) this.handlerState.handoffGenerating.delete(item);
    this.channels.clear();
    this.listeners.clear();
    coresByWorld.get(this.world)?.delete(this);
  }

  private handlerCtx(send?: (message: unknown) => void): HandlerCtx<CommandName> {
    return {
      window: this.window,
      world: this.world,
      fake: this,
      send,
      emit: (e: EventName, p: unknown) => this.emit(e, p as never),
      publish: (e: StateEvent) => this.publish(e),
    } as unknown as HandlerCtx<CommandName>;
  }

  /**
   * A native card key (1–3), for scenarios: as the core, it pins (or dismisses) the visible card
   * with that number and answers on the card stream with `key_feedback`; `no_card` when no card
   * has the number. `null` when the requested chord is not registered.
   */
  cardKey(callId: string, key: number, dismiss: boolean): KeyOutcome | null {
    const { registered, dismiss_keys, modifiers, conflicts } = this.world.copilot.card_keys;
    if (!registered || (dismiss && !dismiss_keys)) return null;
    const { control, option, command } = modifiers;
    const chord = [control && "Ctrl", option && "Alt", dismiss && "Shift", command && "Super", key].filter(Boolean).join("+");
    if (conflicts.includes(chord)) return null;
    const card = this.world.cards.find((c) => c.call_id === callId && c.number === key && c.state !== "pinned");
    if (card) void (this.handlers[dismiss ? "card_dismiss" : "card_pin"] as Handler<"card_pin">)({ card_id: card.id }, this.handlerCtx() as never);
    const outcome: KeyOutcome = !card ? "no_card" : dismiss ? "dismissed" : "pinned";
    this.push("cards_subscribe", { event: { type: "key_feedback", key, outcome, card_id: card?.id ?? null } });
    return outcome;
  }

  async invoke(cmd: CommandName, args: unknown, onMessage?: (message: unknown) => void): Promise<unknown> {
    const spec = COMMANDS[cmd];
    if (!spec) throw coreError("not_found", `unknown command ${String(cmd)}`);
    if (!(spec.windows as readonly WindowLabel[]).includes(this.window)) {
      throw coreError("window_not_allowed", `${cmd} is not allowed from ${this.window}`);
    }
    if (spec.channel && !onMessage) throw coreError("invalid_input", `${cmd} needs a channel`);
    if (this.latency) await new Promise((r) => setTimeout(r, this.latency));
    const forced = this.failures.get(cmd)?.shift();
    if (forced) throw forced;
    const handler = this.handlers[cmd] as Handler<CommandName> | undefined;
    if (!handler) throw coreError("not_implemented", `fake core has no handler for ${cmd}`);
    let result: unknown;
    try {
      result = await handler(args as never, this.handlerCtx(onMessage));
    } catch (e) {
      // The real core reads args as JSON and refuses malformed input with `invalid_input`;
      // a handler crashing on missing fields is the fake's equivalent.
      if (isCoreError(e)) throw e;
      throw coreError("invalid_input", `fake: ${cmd} could not read its args: ${String(e)}`);
    }
    // Return a copy: the UI must never hold references into the core's state.
    return structuredClone(result);
  }

  async listen(event: EventName, handler: (payload: unknown) => void): Promise<() => void> {
    const set = this.listeners.get(event) ?? new Set<Listener>();
    set.add(handler);
    this.listeners.set(event, set);
    return () => {
      set.delete(handler);
      if (!set.size) this.listeners.delete(event);
    };
  }
}
