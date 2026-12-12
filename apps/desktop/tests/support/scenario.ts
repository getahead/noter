// Story scenarios: one isolated core per test, the windows a story uses, and the few
// scenario controls a story needs to put the world in its starting state.
//
//   NOTER_CORE=fake (default)  a FakeCore per window, all sharing one fixture world
//   NOTER_CORE=stdio           one noter-core-harness process per scenario (NOTER_CORE_CMD),
//                              every window talking to it over the JSON Lines wire
//
// Tests drive the contract only through the typed client (`createCore`), exactly as the UI
// does. The controls below stand for what the outside world does to the core (a display is
// unplugged, the call app lets go of the microphone, the disk fills up). The fake implements
// them with `setWorld`, `failNext` and `push`; the real core harness implements them as
// harness control requests (docs/TEST-PLAN.md › Scenario controls), which are not contract
// commands and are never recorded as exercised.
//
// Only commands that *succeeded* are recorded, as in tests/support/core.ts.

import {
  createCore,
  type AccountProvider,
  type ChannelCommand,
  type CommandName,
  type Core,
  type ErrorCode,
  type ErrorDetail,
  type EventName,
  type EventPayloads,
  type FakeWorld,
  type KeyOutcome,
  type OutputDeviceInfo,
  type OutputRoute,
  type Transport,
  type WindowLabel,
} from "../../src/core/bindings";
import { FakeCore, type ChannelBody } from "../../src/core/fake/fake-core";
import { listExternalCommands, type ExternalDiscovery } from "../../src/core/fake/external-discovery";
import { openExternalSocket } from "./external-socket";
import { target as selectedTarget } from "./core";
import { StdioCore } from "./stdio-transport";

export type World = FakeWorld;
export type Target = "fake" | "stdio";

/**
 * Control requests the real core harness answers besides the contract commands. They are
 * sent on the same wire as commands (`{"id", "window": "main", "cmd": "harness.…", "args"}`)
 * and answered with `ok` or `error` like any request.
 */
export const HARNESS_CONTROLS = {
  /** `{}` → the whole core state as a `FakeWorld` (the fixture-parity read models). */
  worldGet: "harness.world_get",
  /** `{ world }` → replaces the state; emits a whole-state event (with a new version) per changed slice. */
  worldSet: "harness.world_set",
  /** `{ window, cmd, code, detail }` → the next `cmd` from `window` fails with that CoreError. */
  failNext: "harness.fail_next",
  /** `{ cmd, body }` → the scripted engine or runtime emits `body` on the newest open Channel of `cmd`. */
  push: "harness.push",
  /** `{}` → the next bundle fetch serves wrong bytes once: `models_download` start ends in `checksum_failed`, retry reaches `ready`. */
  corruptNextDownload: "harness.corrupt_next_download",
  /** `{ event }` → the scripted engine reports `event` (an engine event line's `event`); `{ delivered }` is false while no engine runs. */
  engineFact: "harness.engine_fact",
  /** `{}` → the running engine process dies (the supervisor's restart rules take over). */
  engineKill: "harness.engine_kill",
  /** `{}` → `{ calls }`: what the core asked the native layer to show, in order (TL-2). */
  surfaces: "harness.surfaces",
  /** `{ route, output_device }` → the Mac's output route changes; the core sends `env:changed`. */
  setOutputRoute: "harness.set_output_route",
  /** `{ mb }` → the free disk changes; the core sends `env:changed`. */
  setFreeDisk: "harness.set_free_disk",
  /** `{ tool, installed, path, version, identity?, … }` → the call tool on this Mac (installed, signed in as `identity`). */
  accountCli: "harness.account_cli",
  /** `{ agent_id }` → that agent's SKILL.md is deleted; `agent_skill_get` reports `missing`. */
  agentSkillMissing: "harness.agent_skill_missing",
  /** `{ window, call_id, key, dismiss }` → the global card key (modifiers + 1–3, ⇧ to dismiss) is pressed; `{ outcome, mutation }`, or null while the card keys are not registered. */
  cardKey: "harness.card_key",
  /** `{ skill, output, after_ms?, cost_usd? }` → the scripted runtime's answer to the next run of that skill. */
  llmNext: "harness.llm_next",
  /** `{ verdicts: [{ judgement, confidence?, reason?, evidence_segment_ids }] }` → the next runs of the local model's `reconcile` answer these, one each (every verdict cites a packet id). */
  speechVerdicts: "harness.speech_verdicts",
  /** `{ segment_ids, reason?, confidence? }` → the next local `reconcile` run says yes and cites these segments. */
  speechSpans: "harness.speech_spans",
  /** `{}` → the next local `reconcile` run is refused (the model is unavailable). */
  speechRefuse: "harness.speech_refuse",
  /** `{ ms }` → the core's clock moves on (timers such as card expiry and timed mutes fire). */
  advanceClock: "harness.advance_clock",
  /** `{}` → the copilot starts an unsolicited tick on the live call now. */
  copilotTick: "harness.copilot_tick",
} as const;

/** An engine event as the engine sends it (`noter_protocol::engine::EngineEvent`, tagged by `type`). */
export type EngineFact = { type: string } & Record<string, unknown>;

/** Everything a listener of one event received, in order. */
export interface EventLog<E extends EventName> {
  readonly all: EventPayloads[E][];
  latest(): EventPayloads[E] | undefined;
}

/** What the local model answers to its next run of the speech judgement (the double of `harness.speech_*`). */
export type SpeechAnswer =
  | { refuse: true }
  | { segment_ids: string[]; reason?: string }
  | { judgement: "yes" | "no" | "unsure"; confidence?: number; reason?: string; evidence_segment_ids: string[] };

export interface Scenario {
  /** Apply a named database fixture on the real core. Fake scenarios use change() instead. */
  realFixture?(name: string): Promise<void>;
  readonly target: Target;
  listExternalCommands(token: string): Promise<ExternalDiscovery>;
  /** Open the external socket when running against the real core. */
  externalSocket?(token: string): Promise<ReturnType<typeof openExternalSocket>>;
  /** Commands that succeeded in this scenario. */
  readonly exercised: ReadonlySet<CommandName>;
  /** The typed client of a window, as the UI builds it. */
  core(window: WindowLabel): Core;
  /** A new client for a window that was closed or crashed (state stays in the core). */
  reopen(window: WindowLabel): Core;
  /** Start recording an event; the log fills as events arrive. */
  events<E extends EventName>(event: E): Promise<EventLog<E>>;
  /** The outside world changes the core's state (display unplugged, disk full, notice shown…). */
  change(mutate: (world: World) => void): Promise<void>;
  /** The next call of `cmd` from `window` fails with this error (an external failure the story names). */
  failNext(window: WindowLabel, cmd: CommandName, code: ErrorCode, detail?: ErrorDetail | null): Promise<void>;
  /** The next `models_download` start ends in `checksum_failed`; the retry after it succeeds. */
  corruptNextDownload(): Promise<void>;
  /** The engine or runtime sends a message on the newest open Channel of `cmd`. */
  push(cmd: ChannelCommand, body: ChannelBody): Promise<number | null>;
  /** The engine reports a fact; false when no engine runs (or on the fake, which has no engine). */
  engineFact(event: EngineFact): Promise<boolean>;
  /** The engine process dies; false on the fake. */
  engineKill(): Promise<boolean>;
  /** What the core asked the native layer to show, in order; null on the fake. */
  surfaces(): Promise<string[] | null>;
  /** The Mac's output route (and device) changes. */
  setOutputRoute(route: OutputRoute, outputDevice: OutputDeviceInfo | null): Promise<void>;
  /** The free disk changes. */
  setFreeDisk(mb: number): Promise<void>;
  /** The provider's call tool is installed on this Mac and signed in as `identity` (Use This Account then needs no browser). */
  signedInCli(provider: AccountProvider, identity: { email: string; plan: string }): Promise<void>;
  /** The agent's role skill file is gone from disk. */
  skillMissing(agentId: string): Promise<void>;
  /** The user presses the card key for `key` (1–3) with the call app focused; null when the core has no card keys registered (muted, hidden). */
  cardKey(callId: string, key: number, dismiss?: boolean): Promise<KeyOutcome | null>;
  /** The council's next tick answers with these card candidates, `afterMs` late; false on the fake, whose own catch-up and answer cards stand in. */
  scriptCouncil(reply: unknown[] | { fail: string }, afterMs?: number): Promise<boolean>;
  /** The core's clock moves on by `ms`; false on the fake, which runs on the wall clock. */
  advanceClock(ms: number): Promise<boolean>;
  /** The copilot's next unsolicited tick starts now; false on the fake, which has no loop. */
  copilotTick(): Promise<boolean>;
  /** The local model runtime is gone from this Mac (real core: the scripted ollama tool is uninstalled); false on the fake. */
  localModelGone(): Promise<boolean>;
  /** The local model's next speech judgements answer `answers`, in order; false on the fake, which has no model. */
  speechJudge(answers: SpeechAnswer[]): Promise<boolean>;
  /** What the local model was shown in its speech judgements (the released packets, in order); null on the fake. */
  speechPackets(): Promise<{ skill: string; items: { id: string; text: string }[] }[] | null>;
  dispose(): Promise<void>;
}

export interface ScenarioOptions {
  /** Defaults to NOTER_CORE (tests/support/core.ts). */
  target?: Target;
  /** Run the real core on the fixture clock for tests that depend on elapsed time. */
  fixedClock?: boolean;
  /** Absolute Markdown file selections or cancellations from the real harness panel. */
  openPanels?: Array<string | null>;
  /** Starting state, applied before any window opens. */
  world?: (world: World) => void;
  /** Also record successful commands here (the conformance suite's per-worker log). */
  alsoRecord?: Set<CommandName>;
  /** A key another app holds (real core: the launch flag --hotkey-conflict; the fake: the copilot's card-key conflicts). */
  hotkeyConflict?: { shortcut: string; owner: string };
}

function recordInto(sets: Set<CommandName>[], inner: Transport): Transport {
  return {
    async invoke(cmd, args, onMessage) {
      const result = await inner.invoke(cmd, args, onMessage);
      sets.forEach((s) => s.add(cmd));
      return result;
    },
    listen: (event, handler) => inner.listen(event, handler),
  };
}

abstract class BaseScenario implements Scenario {
  abstract readonly target: Target;
  readonly exercised = new Set<CommandName>();
  protected readonly sinks: Set<CommandName>[];
  private readonly clients = new Map<WindowLabel, Core>();
  private readonly unlisten: Array<() => void> = [];

  constructor(alsoRecord?: Set<CommandName>) {
    this.sinks = alsoRecord ? [this.exercised, alsoRecord] : [this.exercised];
  }

  protected abstract transport(window: WindowLabel, fresh: boolean): Transport;
  abstract listExternalCommands(token: string): Promise<ExternalDiscovery>;
  abstract change(mutate: (world: World) => void): Promise<void>;
  abstract failNext(window: WindowLabel, cmd: CommandName, code: ErrorCode, detail?: ErrorDetail | null): Promise<void>;
  abstract corruptNextDownload(): Promise<void>;
  abstract push(cmd: ChannelCommand, body: ChannelBody): Promise<number | null>;
  abstract engineFact(event: EngineFact): Promise<boolean>;
  abstract engineKill(): Promise<boolean>;
  abstract surfaces(): Promise<string[] | null>;
  abstract setOutputRoute(route: OutputRoute, outputDevice: OutputDeviceInfo | null): Promise<void>;
  abstract setFreeDisk(mb: number): Promise<void>;
  abstract signedInCli(provider: AccountProvider, identity: { email: string; plan: string }): Promise<void>;
  abstract skillMissing(agentId: string): Promise<void>;
  abstract cardKey(callId: string, key: number, dismiss?: boolean): Promise<KeyOutcome | null>;
  abstract scriptCouncil(reply: unknown[] | { fail: string }, afterMs?: number): Promise<boolean>;
  abstract advanceClock(ms: number): Promise<boolean>;
  abstract copilotTick(): Promise<boolean>;
  abstract localModelGone(): Promise<boolean>;
  abstract speechJudge(answers: SpeechAnswer[]): Promise<boolean>;
  abstract speechPackets(): Promise<{ skill: string; items: { id: string; text: string }[] }[] | null>;
  protected abstract close(): Promise<void>;

  core(window: WindowLabel): Core {
    let client = this.clients.get(window);
    if (!client) {
      client = createCore(recordInto(this.sinks, this.transport(window, false)));
      this.clients.set(window, client);
    }
    return client;
  }

  reopen(window: WindowLabel): Core {
    const client = createCore(recordInto(this.sinks, this.transport(window, true)));
    this.clients.set(window, client);
    return client;
  }

  async events<E extends EventName>(event: E): Promise<EventLog<E>> {
    const all: EventPayloads[E][] = [];
    this.unlisten.push(await this.core("main").on(event, (p) => all.push(p)));
    return { all, latest: () => all.at(-1) };
  }

  async dispose(): Promise<void> {
    this.unlisten.splice(0).forEach((u) => u());
    await this.close();
  }
}

class FakeScenario extends BaseScenario {
  readonly target = "fake" as const;
  private readonly root: FakeCore;
  private readonly fakes = new Map<WindowLabel, FakeCore>();
  private readonly all: FakeCore[] = [];

  constructor(opts: ScenarioOptions) {
    super(opts.alsoRecord);
    this.root = new FakeCore({ window: "main" });
    if (opts.hotkeyConflict) this.root.world.copilot.card_keys.conflicts = [opts.hotkeyConflict.shortcut];
    opts.world?.(this.root.world);
    this.fakes.set("main", this.root);
    this.all.push(this.root);
  }

  private fake(window: WindowLabel, fresh: boolean): FakeCore {
    let fake = fresh ? undefined : this.fakes.get(window);
    if (!fake) {
      fake = new FakeCore({ window, world: this.root.world });
      this.fakes.set(window, fake);
      this.all.push(fake);
    }
    return fake;
  }

  protected transport(window: WindowLabel, fresh: boolean): Transport {
    return this.fake(window, fresh);
  }

  async listExternalCommands(token: string): Promise<ExternalDiscovery> {
    return listExternalCommands(this.root.world, token);
  }

  async change(mutate: (world: World) => void): Promise<void> {
    this.root.setWorld(mutate);
  }

  async failNext(window: WindowLabel, cmd: CommandName, code: ErrorCode, detail: ErrorDetail | null = null): Promise<void> {
    this.fake(window, false).failNext(cmd, code, detail);
  }

  async corruptNextDownload(): Promise<void> {
    this.root.corruptNextDownload();
  }

  async push(cmd: ChannelCommand, body: ChannelBody): Promise<number | null> {
    for (const fake of [...this.all].reverse()) {
      const seq = fake.push(cmd, body);
      if (seq !== null) return seq;
    }
    return null;
  }

  // The fake has no engine and no native layer: the story stops at a pending check.
  async engineFact(): Promise<boolean> {
    return false;
  }

  async engineKill(): Promise<boolean> {
    return false;
  }

  async surfaces(): Promise<string[] | null> {
    return null;
  }

  async setOutputRoute(route: OutputRoute, outputDevice: OutputDeviceInfo | null): Promise<void> {
    await this.change((w) => {
      w.app.environment.output_route = route;
      w.app.environment.output_device = outputDevice;
    });
  }

  async setFreeDisk(mb: number): Promise<void> {
    await this.change((w) => (w.app.environment.disk_free_mb = mb));
  }

  // The fake signs in as its own fixture identity; installing the tool is what Use This Account needs.
  async signedInCli(provider: AccountProvider): Promise<void> {
    await this.change((w) => {
      const cli = w.app.accounts.accounts.find((a) => a.provider === provider)!.cli;
      Object.assign(cli, { installed: true, supported: true, path: `/opt/homebrew/bin/${cli.tool}`, version: cli.tested });
    });
  }

  async skillMissing(agentId: string): Promise<void> {
    (this.root.handlerState as { missingSkills?: Set<string> }).missingSkills?.add(agentId);
  }

  async cardKey(callId: string, key: number, dismiss = false): Promise<KeyOutcome | null> {
    return this.fake("call-screen", false).cardKey(callId, key, dismiss);
  }

  async scriptCouncil(): Promise<boolean> {
    return false;
  }

  async advanceClock(): Promise<boolean> {
    return false;
  }

  async copilotTick(): Promise<boolean> {
    return false;
  }

  async localModelGone(): Promise<boolean> {
    return false;
  }

  async speechJudge(): Promise<boolean> {
    return false;
  }

  async speechPackets(): Promise<null> {
    return null;
  }

  protected async close(): Promise<void> {
    this.all.forEach((f) => f.dispose());
  }
}

class StdioScenario extends BaseScenario {
  readonly target = "stdio" as const;
  private readonly process: StdioCore;
  private readonly ready: Promise<void>;

  constructor(opts: ScenarioOptions) {
    super(opts.alsoRecord);
    const command = process.env.NOTER_CORE_CMD;
    if (!command) throw new Error("NOTER_CORE=stdio needs NOTER_CORE_CMD (path to noter-core-harness and its flags)");
    const args = opts.fixedClock ? ["--clock", "fixed"] : [];
    if (opts.hotkeyConflict) args.push("--hotkey-conflict", `${opts.hotkeyConflict.shortcut}=${opts.hotkeyConflict.owner}`);
    for (const path of opts.openPanels ?? []) args.push("--open-panel", path ?? "null");
    this.process = new StdioCore({ command, args });
    this.ready = opts.world ? this.change(opts.world) : Promise.resolve();
  }

  private control(name: string, args: unknown): Promise<unknown> {
    return this.process.invoke("main", name as CommandName, args);
  }

  async externalSocket(token: string): Promise<ReturnType<typeof openExternalSocket>> {
    await this.ready;
    const { socket } = await this.control("harness.mcp_run", { tools: [] }) as { socket: string };
    const client = openExternalSocket(socket);
    try {
      const reply = await client.send("external_authenticate", { token });
      if (!reply?.result) throw new Error("external authentication failed");
      return client;
    } catch (error) {
      client.close();
      throw error;
    }
  }

  async listExternalCommands(token: string): Promise<ExternalDiscovery> {
    const client = await this.externalSocket(token);
    try {
      const reply = await client.send("list_commands", {});
      if (!reply?.result || "error" in (reply.result as object)) throw new Error("external discovery failed");
      return reply.result as ExternalDiscovery;
    } finally {
      client.close();
    }
  }

  async realFixture(name: string): Promise<void> {
    await this.ready;
    await this.control("harness.scenario", { name });
  }

  protected transport(window: WindowLabel): Transport {
    const inner = this.process.transport(window);
    return {
      invoke: async (cmd, args, onMessage) => {
        await this.ready;
        return inner.invoke(cmd, args, onMessage);
      },
      listen: (event, handler) => inner.listen(event, handler),
    };
  }

  async change(mutate: (world: World) => void): Promise<void> {
    await this.ready; // undefined while the constructor applies the starting state
    const world = (await this.control(HARNESS_CONTROLS.worldGet, {})) as World;
    mutate(world);
    await this.control(HARNESS_CONTROLS.worldSet, { world });
  }

  async failNext(window: WindowLabel, cmd: CommandName, code: ErrorCode, detail: ErrorDetail | null = null): Promise<void> {
    await this.ready;
    await this.control(HARNESS_CONTROLS.failNext, { window, cmd, code, detail });
  }

  async corruptNextDownload(): Promise<void> {
    await this.ready;
    await this.control(HARNESS_CONTROLS.corruptNextDownload, {});
  }

  async push(cmd: ChannelCommand, body: ChannelBody): Promise<number | null> {
    await this.ready;
    return ((await this.control(HARNESS_CONTROLS.push, { cmd, body })) as { seq: number | null } | null)?.seq ?? null;
  }

  async engineFact(event: EngineFact): Promise<boolean> {
    await this.ready;
    return ((await this.control(HARNESS_CONTROLS.engineFact, { event })) as { delivered: boolean }).delivered;
  }

  async engineKill(): Promise<boolean> {
    await this.ready;
    await this.control(HARNESS_CONTROLS.engineKill, {});
    return true;
  }

  async surfaces(): Promise<string[] | null> {
    await this.ready;
    return ((await this.control(HARNESS_CONTROLS.surfaces, {})) as { calls: string[] }).calls;
  }

  async setOutputRoute(route: OutputRoute, outputDevice: OutputDeviceInfo | null): Promise<void> {
    await this.ready;
    await this.control(HARNESS_CONTROLS.setOutputRoute, { route, output_device: outputDevice });
  }

  async setFreeDisk(mb: number): Promise<void> {
    await this.ready;
    await this.control(HARNESS_CONTROLS.setFreeDisk, { mb });
  }

  async signedInCli(provider: AccountProvider, identity: { email: string; plan: string }): Promise<void> {
    await this.ready;
    const tool = provider === "claude" ? { tool: "claude_code", version: "2.1.296" } : { tool: "codex", version: "0.163.0" };
    await this.control(HARNESS_CONTROLS.accountCli, { ...tool, installed: true, path: `/bin/${tool.tool}`, identity });
  }

  async skillMissing(agentId: string): Promise<void> {
    await this.ready;
    await this.control(HARNESS_CONTROLS.agentSkillMissing, { agent_id: agentId });
  }

  async cardKey(callId: string, key: number, dismiss = false): Promise<KeyOutcome | null> {
    await this.ready;
    const res = (await this.control(HARNESS_CONTROLS.cardKey, { window: "call-screen", call_id: callId, key, dismiss })) as { outcome: KeyOutcome } | null;
    return res?.outcome ?? null; // null: the card keys are not registered (muted, hidden, paused)
  }

  async scriptCouncil(reply: unknown[] | { fail: string }, afterMs?: number): Promise<boolean> {
    await this.ready;
    const answer = Array.isArray(reply) ? { output: { cards: reply } } : reply;
    await this.control(HARNESS_CONTROLS.llmNext, { skill: "council-tick", ...answer, after_ms: afterMs });
    return true;
  }

  async advanceClock(ms: number): Promise<boolean> {
    await this.ready;
    await this.control(HARNESS_CONTROLS.advanceClock, { ms });
    return true;
  }

  async copilotTick(): Promise<boolean> {
    await this.ready;
    await this.control(HARNESS_CONTROLS.copilotTick, {});
    return true;
  }

  async localModelGone(): Promise<boolean> {
    await this.ready;
    await this.control(HARNESS_CONTROLS.accountCli, { tool: "ollama", installed: false });
    return true;
  }

  async speechJudge(answers: SpeechAnswer[]): Promise<boolean> {
    await this.ready;
    for (const a of answers) {
      if ("refuse" in a) await this.control(HARNESS_CONTROLS.speechRefuse, {});
      else if ("segment_ids" in a) await this.control(HARNESS_CONTROLS.speechSpans, a);
      else await this.control(HARNESS_CONTROLS.speechVerdicts, { verdicts: [a] });
    }
    return true;
  }

  async speechPackets(): Promise<{ skill: string; items: { id: string; text: string }[] }[]> {
    await this.ready;
    const world = (await this.control(HARNESS_CONTROLS.worldGet, {})) as { speech: { packets: { skill: string; items: { id: string; text: string }[] }[] } };
    return world.speech.packets;
  }

  protected async close(): Promise<void> {
    await this.process.close();
  }
}

/** A fresh, isolated core for one test, with the selected target. */
export function openScenario(opts: ScenarioOptions = {}): Scenario {
  const target = opts.target ?? selectedTarget;
  return target === "stdio" ? new StdioScenario(opts) : new FakeScenario(opts);
}

export { ok, refused, until } from "./results";
