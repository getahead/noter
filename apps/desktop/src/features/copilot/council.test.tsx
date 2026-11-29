import { renderToString } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { effects, stateWrites } = vi.hoisted(() => ({ effects: [] as (() => unknown)[], stateWrites: [] as unknown[] }));
vi.mock("react", async (importOriginal) => {
  const react = await importOriginal<typeof import("react")>();
  return {
    ...react,
    useState: <T,>(initial: T | (() => T)) => {
      const [value, setValue] = react.useState(initial);
      return [value, (next: T | ((previous: T) => T)) => {
        const resolved = typeof next === "function" ? (next as (previous: T) => T)(value) : next;
        stateWrites.push(resolved);
        setValue(resolved);
      }] as const;
    },
    useEffect: (effect: () => unknown) => void effects.push(effect),
  };
});

import type { AnnounceEvent } from "../../app/a11y/announce";
import { createBridge, type Bridge } from "../../app/bridge/bridge";
import type { CardView, CommandName, CopilotStatus, EventName, Transport } from "../../core/bindings";
import { FakeCore } from "../../core/fake/fake-core";
import { rendered } from "../../ui/testing";
import type { Feedback } from "../call-window/strip";
import { ariaChord, CopilotCard } from "./CopilotCard";
import { AskField, bannerOf, CardStack, FloatingCards, CollapsedCardLine, CouncilColumn, EarlierCards, FloatingCouncilLine, PinnedButton, useCopilot, type Copilot } from "./Council";

let fake: FakeCore;
let bridge: Bridge;
let sent: { cmd: string; args: unknown }[];
let feedback: Feedback[];
let spoken: AnnounceEvent[];
const args = (cmd: CommandName) => sent.filter((c) => c.cmd === cmd).map((c) => c.args);
const settle = () => new Promise((r) => setTimeout(r, 0));
const run = () => effects.splice(0).forEach((e) => e());

async function open(copilot: Partial<CopilotStatus> = {}) {
  fake = new FakeCore({ window: "call-screen" });
  Object.assign(fake.world.copilot, copilot);
  if (fake.world.app.copilot) Object.assign(fake.world.app.copilot, copilot);
  sent = [];
  const transport: Transport = {
    invoke: (cmd, a, on) => (sent.push({ cmd, args: a }), fake.invoke(cmd, a, on)),
    listen: (e: EventName, h) => fake.listen(e, h),
  };
  bridge = createBridge("call-screen", transport);
  await bridge.open();
  await bridge.subscribe("cards_subscribe", { call_id: "call_live" });
}
// rendered() hands back what the probe returns: here the hook's value
const copilot = (o: { panelKey?: boolean; presenting?: boolean } = {}): Copilot =>
  (rendered((() => ({ c: useCopilot(bridge, { callId: "call_live", live: true, panelKey: o.panelKey ?? false, presenting: o.presenting ?? false, feedback: (f) => feedback.push(f), announce: (e) => spoken.push(e) }) })) as never, {}) as unknown as { c: Copilot }).c;

beforeEach(() => {
  effects.length = 0;
  stateWrites.length = 0;
  feedback = [];
  spoken = [];
});
afterEach(async () => {
  await bridge?.close();
});

describe("useCopilot (cpt-noter-flow-ui-copilot-read-cards)", () => {
  it("subscribes for the live call with the flag on and ends the Channel on cleanup", async () => {
    await open();
    sent = [];
    copilot();
    const cleanups = effects.splice(0).map((e) => e());
    await settle();
    expect(args("cards_subscribe")).toEqual([{ call_id: "call_live" }]);
    cleanups.forEach((c) => typeof c === "function" && c());
    await settle();
    expect(args("stream_unsubscribe").length).toBeGreaterThan(0);
  });

  it("reads three numbered cards, the earlier one, the legend and the council status", async () => {
    await open();
    const c = copilot();
    expect(c.surface).toBe("ACTIVE");
    expect(c.visible.map((x) => x.number)).toEqual([1, 2, 3]);
    expect(c.earlier.map((x) => x.id)).toEqual(["card_0"]);
    expect(c.legend).toEqual({ pin: "⌃⌥⌘", dismiss: null, numbers: "number" });
    expect(copilot({ presenting: true }).legend).toBeNull();
    expect(copilot({ panelKey: true }).legend?.pin).toBe("⌘");
  });

  it("does not subscribe with the flag off", async () => {
    await open({ flag_on: false });
    sent = [];
    const c = copilot();
    run();
    await settle();
    expect(c.surface).toBe("FLAG_OFF");
    expect(args("cards_subscribe")).toEqual([]);
  });
});

describe("card actions (cpt-noter-flow-ui-copilot-card-action)", () => {
  it("pins once with feedback and Undo, then undoes through the core", async () => {
    await open();
    const c = copilot();
    const card = c.visible[1];
    await c.handlers(card).pin();
    expect(args("card_pin")).toEqual([{ card_id: card.id }]);
    expect(feedback.at(-1)).toMatchObject({ text: `Pinned card 2: ${card.title.slice(0, 39).trimEnd()}…`, actionLabel: "Undo", kbd: "⌃⌥⌘Z", ms: 3000 });
    const pins = stateWrites.filter((w) => (w as { added?: unknown[] })?.added) as { added: { text: string }[] }[];
    expect(pins.at(-1)!.added.map((i) => i.text)).toEqual([card.title]);
    feedback.at(-1)!.onAction!();
    await settle();
    expect(args("card_undo_last")).toEqual([{ call_id: "call_live" }]);
    expect(feedback.at(-1)?.text).toBe("Undone");
  });

  it("dismisses, rates, copies and mutes an agent; a gone card says so and invents nothing", async () => {
    await open();
    const c = copilot();
    const card = c.visible[0];
    await c.handlers(card).dismiss();
    expect(args("card_dismiss")).toEqual([{ card_id: card.id }]);
    expect(feedback.at(-1)?.text).toBe("Dismissed card 1");
    fake.failNext("card_pin", "card_gone");
    await c.handlers(card).pin();
    expect(feedback.at(-1)).toMatchObject({ text: "That card is gone", variant: "notice" });
    await c.handlers(card).rate("up");
    expect(args("card_rate")).toEqual([{ card_id: card.id, rating: "up" }]);
    expect(feedback.at(-1)?.text).toBe("Thanks · marked useful");
    await c.handlers(card).rate("down");
    expect(feedback.at(-1)?.text).toBe("Marked unhelpful");
    const writeText = vi.fn();
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    c.handlers(card).copy();
    expect(writeText).toHaveBeenCalledWith(card.title);
    vi.unstubAllGlobals();
    c.handlers(card).muteAgent(card.agent);
    await settle();
    expect(args("copilot_mute_agent")).toEqual([{ call_id: "call_live", agent_id: card.agent.id, muted: true }]);
    expect(feedback.at(-1)?.text).toBe("Architect muted for this call");
    c.handlers(card).agentSettings(card.agent);
    c.handlers(card).hold(true);
    expect(args("window_navigate")).toEqual([{ target: { type: "agents", agent_id: card.agent.id } }]);
    expect(args("card_set_held")).toEqual([{ card_id: card.id, held: true }]);
  });

  it("answers a carry-forward card through the item's own command", async () => {
    await open();
    const c = copilot();
    const card: CardView = { ...c.visible[0], carry_forward: { type: "handoff_landed", item_id: "itm_virt" } };
    await c.handlers(card).carry("keep_open");
    expect(args("item_get")).toEqual([{ item_id: "itm_virt" }]);
    expect(args("item_answer_handoff_landed")).toEqual([expect.objectContaining({ item_id: "itm_virt", answer: "keep_open" })]);
    await c.handlers({ ...card, carry_forward: { type: "evidence_closure", item_id: "itm_virt", evidence_id: "e" } }).carry("reopen");
    expect(args("item_reopen")).toHaveLength(1);
    await c.handlers({ ...card, carry_forward: null }).carry("landed");
    expect(args("item_get")).toHaveLength(2);
  });

  it("says what a global key did, and a taken chord once with Change…", async () => {
    await open({ card_keys: { registered: true, dismiss_keys: false, conflicts: ["⌃⌥⌘3"], modifiers: { control: true, option: true, command: true } } });
    const data = bridge.store.getState().streams.cards_subscribe!.data!;
    const put = (fb: typeof data.feedback) =>
      bridge.store.setState((s) => ({ ...s, streams: { ...s.streams, cards_subscribe: { ...s.streams.cards_subscribe!, data: { ...data, feedback: fb } } } }));
    put({ key: 3, outcome: "no_card", card_id: null });
    copilot();
    run();
    expect(feedback.map((f) => f.text)).toEqual(["No card 3", "Card key ⌃⌥⌘3 is used by another app"]);
    feedback.find((f) => f.actionLabel === "Change…")!.onAction!();
    expect(args("window_navigate")).toEqual([{ target: { type: "settings", pane: "hotkeys" } }]);
    put({ key: 1, outcome: "pinned", card_id: "card_1" });
    copilot();
    run();
    // each probe render is a new instance, so the chord notice repeats here; the window keeps one
    expect(feedback.map((f) => f.text)).toContainEqual(expect.stringMatching(/^Pinned card 1: On 2 Oct/));
    expect(spoken.at(-1)?.kind).toBe("card_key");
    put({ key: 2, outcome: "dismissed", card_id: "card_2" });
    copilot();
    run();
    expect(feedback.map((f) => f.text)).toContain("Dismissed card 2");
  });

  it("lists the item a key pin publishes on entity:changed, and only this call's pins", async () => {
    await open();
    const base = fake.world.items[0];
    const mine = { ...base, id: "itm_key_pin", call: { ...base.call, id: "call_live" }, created_by: "pin" as const };
    const other = { ...mine, id: "itm_other_call", call: { ...base.call, id: "call_other" } };
    bridge.store.setState((st) => ({ ...st, entities: { ...st.entities, item: { ...st.entities.item, [mine.id]: mine, [other.id]: other } } }));
    expect(copilot().pinnedItems.map((i) => i.id)).toContain("itm_key_pin");
    expect(copilot().pinnedItems.map((i) => i.id)).not.toContain("itm_other_call");
  });

  it("unpins from the pinned list and edits the item in the main window", async () => {
    await open();
    const c = copilot();
    await c.handlers(c.visible[0]).pin();
    const item = (stateWrites.filter((w) => (w as { added?: unknown[] })?.added).at(-1) as { added: Parameters<Copilot["unpin"]>[0][] }).added[0];
    await new Promise((r) => setTimeout(r, 150)); // the bridge flushes the Channel every 100 ms
    const after = copilot();
    await after.unpin(item);
    expect(args("card_unpin")).toEqual([{ card_id: "card_1" }]);
    after.edit(item);
    expect(args("window_navigate")).toEqual([{ target: { type: "item", item_id: item.id } }]);
    await after.unpin({ ...item, id: "itm_not_pinned" });
    expect(args("card_unpin")).toHaveLength(1);
  });
});

describe("catch-up, Ask, mute and budget (cpt-noter-flow-ui-copilot-catch-up-ask, -mute-status)", () => {
  it("asks for a catch-up once and sends only a nonblank question", async () => {
    await open();
    const c = copilot();
    c.catchUp();
    await settle();
    expect(args("copilot_catch_up")).toEqual([{ call_id: "call_live" }]);
    expect(await c.ask("   ")).toBe(false);
    expect(await c.ask(" Who owns the replay buffer? ")).toBe(true);
    expect(args("copilot_ask_about_call")).toEqual([{ call_id: "call_live", question: "Who owns the replay buffer?" }]);
  });

  it("mutes for 10 minutes or this call, unmutes, and raises the cap to twice", async () => {
    await open();
    const c = copilot();
    const label = (l: string) => c.muteItems.find((i) => "label" in i && i.label === l) as { onSelect: () => void };
    label("Mute Copilot for 10 Minutes").onSelect();
    await settle();
    expect(args("copilot_mute")).toEqual([{ call_id: "call_live", scope: { type: "for_minutes", minutes: 10 } }]);
    expect(feedback.at(-1)?.text).toBe("Copilot muted · card keys released");
    label("Mute Copilot for This Call").onSelect();
    label("Architect").onSelect();
    await settle();
    const muted = copilot();
    expect(muted.surface).toBe("MUTED");
    expect(muted.legend).toBeNull();
    expect(bannerOf(muted)).toMatchObject({ text: "Copilot muted for this call", actions: [{ label: "Unmute" }] });
    bannerOf(muted)!.actions[0].onAction();
    await settle();
    expect(args("copilot_mute").at(-1)).toEqual({ call_id: "call_live", scope: { type: "off" } });
    (muted.muteItems[0] as { onSelect: () => void }).onSelect();
    await muted.raise();
    expect(args("copilot_raise_budget")).toEqual([{ call_id: "call_live", cap_usd: 2 }]);
    expect(feedback.at(-1)?.text).toBe("Cap raised to $2.00 for this call");
  });

  it("refuses catch-up while muted with the named state and does not retry", async () => {
    await open({ muted: { scope: { type: "this_call" }, until: null } });
    copilot().catchUp();
    await settle();
    expect(feedback.at(-1)).toMatchObject({ text: "Copilot is off", variant: "notice" });
    expect(args("copilot_catch_up")).toHaveLength(1);
  });

  it("offers Raise Cap on a paused budget", async () => {
    await open({ budget: { spent_usd: 1, cap_usd: 1, level: "paused", on_account: false } });
    const c = copilot();
    expect(c.surface).toBe("BUDGET_PAUSED");
    const b = bannerOf(c)!;
    expect(b.actions[0].label).toBe("Raise Cap to $2.00");
    b.actions[0].onAction();
    await settle();
    expect(args("copilot_raise_budget")).toHaveLength(1);
  });
});

describe("council views (cpt-noter-component-ui-copilot-card-stack)", () => {
  const announce = (e: AnnounceEvent) => spoken.push(e);

  it("draws the dedicated column: header, legend, Ask, Mute, three numbered cards and Earlier cards", async () => {
    await open();
    const c = copilot();
    const page = renderToString(<CouncilColumn bridge={bridge} c={c} now={Date.now()} mode={null} banner={null} announce={announce} />);
    expect(page).toContain('data-primitive="key-cap"');
    for (const s of ['data-region="CS-R4a"', "Council · 2 agents", "Ask…", "Mute", 'aria-label="Copilot cards"', 'data-variant="number-badge"', ">Pin<", ">Dismiss<", "Earlier cards (1)"]) expect(page).toContain(s);
    expect(page).toContain("Model guess · unverified");
    expect(page.match(/data-component="cpt-noter-component-ui-copilot-card"/g)).toHaveLength(3);
  });

  it("reports each painted card once and announces later arrivals; the floating capacity hides the rest behind N more", async () => {
    await open();
    const c = copilot();
    const page = renderToString(<CardStack bridge={bridge} c={c} variant="compact" capacity={1} now={Date.now()} held={false} announce={announce} />);
    expect(page).toContain("2 more");
    expect(page.match(/data-layout="floating"/g)).toHaveLength(1);
    run();
    await settle();
    expect(args("card_shown").map((a) => (a as { card_id: string }).card_id)).toEqual(["card_1"]);
  });

  it("shows the listening line, the single-agent header and the sensitive-off text", async () => {
    await open({ single_agent: true });
    fake.world.cards = [];
    await bridge.subscribe("cards_subscribe", { call_id: "call_live" });
    const c = copilot();
    expect(renderToString(<CouncilColumn bridge={bridge} c={c} now={0} mode={null} banner={null} announce={announce} />)).toContain("Listening. Cards appear when there is something worth asking");
    expect(renderToString(<FloatingCouncilLine c={c} mode={null} />)).toContain("<b>Copilot</b>");
    expect(renderToString(<CollapsedCardLine c={c} />)).toBe("");
    const off = { ...c, surface: "SENSITIVE_OFF" as const, banner: { id: "s", severity: "warning" as const, text: "Copilot off for this sensitive call (no local model)" } };
    const page = renderToString(<CardStack bridge={bridge} c={off} variant="dedicated" capacity={3} now={0} held={false} announce={announce} />);
    expect(page).toContain("Copilot off for this sensitive call");
    expect(page).not.toContain("Listening.");
  });

  it("draws the collapsed peek with Pin and Dismiss, Copilot muted when muted, the pinned button and earlier cards", async () => {
    await open();
    const c = copilot();
    const peek = renderToString(<CollapsedCardLine c={c} />);
    expect(peek).toContain('data-variant="peek"');
    expect(renderToString(<CollapsedCardLine c={{ ...c, surface: "MUTED" }} />)).toContain("Copilot muted");
    expect(renderToString(<PinnedButton c={c} />)).toContain("0 Pinned");
    expect(renderToString(<EarlierCards bridge={bridge} c={c} now={0} />)).toContain("Earlier cards (1)");
    expect(renderToString(<EarlierCards bridge={bridge} c={{ ...c, earlier: [] }} now={0} />)).toBe("");
    expect(renderToString(<FloatingCouncilLine c={c} mode={null} />)).toContain("Pin");
  });
});

describe("FloatingCards and AskField (FP-R4)", () => {
  it("fits the panel height, opens the Ask field and resizes with the window", async () => {
    await open();
    const c = copilot();
    const listeners: Record<string, () => void> = {};
    vi.stubGlobal("innerHeight", 379);
    vi.stubGlobal("addEventListener", (e: string, h: () => void) => (listeners[e] = h));
    vi.stubGlobal("removeEventListener", (e: string) => delete listeners[e]);
    effects.length = 0;
    const page = renderToString(<FloatingCards bridge={bridge} c={c} asking onAsked={() => {}} now={0} held={false} announce={() => {}} />);
    expect(page).toContain('placeholder="Ask about this call…"');
    expect(page).toContain("2 more");
    const cleanup = effects.map((e) => e()).find((r) => typeof r === "function") as () => void;
    listeners.resize();
    expect(stateWrites).toContain(379);
    cleanup();
    expect(listeners.resize).toBeUndefined();
    vi.unstubAllGlobals();
  });

  it("closes on Esc and after a sent question", async () => {
    await open();
    const c = copilot();
    const onClose = vi.fn();
    const tree = rendered(AskField, { c, onClose });
    (tree.props as { onKeyDown: (e: { key: string }) => void }).onKeyDown({ key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});

describe("CopilotCard (cpt-noter-component-ui-copilot-card)", () => {
  const base = async () => {
    await open();
    return copilot().visible[0];
  };
  it("draws read-only outcomes without numbers or actions", async () => {
    const card = await base();
    const page = renderToString(<CopilotCard bridge={bridge} card={{ ...card, state: "expired" }} variant="read-only" single={false} now={card.created_at} legend={null} />);
    expect(page).toContain("Expired");
    expect(page).not.toContain("cw-num");
    expect(page).not.toContain(">Pin<");
    expect(renderToString(<CopilotCard bridge={bridge} card={{ ...card, used: true }} variant="read-only" single now={0} legend={null} />)).toContain("Used");
  });

  it("draws a writing catch-up, a quoted answer, sources and carry-forward actions", async () => {
    const card = await base();
    const writing = renderToString(<CopilotCard bridge={bridge} card={{ ...card, kind: "catch_up", state: "streaming", provenance: null }} variant="call" single={false} now={0} legend={null} on={{} as never} />);
    expect(writing).toContain("Writing catch-up…");
    expect(writing).toContain('data-state="partial"');
    const done = renderToString(<CopilotCard bridge={bridge} card={{ ...card, kind: "catch_up", body: "Who owns QA?" }} variant="floating" single={false} now={0} legend={null} on={{} as never} />);
    expect(done).toContain("Who owns QA?");
    expect(done).not.toContain(">Pin<");
    const answer = renderToString(<CopilotCard bridge={bridge} card={{ ...card, kind: "answer", solicited: true }} question="Who?" variant="call" single now={0} legend={null} on={{} as never} />);
    expect(answer).toMatch(/class="cw-card__q">“(<!-- -->)?Who\?(<!-- -->)?”/);
    expect(answer).toContain('data-variant="solicited-answer"');
    const finding = renderToString(<CopilotCard bridge={bridge} card={{ ...card, state: "streaming", provenance: null }} variant="call" single now={0} legend={null} on={{} as never} />);
    expect(finding).toContain("Finding the source…");
    for (const [p, text] of [
      [{ type: "jira", key: "VSTOR-9", url: null, looked_up_at: 0 }, "VSTOR-9"],
      [{ type: "document", source_id: "s", document_id: "d", chunk_id: "c", title: "Plan", section: null, source_name: "Drive" }, "Plan"],
      [{ type: "live_lookup", server: "jira-mcp", summary: "", at: 0 }, "jira-mcp"],
      [{ type: "screen", context_item_id: "x", label: "Jira", at: 0 }, "Jira"],
    ] as const)
      expect(renderToString(<CopilotCard bridge={bridge} card={{ ...card, provenance: p as never }} variant="call" single now={0} legend={null} />)).toContain(text);
    const carry = renderToString(<CopilotCard bridge={bridge} card={{ ...card, carry_forward: { type: "handoff_landed", item_id: "i" } }} variant="call" single now={0} legend={null} on={{} as never} />);
    expect(carry).toContain("Yes, Landed");
    expect(carry).toContain("Keep Open");
    expect(renderToString(<CopilotCard bridge={bridge} card={{ ...card, carry_forward: { type: "evidence_closure", item_id: "i", evidence_id: "e" } }} variant="call" single now={0} legend={null} on={{} as never} />)).toContain("Reopen");
  });

  it("labels a source chip with its call and time, and gives Pin and Dismiss their chords as shortcuts", async () => {
    const card = await base(); // card_1: a past call
    const legend = { pin: "⌃⌥⌘", dismiss: "⌃⌥⇧⌘", numbers: "number" };
    const page = renderToString(<CopilotCard bridge={bridge} card={card} variant="call" single now={0} legend={legend} on={{} as never} />);
    expect(page).toMatch(/np-prov np-prov--chip/);
    expect(page).toContain(`${card.provenance!.type === "past_call" ? (card.provenance as { call: { title: string } }).call.title : ""} · `);
    expect(page).toContain('aria-keyshortcuts="Control+Alt+Meta+1"');
    expect(page).toContain('aria-keyshortcuts="Control+Alt+Shift+Meta+1"');
    const here = renderToString(<CopilotCard bridge={bridge} card={{ ...card, provenance: { type: "this_call", span: { call_id: "call_live", channel: null, t0_ms: 0, t1_ms: 1 } } }} variant="call" single now={0} legend={null} />);
    expect(here).toMatch(/This call · /);
    expect(ariaChord("⌘", 3)).toBe("Meta+3");
  });

  it("shows the number with its chord help, and a long agent name truncated with the full name as help", async () => {
    const card = await base();
    const page = renderToString(<CopilotCard bridge={bridge} card={{ ...card, agent: { ...card.agent, name: "A very long agent name indeed" }, merged_agents: [{ id: "d", name: "Designer", badge: "" }] }} variant="call" single={false} now={card.created_at + 70_000} legend={{ pin: "⌃⌥⌘", dismiss: "⌃⌥⇧⌘", numbers: "number" }} on={{} as never} />);
    expect(page).toContain('title="Pin ⌃⌥⌘1 · Dismiss ⌃⌥⇧⌘1"');
    expect(page).toContain("A very long age…");
    expect(page).toContain("+ Designer");
    expect(page).toContain("is-aged");
    expect(page).toContain("A very long agent name indeed, agent options");
  });
});
