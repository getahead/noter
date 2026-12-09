// M4 — ui/copilot acceptance evidence at the contract, so each test passes against the real core (`NOTER_CORE=stdio`):
// the card steps of the two M1 floating-panel stories (AC "deferred card paths"), and the card keys' release and default
// (AC "Global pin, dismiss and undo keep Teams key; mute, flag off and presenting release the card keys; dismiss keys
// default off"). The layout and collapsed state are set with the user's own commands.
import { ok } from "../support/results";
import * as W from "../support/world-presets";
import { expect, given, test } from "./support/fixtures";

const live = { call_id: W.LIVE_CALL };

test.describe("cpt-noter-seq-floating-panel-display-unplugged", () => {
  test("deferred card step: in the floating panel the same cards keep their numbers and ⌃⌥⌘2 pins card 2", async ({ scenario }) => {
    const screen = scenario.core("call-screen");
    const before = ok(await screen.cardsSubscribe(live, () => {}));
    expect(before.visible.map((c) => c.number)).toEqual(expect.arrayContaining([1, 2]));
    expect(ok(await screen.windowSetCallLayout({ preference: "floating" })).layout).toBe("floating"); // the display went away
    const after = ok(await screen.cardsSubscribe(live, () => {}));
    expect(after.visible.map((c) => [c.number, c.id])).toEqual(before.visible.map((c) => [c.number, c.id])); // same cards, same numbers

    const two = after.visible.find((c) => c.number === 2)!;
    expect(await scenario.cardKey(W.LIVE_CALL, 2)).toBe("pinned"); // ⌃⌥⌘2 with the call app focused
    const pinned = ok(await screen.cardsSubscribe(live, () => {}));
    expect(pinned.visible.map((c) => c.id)).not.toContain(two.id);
    expect(pinned.pinned.map((i) => i.text)).toEqual([two.title]);
  });
});

test.describe("cpt-noter-seq-floating-panel-collapse-strip", () => {
  test("deferred card step: with the panel collapsed the newest card is pinned from the strip and the strip stays collapsed", async ({ scenario }) => {
    const screen = scenario.core("call-screen");
    ok(await screen.windowSetCallLayout({ preference: "floating" }));
    expect(ok(await screen.windowSetCollapsed({ collapsed: true })).collapsed).toBe(true);
    const cards = ok(await screen.cardsSubscribe(live, () => {}));
    const newest = cards.visible[0];
    expect(newest, "the strip has a newest card").toBeDefined();

    expect(ok(await screen.cardPin({ card_id: newest!.id })).card).toMatchObject({ id: newest!.id, state: "pinned" });
    expect(ok(await screen.windowCallState({})).collapsed).toBe(true); // without the strip expanding
    expect(ok(await screen.cardsSubscribe(live, () => {})).pinned.map((i) => i.text)).toEqual([newest!.title]);
  });
});

test.describe("cpt-noter-seq-menu-bar-mute-copilot", () => {
  test("presenting releases the card keys and showing Noter again restores them", async ({ scenario }) => {
    const screen = scenario.core("call-screen");
    const status = async () => ok(await screen.cardsSubscribe(live, () => {})).status;
    expect((await status()).card_keys.registered).toBe(true);

    ok(await scenario.core("main").appSetHiddenForPresenting({ hidden: true })); // ⌃⌥⌘0: hidden for presenting
    expect((await status()).card_keys.registered).toBe(false); // the legend and the keys go while the screen is shared
    expect(await scenario.cardKey(W.LIVE_CALL, 2)).toBeNull(); // the key is not Noter's now
    expect(ok(await screen.cardsSubscribe(live, () => {})).pinned).toHaveLength(0);

    ok(await scenario.core("main").appSetHiddenForPresenting({ hidden: false }));
    expect((await status()).card_keys.registered).toBe(true);
    expect(await scenario.cardKey(W.LIVE_CALL, 2)).toBe("pinned");
  });

  test("the copilot flag off releases the card keys", async ({ scenario }) => {
    if (process.env.NOTER_CORE !== "stdio") return; // the fake's copilot status does not follow the world's flag; the real core's does
    await given(scenario, W.copilotOff);
    const status = ok(await scenario.core("call-screen").cardsSubscribe(live, () => {})).status;
    expect(status).toMatchObject({ flag_on: false });
    expect(status.card_keys.registered).toBe(false);
    expect(await scenario.cardKey(W.LIVE_CALL, 2)).toBeNull();
  });
});

test.describe("cpt-noter-seq-call-screen-pin-card", () => {
  test("dismiss keys default off: the key legend offers Pin only until Settings turns the dismiss keys on, then ⌃⌥⌘⇧2 dismisses card 2", async ({ scenario }) => {
    const screen = scenario.core("call-screen");
    const settings = ok(await scenario.core("settings").settingsGet({}));
    expect(settings.copilot.dismiss_with_keys).toBe(false); // off until the user asks
    const first = ok(await screen.cardsSubscribe(live, () => {}));
    expect(first.status.card_keys).toMatchObject({ registered: true, dismiss_keys: false }); // the legend lists no dismiss keys, the core registers none
    const two = first.visible.find((c) => c.number === 2);
    expect(two).toBeDefined();
    expect(await scenario.cardKey(W.LIVE_CALL, 2, true)).toBeNull();

    const copilot = { ...settings.copilot, dismiss_with_keys: true };
    ok(await scenario.core("settings").settingsUpdate({ rev: settings.rev, section: { section: "copilot", value: copilot } }));
    const on = ok(await screen.cardsSubscribe(live, () => {}));
    expect(on.status.card_keys.dismiss_keys).toBe(true);
    expect(on.visible.find((c) => c.number === 2)?.id).toBe(two!.id);
    expect(await scenario.cardKey(W.LIVE_CALL, 2, true)).toBe("dismissed");
    expect(ok(await screen.cardsSubscribe(live, () => {})).visible.map((c) => c.id)).not.toContain(two!.id);
  });
});
