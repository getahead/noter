import { describe, expect, it } from "vitest";

import type { CardView, CopilotStatus } from "../../core/bindings";
import worldJson from "../../../../../contracts/fixtures/world.json";
import { admit, arrivalText, budgetText, cardAge, cardLabel, cardLegend, copilotBanner, copilotSurface, floatingCapacity, newest, offReason, raisedCap, retryAt } from "./model";

const base = worldJson.copilot as unknown as CopilotStatus;
const status = (o: Partial<CopilotStatus> = {}): CopilotStatus => ({ ...base, ...o });
const card = (id: string, o: Partial<CardView> = {}) => ({ ...(worldJson.cards[0] as unknown as CardView), id, ...o });
const keys = { command: true, control: true, option: true };

describe("copilot surface", () => {
  it("names flag off, muted, sensitive off, no runtime, budget, active and listening, in that order", () => {
    expect(copilotSurface(null, null, 3)).toBe("FLAG_OFF");
    expect(copilotSurface(status({ flag_on: false }), null, 3)).toBe("FLAG_OFF");
    expect(copilotSurface(status(), "flag_off", 3)).toBe("FLAG_OFF");
    const muted = status({ muted: { scope: { type: "this_call" }, until: null } });
    expect(copilotSurface(muted, "sensitive_no_local_model", 3)).toBe("MUTED");
    expect(copilotSurface(status(), "sensitive_no_local_model", 3)).toBe("SENSITIVE_OFF");
    expect(copilotSurface(status(), "no_runtime", 0)).toBe("NO_RUNTIME");
    expect(copilotSurface(status({ budget: { ...base.budget, level: "paused" } }), null, 2)).toBe("BUDGET_PAUSED");
    expect(copilotSurface(status(), null, 1)).toBe("ACTIVE");
    expect(copilotSurface(status(), null, 0)).toBe("LISTENING");
  });

  it("reads this call's copilot_off reason and keeps the newer status", () => {
    expect(offReason([{ type: "copilot_off", call_id: "c", reason: "no_runtime" }], "c")).toBe("no_runtime");
    expect(offReason([{ type: "copilot_off", call_id: "other", reason: "no_runtime" }], "c")).toBeNull();
    expect(newest(status({ version: 3 }), status({ version: 2 }))?.version).toBe(3);
    expect(newest(null, status({ version: 2 }))?.version).toBe(2);
    expect(newest(status({ version: 2 }), null)?.version).toBe(2);
  });
});

describe("copilot banner", () => {
  it("says the mute scope with Unmute, the budget with Raise Cap, and the off and fallback states", () => {
    const now = 1_000_000;
    const timed = status({ muted: { scope: { type: "for_minutes", minutes: 10 }, until: now + 9.5 * 60_000 } });
    expect(copilotBanner("MUTED", timed, now)).toMatchObject({ text: "Copilot muted for 10 min", action: "unmute", severity: "info" });
    expect(copilotBanner("MUTED", status({ muted: { scope: { type: "this_call" }, until: null } }), now)?.text).toBe("Copilot muted for this call");
    expect(copilotBanner("MUTED", status({ muted: { scope: { type: "call_type", call_type: "planning" }, until: null } }), now)?.text).toBe("Copilot muted for calls of this type");
    expect(copilotBanner("BUDGET_PAUSED", status(), now)).toMatchObject({ text: "Copilot paused: budget", action: "raise" });
    expect(copilotBanner("SENSITIVE_OFF", status(), now)?.text).toBe("Copilot off for this sensitive call (no local model)");
    expect(copilotBanner("NO_RUNTIME", status(), now)?.severity).toBe("warning");
    expect(copilotBanner("LISTENING", status({ mode: "switched_to_local" }), now)?.text).toBe("Switched to local");
    expect(copilotBanner("LISTENING", status({ mode: "switched_to_local" }), now, now + 10 * 60_000)?.text).toBe("Switched to local · trying Claude again in 10 min");
    expect(copilotBanner("LISTENING", status({ mode: "switched_to_local" }), now, now + 1_000)?.text).toBe("Switched to local · trying Claude again in 1 min"); // never 0
    expect(copilotBanner("LISTENING", status(), now)).toBeNull();
    expect(copilotBanner("LISTENING", null, now)).toBeNull();
  });

  it("formats spend and cap as currency, warns near the cap, and offers twice the cap", () => {
    expect(budgetText(status())).toEqual({ text: "$0.31 of $1.00", warn: false });
    expect(budgetText(status({ budget: { ...base.budget, level: "near" } }))?.warn).toBe(true);
    expect(budgetText(status({ budget: { ...base.budget, on_account: true } }))).toBeNull();
    expect(raisedCap(status())).toBe(2);
    expect(raisedCap(status({ budget: { ...base.budget, cap_usd: null } }))).toBe(1);
  });
});

describe("card legend", () => {
  it("derives chords from the status' card keys and drops the numbers another app holds", () => {
    expect(cardLegend(status(), "ACTIVE", false, false)).toEqual({ pin: "⌃⌥⌘", dismiss: null, numbers: "number" });
    expect(cardLegend(status({ card_keys: { registered: true, dismiss_keys: true, conflicts: ["⌃⌥⌘3"], modifiers: keys } }), "ACTIVE", false, false)).toEqual({ pin: "⌃⌥⌘", dismiss: "⌃⌥⇧⌘", numbers: "1–2" });
    expect(cardLegend(status({ card_keys: { registered: true, dismiss_keys: false, conflicts: ["⌃⌥⌘2"], modifiers: keys } }), "ACTIVE", false, false)?.numbers).toBe("1, 3");
    expect(cardLegend(status({ card_keys: { registered: true, dismiss_keys: false, conflicts: ["⌃⌥⌘1", "⌃⌥⌘2"], modifiers: keys } }), "ACTIVE", false, false)?.numbers).toBe("3");
    expect(cardLegend(status(), "LISTENING", true, false)).toEqual({ pin: "⌘", dismiss: "⇧⌘", numbers: "number" });
  });

  it("is hidden when the keys are released: muted, presenting, unregistered or all taken", () => {
    expect(cardLegend(status(), "MUTED", false, false)).toBeNull();
    expect(cardLegend(status(), "ACTIVE", false, true)).toBeNull();
    expect(cardLegend(status({ card_keys: { registered: false, dismiss_keys: false, conflicts: [], modifiers: keys } }), "ACTIVE", false, false)).toBeNull();
    expect(cardLegend(status({ card_keys: { registered: true, dismiss_keys: false, conflicts: ["a1", "a2", "a3"], modifiers: keys } }), "ACTIVE", false, false)).toBeNull();
    expect(cardLegend(status({ card_keys: { ...base.card_keys, modifiers: { control: false, option: true, command: true } } }), "ACTIVE", false, false)?.pin).toBe("⌥⌘");
  });
});

describe("cards", () => {
  it("fits 1, 2 or 3 cards by floating height", () => {
    expect([379, 380, 599, 600].map(floatingCapacity)).toEqual([1, 2, 2, 3]);
  });

  it("ages a card: now, seconds, then minutes and secondary from 60 s", () => {
    expect(cardAge(0, 5_000)).toEqual({ text: "now", aged: false });
    expect(cardAge(0, 45_000)).toEqual({ text: "45 s", aged: false });
    expect(cardAge(0, 61_000)).toEqual({ text: "1 min", aged: true });
    expect(cardAge(10_000, 0).text).toBe("now");
  });

  it("holds the shown cards and queues unsolicited arrivals; a solicited card goes on top at once", () => {
    const a = card("a"), b = card("b"), asked = card("q", { solicited: true });
    expect(admit([b, a], new Set(["a"]), false)).toEqual({ cards: [b, a], waiting: 0 });
    expect(admit([b, a], null, true)).toEqual({ cards: [b, a], waiting: 0 });
    expect(admit([asked, b, a], new Set(["a"]), true)).toEqual({ cards: [asked, a], waiting: 1 });
  });

  it("names and announces a card by type, agent and first sentence up to 100 characters", () => {
    const c = card("a", { kind: "context", title: "First one. Second one." });
    expect(cardLabel(c, "now")).toBe(`Context from ${c.agent.name}, now: First one. Second one.`);
    expect(arrivalText(c)).toBe(`Context from ${c.agent.name}: First one.`);
    expect(arrivalText(card("b", { kind: "catch_up", title: "x".repeat(150) }))).toMatch(/: x{99}…$/);
  });
});

describe("retry time of a local fallback", () => {
  it("is the degraded state's retry_at for this call, or null", () => {
    const local = { type: "switched_to_local" as const, call_id: "call_live", reason: "rate_limited" as const, retry_at: 99 };
    expect(retryAt([local], "call_live")).toBe(99);
    expect(retryAt([{ ...local, call_id: null }], "call_live")).toBe(99); // a fallback the core reports for no call in particular
    expect(retryAt([{ ...local, call_id: "other" }], "call_live")).toBeNull();
    expect(retryAt([{ ...local, retry_at: null }], "call_live")).toBeNull();
    expect(retryAt([], "call_live")).toBeNull();
  });
});
