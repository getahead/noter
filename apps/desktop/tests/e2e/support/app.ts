// Drive the real UI in the browser and steer the core behind it. Both targets record every
// command and event subscription the window makes, in order, and apply the test's plan (forced
// failures, latency, contract version) before the window's first command.
//
//   NOTER_CORE=fake   Vite serves the app with VITE_FAKE_CORE=1 and main.tsx builds a FakeCore;
//                     the test appends a small hook to the fake-core module as Vite serves it.
//   NOTER_CORE=stdio  Vite serves the app without the fake, so main.tsx builds the bridge over
//                     the real tauri-transport. The page gets a stand-in for Tauri's IPC internals
//                     that forwards every call to a noter-core-harness process (NOTER_CORE_CMD)
//                     this test starts, as the Tauri host would (docs/HARNESS.md).
import { expect, type Locator, type Page } from "@playwright/test";

import fixture from "../../../../../contracts/fixtures/world.json" with { type: "json" };
import { COMMANDS, type ChannelCommand, type CommandName, type ErrorCode, type ErrorDetail, type ExternalGrantCreated, type HotkeyAction, type WindowLabel } from "../../../src/core/bindings";
import type { ChannelBody } from "../../../src/core/fake/fake-core";
import type { EngineFact, World } from "../../support/scenario";
import { StdioCore } from "../../support/stdio-transport";

export interface CorePlan {
  /** The window's next calls of `cmd` fail with `code`, in order (FakeCore.failNext). */
  fail?: Array<{ cmd: CommandName; code: ErrorCode }>;
  /** The snapshot reports this contract version instead of the fixture's. */
  contractVersion?: string;
  /** Artificial latency per command, in ms. */
  latency?: number;
  /** Restrict `latency` to this command so setup/navigation stays responsive. */
  latencyFor?: CommandName;
  /** Page Date and the real core use the fixture's clock; browser timers still run. */
  fixedClock?: boolean;
  /** Replace the real core's grant credential before serializing its reply to the browser. */
  externalGrantTokenForPage?: (token: string) => string;
  power?: "battery" | "ac";
  /** The real core's scripted host refuses this initially bound chord. */
  hotkeyConflict?: { action: HotkeyAction; shortcut: string; owner: string };
  /** The story's starting state (tests/support/world-presets.ts), applied before the window's first command. */
  world?: (world: World) => void;
  /** The window's first bundle download ends in `checksum_failed` once (harness.corrupt_next_download), set before the page loads. */
  corruptNextDownload?: boolean;
  /** The window's first bundle download stops serving at this percent until `steer.releaseDownload()` (real core: harness.hold_next_download; fake: FakeCore.holdNextDownload). */
  holdDownloadAt?: number;
}

/** What the outside world does to the core behind an open window, as the scenario controls do. */
export interface Steer {
  /** Send a setup/control command without counting it as a page invocation. */
  invoke(cmd: string, args: unknown, window?: WindowLabel): Promise<unknown>;
  change(mutate: (world: World) => void): Promise<void>;
  failNext(cmd: CommandName, code: ErrorCode, detail?: ErrorDetail | null): Promise<void>;
  push(cmd: ChannelCommand, body: ChannelBody): Promise<void>;
  /** A download held by `holdDownloadAt` serves the rest. */
  releaseDownload(): Promise<void>;
  /** Hold the next self-test script for manually injected events. */
  holdNextSelfTest(): Promise<void>;
  captureStart(): Promise<{ call_id: string }>;
  captureStop(callId: string): Promise<void>;
  engineFact(event: EngineFact): Promise<boolean>;
}

export interface Call {
  kind: "invoke" | "listen";
  name: string;
  args?: unknown;
  /** The core has returned successfully, so its Channel is open. */
  completed?: boolean;
}

const HOOK = `
;{
  const invoke = FakeCore.prototype.invoke;
  const listen = FakeCore.prototype.listen;
  const calls = (globalThis.__noterCalls ??= []);
  FakeCore.prototype.invoke = function (cmd, args, onMessage) {
    globalThis.__noterFake = this;
    (globalThis.__noterCores ??= new Set()).add(this); // every core the page built: a held download is released on whichever holds it
    const steered = globalThis.__noterSteering === true;
    const plan = globalThis.__noterPlan;
    if (plan && !this.__noterPlanned) {
      this.__noterPlanned = (async () => {
        if (globalThis.__noterSeed) this.world = await globalThis.__noterSeed(this.world);
        if (plan.hotkeyConflict) {
          const binding = this.world.hotkeys.bindings.find((item) => item.action === plan.hotkeyConflict.action);
          if (!binding) throw new Error("no fixture hotkey binding for " + plan.hotkeyConflict.action);
          binding.shortcut = plan.hotkeyConflict.shortcut;
          binding.status = { type: "conflict", owner: plan.hotkeyConflict.owner };
        }
        (plan.fail ?? []).forEach((f) => this.failNext(f.cmd, f.code));
        if (plan.contractVersion) this.world.app.contract_version = plan.contractVersion;
        if (plan.latency && !plan.latencyFor) this.latency = plan.latency;
        if (plan.corruptNextDownload) {
          this.corruptNextDownload();
        }
        if (plan.holdDownloadAt !== undefined) this.holdNextDownload(plan.holdDownloadAt);
      })();
    }
    const call = steered ? null : { kind: "invoke", name: cmd, args: structuredClone(args), completed: false };
    if (call) calls.push(call);
    return Promise.resolve(this.__noterPlanned).then(async () => {
      if (plan?.latency && plan.latencyFor === cmd) await new Promise((resolve) => setTimeout(resolve, plan.latency));
      return invoke.call(this, cmd, args, onMessage);
    }).then((result) => {
      if (call) call.completed = true;
      return result;
    });
  };
  FakeCore.prototype.listen = function (event, handler) {
    globalThis.__noterFake = this;
    calls.push({ kind: "listen", name: event });
    return listen.call(this, event, handler);
  };
}
`;

type Callback = (x: unknown) => void;
type Answer = { ok: unknown } | { error: unknown };
interface PageIpc {
  __noterCalls?: Call[];
  __noterEmits?: Array<{ event: string; payload: unknown }>;
  __noterDeliver?: (doc: string, id: number, x: unknown) => void;
  __noterInvoke: (doc: string, cmd: string, args: unknown, channel: number | null) => Promise<Answer>;
  __noterListen: (doc: string, event: string, handler: number) => Promise<void>;
  __noterUnlisten: (doc: string, handler: number) => Promise<void>;
}

/**
 * Page side of the stdio target: the part of `window.__TAURI_INTERNALS__` that @tauri-apps/api
 * uses for `invoke`, `Channel` and `listen`. Callback ids restart with every document, so each
 * document tags its calls and ignores deliveries meant for the one before a reload.
 */
function tauriIpcStandIn(): void {
  const w = window as unknown as PageIpc & Record<string, unknown>;
  const doc = crypto.randomUUID();
  const callbacks = new Map<number, Callback>();
  const calls = (w.__noterCalls ??= []);
  let next = 1;
  w.__noterDeliver = (d, id, x) => void (d === doc && callbacks.get(id)?.(x));
  w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  w.__TAURI_INTERNALS__ = {
    transformCallback(cb: Callback, once = false) {
      const id = next++;
      callbacks.set(id, (x) => (once && callbacks.delete(id), cb(x)));
      return id;
    },
    unregisterCallback: (id: number) => callbacks.delete(id),
    async invoke(cmd: string, payload: { args?: unknown; channel?: { id: number }; event?: string; payload?: unknown; handler?: number; eventId?: number }) {
      if (cmd === "plugin:event|listen") {
        if (payload.event !== "shell:menu-action") calls.push({ kind: "listen", name: payload.event! });
        await w.__noterListen(doc, payload.event!, payload.handler!);
        return payload.handler;
      }
      if (cmd === "plugin:event|unlisten") return w.__noterUnlisten(doc, payload.eventId!);
      if (cmd === "plugin:event|emit") {
        (w.__noterEmits ??= []).push({ event: payload.event!, payload: payload.payload });
        return;
      }
      const call: Call = { kind: "invoke", name: cmd, args: structuredClone(payload.args), completed: false };
      calls.push(call);
      const answer = await w.__noterInvoke(doc, cmd, payload.args, payload.channel?.id ?? null);
      if ("error" in answer) throw answer.error;
      call.completed = true;
      return answer.ok;
    },
  };
}

/** Commands the pages of the running test sent and the real core answered; fixtures.ts counts them when the test passes. */
export const pageExercised = new Set<CommandName>();

const WINDOWS = COMMANDS.app_snapshot.windows as readonly string[];
const pageSteers = new WeakMap<Page, Steer>();

export function steerFor(page: Page): Steer {
  const steer = pageSteers.get(page);
  if (!steer) throw new Error("the page has no core steering client");
  return steer;
}

const realCores = new WeakMap<Page, StdioCore>();

/** Companion windows use the owning page's core and have their own IPC window label. */
async function connectRealCore(page: Page, label: string, plan: CorePlan, shared?: StdioCore): Promise<Steer> {
  const command = process.env.NOTER_CORE_CMD;
  if (!command) throw new Error("NOTER_CORE=stdio needs NOTER_CORE_CMD (path to noter-core-harness and its flags)");
  const args = [
    ...(plan.fixedClock ? ["--clock", "fixed"] : []),
    ...(plan.power ? ["--power", plan.power] : []),
    ...(plan.hotkeyConflict ? ["--hotkey-conflict", `${plan.hotkeyConflict.shortcut}=${plan.hotkeyConflict.owner}`] : []),
  ];
  const core = shared ?? new StdioCore({ command, args });
  realCores.set(page, core);
  if (!shared) page.once("close", () => void core.close());
  const win = (WINDOWS.includes(label) ? label : "main") as WindowLabel; // as main.tsx reads it
  // Harness control requests (tests/support/scenario.ts › HARNESS_CONTROLS), not contract commands.
  const control = (name: string, args: unknown, window: WindowLabel = "main") => core.invoke(window, name as CommandName, args);
  const steer: Steer = {
    invoke: (cmd, args, window) => control(cmd, args, window),
    async change(mutate) {
      const world = (await control("harness.world_get", {})) as World;
      mutate(world);
      await control("harness.world_set", { world });
    },
    failNext: async (cmd, code, detail = null) => void (await control("harness.fail_next", { window: win, cmd, code, detail })),
    push: async (cmd, body) => void (await control("harness.push", { cmd, body })),
    releaseDownload: async () => void (await control("harness.release_download", {})),
    holdNextSelfTest: async () => void (await control("harness.hold_next_self_test", {})),
    captureStart: async () => (await control("capture_start", { source: "menu_bar", sensitive: false })) as { call_id: string },
    captureStop: async (call_id) => void (await control("capture_stop", { call_id })),
    engineFact: async (event) => Boolean((await control("harness.engine_fact", { event }) as { delivered: boolean }).delivered),
  };
  if (plan.world) await steer.change(plan.world);
  if (plan.corruptNextDownload) await control("harness.corrupt_next_download", {});
  if (plan.holdDownloadAt !== undefined) await control("harness.hold_next_download", { at_percent: plan.holdDownloadAt });
  for (const f of plan.fail ?? []) await steer.failNext(f.cmd, f.code);
  // A delivery may race a reload or the page closing; the new document ignores it anyway.
  const deliver = (doc: string, id: number, x: unknown) =>
    page.evaluate(([d, i, v]) => (globalThis as unknown as PageIpc).__noterDeliver?.(d, i, v), [doc, id, x] as const).catch(() => {});
  const listeners = new Map<string, () => void>();
  await page.exposeFunction("__noterListen", (doc: string, event: string, handler: number) => {
    listeners.set(`${doc}/${handler}`, core.listen(event as never, (payload) => deliver(doc, handler, { event, id: handler, payload })));
  });
  await page.exposeFunction("__noterUnlisten", (doc: string, handler: number) => {
    listeners.get(`${doc}/${handler}`)?.();
    listeners.delete(`${doc}/${handler}`);
  });
  await page.exposeFunction("__noterInvoke", async (doc: string, cmd: CommandName, args: unknown, channel: number | null): Promise<Answer> => {
    if (plan.latency && (!plan.latencyFor || plan.latencyFor === cmd)) await new Promise((r) => setTimeout(r, plan.latency));
    let index = 0;
    const onMessage = channel === null ? undefined : (message: unknown) => void deliver(doc, channel, { index: index++, message });
    try {
      const ok = await core.invoke(win, cmd, args, onMessage);
      pageExercised.add(cmd);
      if (cmd === "external_grant_create" && plan.externalGrantTokenForPage) {
        const created = ok as ExternalGrantCreated;
        return { ok: { ...created, token: plan.externalGrantTokenForPage(created.token) } };
      }
      // The test plays a core of another contract version.
      return { ok: cmd === "app_snapshot" && plan.contractVersion ? { ...(ok as object), contract_version: plan.contractVersion } : ok };
    } catch (error) {
      return { error };
    }
  });
  await page.addInitScript(tauriIpcStandIn);
  return steer;
}

interface PageFake {
  __noterFake: { holdSelfTest: boolean; world: World; setWorld(w: World): void; failNext(c: string, k: string, d: unknown): void; push(c: string, b: unknown): void };
}

/** The fake target's controls: the FakeCore the page built, reached through the hook. */
function fakeSteer(page: Page): Steer {
  return {
    invoke: (cmd, args) => page.evaluate(async ([c, a]) => {
      const g = globalThis as unknown as { __noterFake: { invoke(cmd: string, args: unknown): Promise<unknown> }; __noterSteering?: boolean };
      g.__noterSteering = true;
      try { return await g.__noterFake.invoke(c, a); }
      finally { g.__noterSteering = false; }
    }, [cmd, args] as const),
    async change(mutate) {
      const world = await page.evaluate(() => (globalThis as unknown as PageFake).__noterFake.world);
      mutate(world);
      await page.evaluate((w) => (globalThis as unknown as PageFake).__noterFake.setWorld(w), world);
    },
    failNext: (cmd, code, detail = null) =>
      page.evaluate(([c, k, d]) => void (globalThis as unknown as PageFake).__noterFake.failNext(c, k, d), [cmd, code, detail] as const),
    push: (cmd, body) => page.evaluate(([c, b]) => void (globalThis as unknown as PageFake).__noterFake.push(c, b), [cmd, body] as const),
    // the fake engages a hold when its download reaches the percent (800 ms in): wait for that, then release it
    releaseDownload: () =>
      page.waitForFunction(() => {
        const cores = [...((globalThis as unknown as { __noterCores?: Set<{ heldDownload: unknown; releaseDownload(): void }> }).__noterCores ?? [])];
        const held = cores.filter((core) => core.heldDownload);
        held.forEach((core) => core.releaseDownload());
        return held.length > 0;
      }).then(() => undefined),
    holdNextSelfTest: () => page.evaluate(() => { (globalThis as unknown as PageFake).__noterFake.holdSelfTest = true; }),
    captureStart: async () => { throw new Error("the fake core does not start native capture in E2E steering"); },
    captureStop: async () => {},
    engineFact: async () => false,
  };
}

/**
 * Open `index.html?window=<label>` with the selected core (NOTER_CORE) steered by `plan`, and
 * return the controls a story uses while the window is open.
 */
export async function openWindow(page: Page, label: WindowLabel | string, plan: CorePlan = {}): Promise<Steer> {
  if (plan.fixedClock) await page.clock.setFixedTime(fixture.now);
  let steer: Steer;
  if (process.env.NOTER_CORE === "stdio") {
    steer = await connectRealCore(page, label, plan);
  } else {
    const { world, externalGrantTokenForPage: _tokenForPage, ...wire } = plan;
    if (world) await page.exposeFunction("__noterSeed", (w: World) => (world(w), w));
    await page.addInitScript((p) => Object.assign(globalThis, { __noterPlan: p }), wire);
    await page.route(/\/src\/core\/fake\/fake-core\.ts(\?.*)?$/, async (route) => {
      const response = await route.fetch();
      await route.fulfill({ response, body: (await response.text()) + HOOK });
    });
    steer = fakeSteer(page);
  }
  pageSteers.set(page, steer);
  await page.goto(`/?window=${label}`);
  return steer;
}

/** A second WebView for a story that crosses from main to Settings. Both see the same events and records. */
export async function settingsCompanion(main: Page): Promise<Page> {
  const opened = main.waitForEvent("popup");
  await main.evaluate(() => { window.open("about:blank"); });
  const page = await opened;
  const core = realCores.get(main);
  if (core) {
    await connectRealCore(page, "settings", {}, core);
  } else {
    // Construct the settings-labelled fake in the opener's realm, where FakeCore keeps its shared-world listeners.
    await page.route(/\/src\/core\/fake\/fake-core\.ts(\?.*)?$/, async (route) => {
      const response = await route.fetch();
      const share = `
;{
  const main = window.opener.__noterFake;
  const settings = new main.constructor({ window: "settings", world: main.world });
  FakeCore.prototype.invoke = settings.invoke.bind(settings);
  FakeCore.prototype.listen = settings.listen.bind(settings);
}`;
      await route.fulfill({ response, body: (await response.text()) + share });
    });
  }
  await page.goto("/?window=settings");
  await expect(page.getByRole("option", { name: "Repositories" })).toBeVisible();
  return page;
}

/** The page has its core (the fake or the Tauri bridge) to call. */
export const coreReady = (page: Page) => page.waitForFunction(() => "__noterFake" in globalThis || "__TAURI_INTERNALS__" in globalThis);

/** Wheel the transcript `log` up until `row` is in view: Linux Chromium animates a wheel scroll and the log's row-height
 *  correction cuts it short (CI), so one wheel may not get there. */
export async function wheelUpTo(log: Locator, row: Locator) {
  await log.hover();
  await expect(async () => {
    await log.page().mouse.wheel(0, -20_000);
    await expect(row).toBeInViewport({ timeout: 500 });
  }).toPass({ timeout: 10_000 });
}

/** Every command and event subscription the window made, in order. */
export function calls(page: Page): Promise<Call[]> {
  return page.evaluate(() => (globalThis as unknown as { __noterCalls?: Call[] }).__noterCalls ?? []);
}

/** Console errors and uncaught exceptions of the page, collected from now on. */
export function pageErrors(page: Page): string[] {
  const errors: string[] = [];
  page.on("console", (m) => m.type() === "error" && errors.push(m.text()));
  page.on("pageerror", (e) => errors.push(e.message));
  return errors;
}
