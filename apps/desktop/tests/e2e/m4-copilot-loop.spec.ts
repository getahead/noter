// M4 — Copilot loop on the call screen (DESIGN.md › Call screen and Menu bar stories,
// docs/features/core/core-copilot.md › Acceptance criteria, docs/TEST-PLAN.md › M4). One test per story
// path, at the contract, so each passes against the real core (`NOTER_CORE=stdio`): the card stream
// (snapshot then stream), the card commands, `copilot:status` and the card keys as the native host
// presses them (`scenario.cardKey`). What the call screen draws is m4-copilot-ui.spec.ts; that the call
// app keeps focus and the Mute Copilot menu are XCUITest's (test_cpt_noter_seq_call_screen_pin_card…,
// test_cpt_noter_seq_menu_bar_mute_copilot…).
import { mock } from "node:test";
import type { CardMsg, CardsSnapshot, CardView, CopilotStatus } from "../../src/core/bindings";
import { ok, refused, until } from "../support/results";
import * as W from "../support/world-presets";
import type { Scenario } from "../support/scenario";
import { expect, given, test, versionsGrow } from "./support/fixtures";

const live = { call_id: W.LIVE_CALL };

/** The call screen's card stream: the snapshot, then every message after it. */
async function stream(s: Scenario) {
  const msgs: CardMsg[] = [];
  const snap: CardsSnapshot = ok(await s.core("call-screen").cardsSubscribe(live, (m) => msgs.push(m as CardMsg)));
  expect(snap.subscription_id).not.toBeNull(); // the call is live: snapshot then stream
  const events = () => msgs.map((m) => m.event);
  const next = <T>(probe: (event: CardMsg["event"]) => T | undefined | false, what: string) =>
    until(() => events().map(probe).find((value) => value !== undefined && value !== false), what);
  return { snap, events, next };
}
/** A council answer the real core's scripted runtime gives its next tick (copilot-loop's harness); it cites the trigger line. */
const candidate = (kind: "catch_up" | "answer", title: string, evidence = ["trigger"]) => ({
  agent: "agt_architect", kind, title, body: null, source: "this_call", evidence_segment_ids: evidence, evidence_chunk_ids: [], jira_key: null, confidence: 0.9, reason: "asked", lang: "en",
});
const CATCH_UP = candidate("catch_up", "Being asked now: who owns the drawer width?");
const ANSWER = candidate("answer", "Dmitri owns the drawer width", ["seg_live_008"]);
const numbered = (snap: CardsSnapshot, n: number): CardView => snap.visible.find((c) => c.number === n)!;
const resubscribe = (s: Scenario) => s.core("call-screen").cardsSubscribe(live, () => {}).then(ok);
const status = async (s: Scenario): Promise<CopilotStatus> => (await resubscribe(s)).status;

test.describe("cpt-noter-seq-call-screen-pin-card", () => {
  test("happy path: ⌃⌥⌘2 pins card 2 without the panel — Pinned card 2 feedback, an accepted item, Undo within 30 s", async ({ scenario }) => {
    const cards = await stream(scenario);
    expect(cards.snap.status.card_keys.registered).toBe(true); // the key legend: pin with ⌃⌥⌘ and the number
    const two = numbered(cards.snap, 2);

    expect(await scenario.cardKey(W.LIVE_CALL, 2)).toBe("pinned");
    await cards.next((e) => e.type === "key_feedback" && e.key === 2 && e.outcome === "pinned" && e.card_id === two.id, "key_feedback Pinned card 2");
    const after = await resubscribe(scenario);
    expect(after.visible.map((c) => c.id)).not.toContain(two.id); // the card leaves the stack
    const pinned = after.pinned.find((i) => i.text === two.title)!;
    expect(pinned).toMatchObject({ created_by: "pin", review: "accepted" }); // reaches the call page without review
    expect(after.pinned).toHaveLength(1); // 1 Pinned

    const undone = ok(await scenario.core("call-screen").cardUndoLast(live)); // Undo ⌃⌥⌘Z
    expect(undone.card).toMatchObject({ id: two.id, number: 2, state: "shown" });
    const restored = await resubscribe(scenario);
    expect(numbered(restored, 2).id).toBe(two.id);
    expect(restored.pinned).toHaveLength(0);
    expect(refused(await scenario.core("call-screen").cardUndoLast(live)).code).toMatch(/not_found|undo_expired/); // nothing left to undo
  });

  const conflictTest = test.extend({
    scenarioOptions: { hotkeyConflict: { shortcut: "Ctrl+Alt+Super+3", owner: "Other App" } },
  });
  conflictTest("error path — Card key used by another app: ⌃⌥⌘3 is reported once as taken, ⌃⌥⌘2 still pins card 2", async ({ scenario }) => {
    const cards = await stream(scenario);
    expect(cards.snap.status.card_keys).toMatchObject({ registered: true, conflicts: ["Ctrl+Alt+Super+3"] }); // the legend lists only working keys

    const two = numbered(cards.snap, 2);
    expect(await scenario.cardKey(W.LIVE_CALL, 2)).toBe("pinned");
    expect((await resubscribe(scenario)).pinned.map((i) => i.text)).toEqual([two.title]);

    // Change… › Settings › Hotkeys › Card keys during calls: a new modifier set for Pin a card
    const settings = ok(await scenario.core("settings").settingsGet({}));
    const copilot = { ...settings.copilot, card_keys: { enabled: true, modifiers: { control: true, option: true, command: false } } };
    const saved = ok(await scenario.core("settings").settingsUpdate({ rev: settings.rev, section: { section: "copilot", value: copilot } }));
    expect(saved.copilot.card_keys.modifiers).toEqual({ control: true, option: true, command: false });
    expect(refused(await scenario.core("settings").settingsUpdate({ rev: saved.rev, section: { section: "copilot", value: { ...copilot, card_keys: { enabled: true, modifiers: { control: false, option: false, command: false } } } } })).code).toBe("invalid_input"); // at least one modifier
  });

  test("empty path — No card with that number: ⌃⌥⌘3 with cards 1 and 2 pins nothing, the numbers stay", async ({ scenario }) => {
    const cards = await stream(scenario);
    ok(await scenario.core("call-screen").cardDismiss({ card_id: numbered(cards.snap, 3).id })); // card 3 has left the stack
    await cards.next((e) => e.type === "removed" && e.card_id === numbered(cards.snap, 3).id, "card 3 removed");
    const remaining = cards.snap.visible.filter((c) => c.number !== 3);
    expect(remaining.map((c) => c.number).sort()).toEqual([1, 2]);

    expect(await scenario.cardKey(W.LIVE_CALL, 3)).toBe("no_card");
    await cards.next((e) => e.type === "key_feedback" && e.key === 3 && e.outcome === "no_card" && e.card_id === null, "key_feedback No card 3");
    const after = await resubscribe(scenario);
    expect(after.visible.map((c) => [c.id, c.number, c.state])).toEqual(remaining.map((c) => [c.id, c.number, c.state]));
    expect(after.pinned).toHaveLength(0);
  });

  test("other path — Check what is pinned: two pinned cards, Unpin one, only the other reaches the call page", async ({ scenario }) => {
    const cards = await stream(scenario);
    const [one, two] = [numbered(cards.snap, 1), numbered(cards.snap, 2)];
    expect(ok(await scenario.core("call-screen").cardPin({ card_id: one.id })).item).toMatchObject({ created_by: "pin", review: "accepted" }); // Pin on the card
    expect(await scenario.cardKey(W.LIVE_CALL, 2)).toBe("pinned");
    expect((await resubscribe(scenario)).pinned).toHaveLength(2); // 2 Pinned

    const unpinned = ok(await scenario.core("call-screen").cardUnpin({ card_id: one.id }));
    expect(unpinned.card.state).not.toBe("pinned");
    const after = await resubscribe(scenario);
    expect(after.pinned.map((i) => i.text)).toEqual([two.title]); // 1 Pinned
    const items = ok(await scenario.core("main").itemsList({ filter: { call_id: W.LIVE_CALL }, page: {} }));
    expect(items.rows.filter((i) => i.created_by === "pin").map((i) => i.text)).toEqual([two.title]); // only the remaining item reaches the call page
  });
});

test.describe("cpt-noter-seq-call-screen-catch-up", () => {
  test("Ask after a completed Catch-up cites an earlier confirmed line on the same call (#1350)", async ({ scenario }) => {
    const cards = await stream(scenario);
    const screen = scenario.core("call-screen");
    const transcript = ok(await screen.transcriptSubscribe(live, () => {}));
    const cited = transcript.segments.find((line) => line.id === "seg_live_008")!;
    expect(cited.state).toBe("confirmed");

    await scenario.scriptCouncil([CATCH_UP]);
    ok(await screen.copilotCatchUp(live));
    await cards.next((e) => "card" in e && e.card.kind === "catch_up" && e.card.state === "shown", "completed first council turn");

    const scripted = await scenario.scriptCouncil([ANSWER]);
    ok(await screen.copilotAskAboutCall({ ...live, question: "Who owns the drawer width?" }));
    const answer = await cards.next((e) => "card" in e && e.card.kind === "answer" && e.card.solicited && e.card.state === "shown" && e.card, "a cited Answer on the second turn");
    expect(answer.provenance).toMatchObject({ type: "this_call", span: live });
    if (scripted) {
      expect(answer.title).toBe(ANSWER.title);
      if (answer.provenance?.type !== "this_call") throw new Error("expected evidence from this call");
      const { span } = answer.provenance;
      expect(span).toMatchObject({ t0_ms: cited.t0_ms, t1_ms: cited.t1_ms });
      const preview = ok(await screen.transcriptSpan({ span }));
      expect(preview.segments).toContainEqual(expect.objectContaining({ id: cited.id, channel: cited.channel, text: cited.text }));
    }
  });

  test("Catch-up streams confirmed lines before updating the same card with the summary", async ({ scenario }) => {
    const cards = await stream(scenario);
    const screen = scenario.core("call-screen");
    const transcript = ok(await screen.transcriptSubscribe(live, () => {}));
    const realRuntime = await scenario.scriptCouncil([CATCH_UP], 2_000);
    ok(await screen.copilotCatchUp(live));
    const writing = await cards.next((e) => e.type === "added" && e.card.kind === "catch_up" && e.card, "first Catch-up card");
    expect(writing).toMatchObject({ solicited: true, state: "streaming" });
    if (realRuntime) {
      const recent = transcript.segments.filter((line) => line.state === "confirmed").slice(-3);
      const preview = [writing.title, writing.body].join(" ");
      expect(recent.some((line) => preview.includes(line.text))).toBe(true);
    }
    const done = await cards.next((e) => e.type === "updated" && e.card.id === writing.id && e.card.state === "shown" && e.card, "completed Catch-up card");
    expect(done.number).toBe(writing.number);
    if (realRuntime) expect(done.title).toBe(CATCH_UP.title);
    else expect(done.body).toBeTruthy();
  });

  test("happy path: Catch Me Up — a Catch-up card arrives numbered at the top, Dismiss moves it into Earlier cards", async ({ scenario }) => {
    const cards = await stream(scenario);
    await scenario.scriptCouncil([CATCH_UP]);
    ok(await scenario.core("call-screen").copilotCatchUp(live)); // ⌃⌥⌘C with Teams focused
    const card = await cards.next((e) => (e.type === "added" || e.type === "updated") && e.card.kind === "catch_up" && e.card.state === "shown" && e.card, "the Catch-up card");
    expect(card).toMatchObject({ solicited: true, call_id: W.LIVE_CALL });
    expect(card.number).not.toBeNull();
    expect(card.title.length + (card.body?.length ?? 0)).toBeGreaterThan(0); // the summary and Being asked now

    const gone = ok(await scenario.core("call-screen").cardDismiss({ card_id: card.id }));
    expect(gone.card.state).toBe("dismissed");
    await cards.next((e) => e.type === "removed" && e.card_id === card.id && e.state === "dismissed", "removed as dismissed");
    const after = await resubscribe(scenario);
    expect(after.visible.map((c) => c.id)).not.toContain(card.id);
    expect(after.earlier.map((c) => c.id)).toContain(card.id); // can be read again
  });

  test("other path — Ask about this call: the question is answered by an Answer card citing this call", async ({ scenario }) => {
    const cards = await stream(scenario);
    expect(refused(await scenario.core("call-screen").copilotAskAboutCall({ ...live, question: "  " })).code).toBe("invalid_input");
    await scenario.scriptCouncil([ANSWER]);
    ok(await scenario.core("call-screen").copilotAskAboutCall({ ...live, question: "Who owns the drawer width?" }));
    const answer = await cards.next((e) => (e.type === "added" || e.type === "updated") && e.card.kind === "answer" && e.card.solicited && e.card.state === "shown" && e.card, "the Answer card");
    expect(answer.provenance).toMatchObject({ type: "this_call", span: { call_id: W.LIVE_CALL } }); // This call · 00:22:41
    expect(answer.number).not.toBeNull();
  });
});

test.describe("cpt-noter-seq-call-screen-read-copilot-state", () => {
  test("holding a card keeps its number and pauses expiry until release", async ({ scenario }) => {
    const screen = scenario.core("call-screen");
    const card_id = numbered(await resubscribe(scenario), 1).id;
    ok(await screen.cardSetHeld({ card_id, held: true }));
    await scenario.advanceClock(91_000);
    expect(numbered(await resubscribe(scenario), 1)).toMatchObject({ id: card_id, state: "held" });
    ok(await screen.cardSetHeld({ card_id, held: false }));
    expect(numbered(await resubscribe(scenario), 1)).toMatchObject({ id: card_id, state: "shown" });
  });

  test("rate a card and clear the rating on the same card", async ({ scenario }) => {
    const screen = scenario.core("call-screen");
    const card_id = numbered(await resubscribe(scenario), 1).id;
    for (const rating of ["up", null] as const) {
      expect(ok(await screen.cardRate({ card_id, rating })).card).toMatchObject({ id: card_id, rating });
      expect((await resubscribe(scenario)).visible.find((card) => card.id === card_id)).toMatchObject({ rating });
    }
  });

  test("mute one council member for this call and restore that member", async ({ scenario }) => {
    const screen = scenario.core("call-screen");
    const before = await status(scenario);
    const agent_id = before.agents.find((row) => !row.muted)!.agent.id;
    const others = before.agents.filter((row) => row.agent.id !== agent_id);
    expect(others.length).toBeGreaterThan(0);
    for (const muted of [true, false]) {
      const changed = ok(await screen.copilotMuteAgent({ ...live, agent_id, muted }));
      expect(changed.agents.find((row) => row.agent.id === agent_id)?.muted).toBe(muted);
      const persisted = await status(scenario);
      expect(persisted.agents.find((row) => row.agent.id === agent_id)?.muted).toBe(muted);
      expect(persisted.agents.filter((row) => row.agent.id !== agent_id)).toEqual(others);
    }
  });

  test("a rate-limited council switches to local while capture continues", async ({ scenario }) => {
    const statuses = await scenario.events("copilot:status");
    expect((await status(scenario)).mode).toBe("cloud_redacted");
    if (await scenario.scriptCouncil({ fail: "rate_limited" })) {
      await scenario.copilotTick();
    } else {
      await given(scenario, (w) => {
        W.degrade(w, { type: "switched_to_local", call_id: W.LIVE_CALL, reason: "rate_limited", retry_at: Date.now() + 10 * W.MIN });
        w.app.privacy.effective = "switched_to_local";
        w.copilot.mode = "switched_to_local";
      });
    }
    await until(() => statuses.latest()?.mode === "switched_to_local", "rate-limit fallback");
    expect(versionsGrow(statuses.all)).toBe(true);
    const app = ok(await scenario.core("call-screen").appSnapshot({}));
    expect(app.capture).toMatchObject({ phase: "recording", call_id: W.LIVE_CALL });
    expect(app.degraded.states).toContainEqual(expect.objectContaining({
      type: "switched_to_local", call_id: W.LIVE_CALL, reason: "rate_limited", retry_at: expect.any(Number),
    }));
    expect(await status(scenario)).toMatchObject({ flag_on: true, mode: "switched_to_local" });
  });

  test("happy path: a card that has had its time leaves the stack for Earlier cards, the copilot still says it is listening", async ({ scenario }) => {
    const fakeClock = scenario.target === "fake" ? mock.timers : undefined;
    let cards: Awaited<ReturnType<typeof stream>>;
    try {
      // #1375: freeze the fake's time before setting its deadline. Its subscription only watches future deadlines.
      if (fakeClock) {
        fakeClock.enable({ apis: ["Date", "setTimeout"], now: Date.now() });
        await given(scenario, (w) => void (w.cards.find((c) => c.number === 1)!.expires_at = Date.now() + 90_000));
      }
      cards = await stream(scenario);
      if (fakeClock) fakeClock.tick(90_000);
      else await scenario.advanceClock(91_000);
    } finally {
      fakeClock?.reset();
    }
    const first = numbered(cards.snap, 1);
    await cards.next((e) => e.type === "expired" && e.card_id === first.id && e.reason === "timeout", "card 1 expired");
    const after = await resubscribe(scenario);
    expect(after.visible.map((c) => c.id)).not.toContain(first.id);
    expect(after.earlier.map((c) => c.id)).toContain(first.id); // Earlier cards (1)
    expect(after.status).toMatchObject({ flag_on: true, mode: "cloud_redacted" }); // Cloud, redacted
  });

  test("empty path — No card yet: the card area says Listening with the mode before the first card", async ({ scenario }) => {
    // the fixture call already has cards on both cores: dismiss them, so the card area is empty as before the first card
    const start = await stream(scenario);
    for (const c of start.snap.visible) ok(await scenario.core("call-screen").cardDismiss({ card_id: c.id }));
    await given(scenario, (w) => void (w.copilot.listening = true));
    const empty = await resubscribe(scenario);
    expect(empty.visible).toEqual([]);
    expect(empty.status).toMatchObject({ flag_on: true, listening: true, mode: "cloud_redacted", muted: null });
  });

  test("error path — Card too late: a late answer is dropped, not shown; Catch Me Up still helps", async ({ scenario }) => {
    const statuses = await scenario.events("copilot:status");
    const cards = await stream(scenario);
    // shortcut: the fake has no late answers, so there this path checks only the unchanged mode and Catch-up
    // real core: the next unsolicited tick answers 2 s later while the core's clock jumps 13 s past its trigger (deadline 12 s)
    if (await scenario.scriptCouncil([candidate("answer", "A late answer nobody asked for")], 2_000)) {
      await scenario.copilotTick();
      await scenario.advanceClock(13_000);
      const late = await until(() => cards.events().find((e) => e.type === "dropped_late"), "a dropped_late answer", 15_000);
      expect(late.type).toBe("dropped_late");
      expect(cards.events().some((e) => e.type === "added" && e.card.title === "A late answer nobody asked for")).toBe(false);
    }
    expect(cards.snap.status.mode).toBe("cloud_redacted"); // no banner, the mode unchanged
    expect(statuses.all.every((st) => st.mode === "cloud_redacted")).toBe(true);
    await scenario.scriptCouncil([CATCH_UP]);
    ok(await scenario.core("call-screen").copilotCatchUp(live));
    await cards.next((e) => (e.type === "added" || e.type === "updated") && e.card.kind === "catch_up" && e.card.state === "shown", "the Catch-up card");
  });

  test("error path — Copilot paused by budget: only the copilot pauses, Raise Cap to $2 resumes it", async ({ scenario }) => {
    await given(scenario, (w) => Object.assign(w.copilot.budget, { spent_usd: 1, cap_usd: 1, level: "paused" }));
    const paused = await status(scenario);
    expect(paused.budget).toMatchObject({ level: "paused", cap_usd: 1 });
    expect(ok(await scenario.core("call-screen").appSnapshot({})).capture.phase).toBe("recording"); // Recording stays on

    const raised = ok(await scenario.core("call-screen").copilotRaiseBudget({ ...live, cap_usd: 2 }));
    expect(raised.budget).toMatchObject({ cap_usd: 2 });
    expect(raised.budget.level).not.toBe("paused"); // Cap raised to $2 for this call
    expect(refused(await scenario.core("call-screen").copilotRaiseBudget({ ...live, cap_usd: 1 })).code).toBe("invalid_input"); // a cap only goes up
  });

  test("error path — Copilot off for a sensitive call: no local model, the copilot stays off while the transcript goes on", async ({ scenario }) => {
    await scenario.localModelGone(); // no local model on this Mac (the real core derives copilot_off from it)
    await given(scenario, (w) => {
      w.app.capture.sensitive = true;
      if (scenario.target !== "fake") return;
      // the fake reads its state from the world
      W.degrade(w, { type: "copilot_off", call_id: W.LIVE_CALL, reason: "sensitive_no_local_model" });
      Object.assign(w.copilot, { mode: "sensitive_local", listening: false });
    });
    const cards = await stream(scenario);
    expect(cards.snap.status).toMatchObject({ mode: "sensitive_local", listening: false }); // Sensitive · local, nothing leaves this Mac
    expect(refused(await scenario.core("call-screen").copilotCatchUp(live)).code).toBe("copilot_off");
    expect(ok(await scenario.core("call-screen").appSnapshot({})).capture).toMatchObject({ phase: "recording", sensitive: true });
  });

  test("other path — Make the call sensitive during the call: the mode turns Sensitive · local and cannot be turned back", async ({ scenario }) => {
    const statuses = await scenario.events("copilot:status");
    await stream(scenario);
    const capture = ok(await scenario.core("call-screen").captureSetSensitive({ ...live, sensitive: true }));
    expect(capture.sensitive).toBe(true);
    await until(() => statuses.latest()?.mode === "sensitive_local", "copilot:status sensitive_local");
    expect(refused(await scenario.core("call-screen").captureSetSensitive({ ...live, sensitive: false })).code).toBe("invalid_input"); // greyed out
  });
});

test.describe("cpt-noter-seq-menu-bar-mute-copilot", () => {
  test("a timed mute expires and a planning-call mute lasts until Unmute", async ({ scenario }) => {
    const menu = scenario.core("main");
    const timed = ok(await menu.copilotMute({ ...live, scope: { type: "for_minutes", minutes: 10 } }));
    expect(timed.card_keys.registered).toBe(false);
    if (await scenario.advanceClock(10 * W.MIN)) {
      expect(await status(scenario)).toMatchObject({ muted: null, card_keys: { registered: true } });
    }

    const scope = { type: "call_type", call_type: "planning" } as const;
    expect(ok(await menu.copilotMute({ ...live, scope })).muted).toMatchObject({ scope, until: null });
    expect((await status(scenario)).card_keys.registered).toBe(false);
    expect(ok(await menu.copilotMute({ ...live, scope: { type: "off" } })).card_keys.registered).toBe(true);
  });

  test("happy path: Mute Copilot › For 10 Minutes — muted until then, Unmute brings the cards back at once", async ({ scenario }) => {
    const statuses = await scenario.events("copilot:status");
    await stream(scenario);
    const muted = ok(await scenario.core("main").copilotMute({ ...live, scope: { type: "for_minutes", minutes: 10 } })); // from the menu bar
    expect(muted.muted?.scope).toEqual({ type: "for_minutes", minutes: 10 });
    expect(muted.muted?.until).toBeGreaterThan(Date.now() + 9 * W.MIN);
    expect(muted.card_keys.registered).toBe(false);
    await until(() => statuses.latest()?.muted?.scope.type === "for_minutes", "copilot:status muted");
    expect(ok(await scenario.core("call-screen").appSnapshot({})).capture.phase).toBe("recording"); // recording and transcript go on

    const back = ok(await scenario.core("call-screen").copilotMute({ ...live, scope: { type: "off" } })); // Unmute above the card stack
    expect(back.muted).toBeNull();
    expect(back.card_keys.registered).toBe(true);
    expect(versionsGrow(statuses.all)).toBe(true);
  });

  test("error path — Card keys stop while muted: For This Call releases the keys, ⌃⌥⌘2 does nothing, Unmute restores them", async ({ scenario }) => {
    const cards = await stream(scenario);
    ok(await scenario.core("main").copilotMute({ ...live, scope: { type: "this_call" } }));
    expect((await status(scenario)).card_keys.registered).toBe(false); // badges and legend gone
    expect(await scenario.cardKey(W.LIVE_CALL, 2)).toBeNull(); // the key is not Noter's while muted
    expect((await resubscribe(scenario)).pinned).toHaveLength(0);

    ok(await scenario.core("call-screen").copilotMute({ ...live, scope: { type: "off" } }));
    expect((await status(scenario)).card_keys.registered).toBe(true);
    expect(await scenario.cardKey(W.LIVE_CALL, 2)).toBe("pinned");
    expect((await resubscribe(scenario)).pinned.map((i) => i.text)).toEqual([numbered(cards.snap, 2).title]);
  });

  test("empty path — Muted copilot in the collapsed strip: muted For This Call while collapsed, the status says muted until Unmute", async ({ scenario }) => {
    await given(scenario, W.laptopOnly);
    const screen = scenario.core("call-screen");
    ok(await screen.windowSetCallLayout({ preference: "floating" }));
    expect(ok(await screen.windowSetCollapsed({ collapsed: true })).collapsed).toBe(true);
    const muted = ok(await scenario.core("main").copilotMute({ ...live, scope: { type: "this_call" } }));
    expect(muted.muted).toMatchObject({ scope: { type: "this_call" }, until: null }); // Copilot muted in the strip
    expect(ok(await screen.windowCallState({})).collapsed).toBe(true); // the strip stays a line
    expect(ok(await scenario.core("main").copilotMute({ ...live, scope: { type: "off" } })).muted).toBeNull(); // Unmute in the menu
  });
});
