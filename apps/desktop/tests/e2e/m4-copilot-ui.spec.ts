// M4 — Live copilot cards (docs/features/ui/copilot.md; DESIGN.md › Call screen CS-R4/CS-R5, Floating panel FP-R2/FP-R4,
// FP-C2). The UI half of the four M4 copilot stories against the fake world: what the council column shows and which
// commands it sends. qa's m4-copilot-loop.spec.ts proves the same stories against the real core. Global card keys keeping
// Teams key and the menu bar's mute are native (XCUITest test_cpt_noter_seq_call_screen_pin_card__teams_keeps_focus,
// test_cpt_noter_seq_menu_bar_mute_copilot__keys_released). Context chips (CS-R4e "In context:") are v1.x by DESIGN-core.
// These run on the fake world only, so their titles name no story ID: the story reporter counts a story from a title that
// names it, and real-core proof is m4-copilot-loop's. Each describe says which story's UI half it drives.
import type { Page } from "@playwright/test";

import type { World } from "../support/scenario";
import * as W from "../support/world-presets";
import { openWindow, type Steer } from "./support/app";
import { sent, windowReady } from "./support/call-page";
import * as O from "./support/outputs-world";
import { expect, test } from "./support/fixtures";

const FAKE = process.env.NOTER_CORE !== "stdio";
const live = { call_id: W.LIVE_CALL };
const column = (p: Page) => p.locator('[data-region="CS-R4"]');
const stack = (p: Page) => p.getByRole("list", { name: "Copilot cards" });
const cardsIn = (p: Page) => stack(p).locator('[data-component="cpt-noter-component-ui-copilot-card"]');
const strip = (p: Page) => p.locator('[data-region="CS-R5"], [data-region="FP-R6"]');
const button = (p: Page, name: string) => p.getByRole("button", { name, exact: true });

async function openCall(page: Page, world?: (w: World) => void): Promise<Steer> {
  const steer = await openWindow(page, "call-screen", { world });
  await expect(column(page)).toBeVisible();
  return steer;
}

test.describe("copilot ui — pin a card (call-screen-pin-card)", () => {
  test("UI — happy path: three numbered cards with agent, kind, age and source; Pin sends card_pin once and the strip says Pinned card 1 with Undo", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world\'s here; qa\'s m4-copilot-loop.spec.ts proves the real core
    await openCall(page);
    await expect(cardsIn(page)).toHaveCount(3);
    await expect(column(page)).toContainText("Council · 2 agents");
    await expect(column(page)).toContainText("Pin ⌃⌥⌘ + number");
    const first = cardsIn(page).first();
    await expect(first).toHaveAttribute("aria-label", /^Context from Architect, .*: On 2 Oct/);
    await first.getByRole("button", { name: "Pin", exact: true }).click();
    await expect.poll(() => sent(page, "card_pin")).toEqual([{ card_id: "card_1" }]);
    await expect(strip(page)).toContainText("Pinned card 1: On 2 Oct");
    await expect(strip(page).getByRole("button", { name: "1 Pinned" })).toBeVisible();
    await strip(page).getByRole("link", { name: "Undo" }).click();
    await expect.poll(() => sent(page, "card_undo_last")).toEqual([live]);
    await expect(strip(page)).toContainText("Undone");
    await expect(strip(page)).not.toContainText("Pinned card 1");
    await expect(cardsIn(page)).toHaveCount(3);
    await expect(cardsIn(page).filter({ hasText: "On 2 Oct" })).toHaveCount(1); // back in the stack, with the number the core gives it
  });

  test("UI — other path: 1 Pinned opens the pinned list with Edit, Unpin and where pinned items go; Unpin sends card_unpin", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world's here; qa's m4-copilot-loop.spec.ts proves the real core
    await openCall(page);
    await cardsIn(page).first().getByRole("button", { name: "Pin", exact: true }).click();
    await strip(page).getByRole("button", { name: "1 Pinned" }).click();
    const pop = page.getByRole("dialog", { name: "1 pinned" });
    await expect(pop).toContainText("Pinned items reach the Call page as accepted action items.");
    await expect(pop.getByRole("button", { name: "Edit" })).toBeVisible();
    await pop.getByRole("button", { name: "Unpin" }).click();
    await expect.poll(() => sent(page, "card_unpin")).toEqual([{ card_id: "card_1" }]);
  });

  test("UI — error path: a card key another app holds is said once with Change…, and the legend lists only the working numbers", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world's here; qa's m4-copilot-loop.spec.ts proves the real core
    // the notice is said once and leaves after 2 s: hold it (the native tests' NOTER_TEST_HOLD_STATUS) so a slow first check still reads it
    await page.addInitScript(() => Object.assign(globalThis, { __NOTER_TEST_HOLD_STATUS__: true }));
    await openCall(page, (w) => {
      w.copilot.card_keys.conflicts = ["⌃⌥⌘3"];
    });
    await expect(strip(page)).toContainText("Card key ⌃⌥⌘3 is used by another app");
    await expect(strip(page).getByRole("link", { name: "Change…" })).toBeVisible();
    await expect(column(page).locator('[data-variant="key-legend"]')).toContainText("Pin ⌃⌥⌘ + 1–2");
  });

  test("UI — other path: Dismiss sends card_dismiss and the card joins Earlier cards with its outcome", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world\'s here; qa\'s m4-copilot-loop.spec.ts proves the real core
    await openCall(page);
    await cardsIn(page).nth(1).getByRole("button", { name: "Dismiss", exact: true }).click();
    await expect.poll(() => sent(page, "card_dismiss")).toEqual([{ card_id: "card_2" }]);
    await expect(cardsIn(page)).toHaveCount(2);
    await button(page, "Earlier cards (2)").click();
    await expect(column(page).locator('[data-layout="read-only"]').filter({ hasText: "Dismissed" })).toHaveCount(1);
  });

  test("UI — other path: Pin on a dismissed Earlier card (D27) sends card_pin and says so", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world's here; qa's m4-copilot-loop.spec.ts proves the real core
    await openCall(page);
    await cardsIn(page).nth(1).getByRole("button", { name: "Dismiss", exact: true }).click();
    await button(page, "Earlier cards (2)").click();
    const row = column(page).locator(".cs-earlier__row").filter({ hasText: "Dismissed" });
    await row.getByRole("button", { name: "Pin", exact: true }).click();
    await expect.poll(() => sent(page, "card_pin")).toEqual([{ card_id: "card_2" }]);
    await expect(strip(page)).toContainText("Pinned card");
  });

  test("UI — error path: a global key with no card says No card 3 and changes no card", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world\'s here; qa\'s m4-copilot-loop.spec.ts proves the real core
    const steer = await openCall(page);
    await steer.push("cards_subscribe", { event: { type: "key_feedback", key: 3, outcome: "no_card", card_id: null } } as never);
    await expect(strip(page)).toContainText("No card 3");
    await expect(cardsIn(page)).toHaveCount(3);
    expect(await sent(page, "card_pin")).toEqual([]);
  });

  test("UI — other path: hovering a card holds it with card_set_held, and leaving releases it", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world\'s here; qa\'s m4-copilot-loop.spec.ts proves the real core
    await openCall(page);
    await cardsIn(page).first().hover();
    await expect.poll(() => sent(page, "card_set_held")).toContainEqual({ card_id: "card_1", held: true });
    await page.mouse.move(0, 0);
    await expect.poll(() => sent(page, "card_set_held")).toContainEqual({ card_id: "card_1", held: false });
    await expect.poll(async () => (await sent(page, "card_shown")).length).toBeGreaterThanOrEqual(3);
  });
});

test.describe("copilot ui — mixed card languages (call-screen-read-copilot-state)", () => {
  test("UI — other path: a Russian, a German and an English card each carry their own language, so VoiceOver reads each in its voice", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world's here; qa's m4-copilot-loop.spec.ts proves the real core
    const titles = ["Кто отвечает за ширину ящика?", "Wer ist für die Breite der Schublade zuständig?", "Who owns the drawer width?"];
    await openCall(page, (w) => {
      const numbered = w.cards.filter((c) => c.number !== null).slice(0, 3);
      (["ru", "de", "en"] as const).forEach((code, i) => Object.assign(numbered[i]!, { lang: code, title: titles[i] }));
    });
    for (const [i, code] of (["ru", "de", "en"] as const).entries()) {
      const card = cardsIn(page).nth(i);
      await expect(card).toHaveAttribute("lang", code);
      await expect(card).toContainText(titles[i]!);
    }
  });
});

test.describe("copilot ui — catch up and ask (call-screen-catch-up)", () => {
  test("UI — happy path: Catch Me Up sends copilot_catch_up once and the Catch-up card arrives on top", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world\'s here; qa\'s m4-copilot-loop.spec.ts proves the real core
    await openCall(page);
    await strip(page).getByRole("button", { name: /^Catch Me Up/ }).click();
    await expect.poll(() => sent(page, "copilot_catch_up")).toEqual([live]);
    await expect(cardsIn(page).first()).toHaveAttribute("aria-label", /^Catch-up from /);
  });

  test("UI — other path: a new card is announced politely by type, agent and first sentence (the panel is not key: native)", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world's here; qa's m4-copilot-loop.spec.ts proves the real core
    await openCall(page);
    await strip(page).getByRole("button", { name: /^Catch Me Up/ }).click();
    await expect.poll(async () => (await sent(page, "window_announce")).map((a) => a as { text: string; politeness: string })).toContainEqual(
      expect.objectContaining({ politeness: "polite", text: expect.stringMatching(/^Catch-up from /) }),
    );
  });

  test("UI — other path: a catch-up still being written shows its lines and Writing catch-up…", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world's here; qa's m4-copilot-loop.spec.ts proves the real core
    await openCall(page);
    await strip(page).getByRole("button", { name: /^Catch Me Up/ }).click();
    const top = cardsIn(page).first();
    await expect(top).toHaveAttribute("data-state", "partial");
    await expect(top).toContainText("Writing catch-up…");
    await expect(top.getByRole("button", { name: "Pin", exact: true })).toHaveCount(0);
  });

  test("UI — other path: Ask… opens the field; Return sends the question and the Answer quotes it", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world\'s here; qa\'s m4-copilot-loop.spec.ts proves the real core
    await openCall(page);
    await column(page).getByRole("button", { name: "Ask…" }).click();
    const field = page.getByRole("textbox", { name: "Ask about this call…" });
    await expect(field).toBeFocused();
    await field.fill("Who owns the replay buffer?");
    await field.press("Enter");
    await expect.poll(() => sent(page, "copilot_ask_about_call")).toEqual([{ ...live, question: "Who owns the replay buffer?" }]);
    await expect(column(page).getByText("“Who owns the replay buffer?”")).toBeVisible();
  });

  test("UI — error path: a blank question sends nothing", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world\'s here; qa\'s m4-copilot-loop.spec.ts proves the real core
    await openCall(page);
    await column(page).getByRole("button", { name: "Ask…" }).click();
    await page.getByRole("textbox", { name: "Ask about this call…" }).press("Enter");
    expect(await sent(page, "copilot_ask_about_call")).toEqual([]);
  });
});

test.describe("copilot ui — Ask About This Call from the menu bar (call-screen-catch-up)", () => {
  test("UI — other path: nav:request call_ask opens and focuses the Ask field (CS-R4b), once per request", async ({ page }) => {
    if (!FAKE) return; // the navigation is the fake core's here; the native menu item is XCUITest's
    const steer = await openCall(page);
    const ask = page.getByRole("textbox", { name: "Ask about this call…" });
    await expect(ask).toHaveCount(0);
    await steer.invoke("window_navigate", { target: { type: "call_ask" } });
    await expect(ask).toBeFocused();
    await page.getByRole("heading", { level: 2 }).first().click(); // focus leaves; a second request brings it back
    await steer.invoke("window_navigate", { target: { type: "call_ask" } });
    await expect(ask).toBeFocused();
  });
});

test.describe("copilot ui — read the copilot state (call-screen-read-copilot-state)", () => {
  test("UI — happy path: the strip shows the budget, and a paused budget offers Raise Cap to $2.00", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world\'s here; qa\'s m4-copilot-loop.spec.ts proves the real core
    await openCall(page, (w) => {
      w.copilot.budget = { spent_usd: 1, cap_usd: 1, level: "paused", on_account: false };
    });
    await expect(strip(page)).toContainText("Budget $1.00 of $1.00");
    await expect(column(page)).toContainText("Copilot paused: budget");
    // a paused copilot is not listening (the owner's call); a muted one keeps its line (spec inst-mute-view)
    await expect(stack(page)).not.toContainText("Listening");
    await button(page, "Raise Cap to $2.00").click();
    await expect.poll(() => sent(page, "copilot_raise_budget")).toEqual([{ ...live, cap_usd: 2 }]);
    await expect(strip(page)).toContainText("Cap raised to $2.00 for this call");
  });

  test("UI — empty path: no card yet shows the listening line and the mode", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world's here; qa's m4-copilot-loop.spec.ts proves the real core
    await openCall(page, (w) => {
      w.cards = [];
    });
    await expect(stack(page)).toContainText("Listening. Cards appear when there is something worth asking");
    await expect(page.locator('[data-region="CS-R4a"]')).toContainText("Cloud, redacted");
  });

  test("UI — other path: switched to local shows its banner; capture goes on", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world's here; qa's m4-copilot-loop.spec.ts proves the real core
    await openCall(page, (w) => {
      w.copilot.mode = "switched_to_local";
    });
    await expect(page.locator('[data-region="CS-R4d"]')).toContainText("Switched to local");
    await expect(strip(page)).toContainText("Recording");
  });

  test("UI — other path: ⋯ › Make This Call Sensitive sends capture_set_sensitive and the strip says nothing leaves this Mac", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world's here; qa's m4-copilot-loop.spec.ts proves the real core
    await openCall(page);
    await page.locator('[data-region="CS-R1"]').getByRole("button", { name: "More", exact: true }).click();
    await page.getByRole("menuitem", { name: "Make This Call Sensitive" }).click();
    await expect.poll(() => sent(page, "capture_set_sensitive")).toEqual([{ ...live, sensitive: true }]);
    await expect(strip(page)).toContainText("From now on, nothing from this call leaves this Mac.");
  });

  test("UI — other path: a single agent reads Copilot with no agent badges", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world\'s here; qa\'s m4-copilot-loop.spec.ts proves the real core
    await openCall(page, (w) => {
      w.copilot.single_agent = true;
    });
    await expect(column(page).getByRole("heading", { name: "Copilot" })).toBeVisible();
    await expect(column(page).locator('[data-component="cpt-noter-component-ui-agent-badge"]')).toHaveCount(0);
  });

  test("UI — error path: a sensitive call with no local model says the copilot is off instead of listening", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world\'s here; qa\'s m4-copilot-loop.spec.ts proves the real core
    await openCall(page, (w) => {
      w.app.degraded.states = [{ type: "copilot_off", call_id: W.LIVE_CALL, reason: "sensitive_no_local_model" }];
    });
    await expect(stack(page)).toContainText("Copilot off for this sensitive call (no local model)");
    await expect(stack(page)).not.toContainText("Listening.");
    await expect(cardsIn(page)).toHaveCount(0);
  });

  test("UI — other path: with the flag off the council column is absent and the transcript fills the window", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world\'s here; qa\'s m4-copilot-loop.spec.ts proves the real core
    await openWindow(page, "call-screen", {
      world: (w) => {
        w.copilot.flag_on = false;
      },
    });
    await expect(page.locator('[data-variant="copilot-off"]').first()).toBeVisible();
    await expect(column(page)).toHaveCount(0);
  });
});

test.describe("copilot ui — mute in the call window (menu-bar-mute-copilot)", () => {
  test("UI — happy path: Mute › Mute Copilot for 10 Minutes hides cards, legend and numbers; Unmute restores them", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world\'s here; qa\'s m4-copilot-loop.spec.ts proves the real core
    await openCall(page);
    await column(page).getByRole("button", { name: "Mute" }).click();
    await page.getByRole("menuitem", { name: "Mute Copilot for 10 Minutes" }).click();
    await expect.poll(() => sent(page, "copilot_mute")).toEqual([{ ...live, scope: { type: "for_minutes", minutes: 10 } }]);
    await expect(column(page)).toContainText("Copilot muted for 10 min");
    await expect(cardsIn(page)).toHaveCount(0);
    await expect(column(page).locator('[data-variant="key-legend"]')).toHaveCount(0);
    await expect(column(page).locator('[data-variant="number-badge"]')).toHaveCount(0);
    await button(page, "Unmute").click();
    await expect.poll(() => sent(page, "copilot_mute")).toContainEqual({ ...live, scope: { type: "off" } });
    await expect(cardsIn(page)).toHaveCount(3);
    await expect(column(page).locator('[data-variant="key-legend"]')).toBeVisible();
  });

  test("UI — other path: Mute › Mute Copilot for This Call sends that scope and says so", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world's here; qa's m4-copilot-loop.spec.ts proves the real core
    await openCall(page);
    await column(page).getByRole("button", { name: "Mute" }).click();
    await page.getByRole("menuitem", { name: "Mute Copilot for This Call" }).click();
    await expect.poll(() => sent(page, "copilot_mute")).toEqual([{ ...live, scope: { type: "this_call" } }]);
    await expect(column(page)).toContainText("Copilot muted for this call");
  });

  test("UI — other path: muted, the collapsed strip says Copilot muted", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world's here; qa's m4-copilot-loop.spec.ts proves the real core
    const steer = await openCall(page, (w) => {
      w.copilot.muted = { scope: { type: "this_call" }, until: null };
    });
    await steer.invoke("window_set_call_layout", { preference: "floating" }, "call-screen");
    await steer.invoke("window_set_collapsed", { collapsed: true }, "call-screen");
    await expect(page.locator('[data-region="FP-C2"]')).toHaveText("Copilot muted");
  });
});

// The deferred card steps of two M1 stories (DECOMPOSITION discrepancy 4): their flag-on proof is M4's.
test.describe("copilot ui — cards in the floating panel (floating-panel-display-unplugged)", () => {
  test("UI — card steps: in the floating panel the same cards keep their numbers, as many as the height fits", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world\'s here; qa\'s m4-copilot-loop.spec.ts proves the real core
    const steer = await openCall(page);
    await expect(cardsIn(page)).toHaveCount(3);
    await steer.invoke("window_set_call_layout", { preference: "floating" }, "call-screen");
    await expect(page.locator('[data-region="FP-R4"]')).toBeVisible();
    await expect(page.locator('[data-region="FP-R2"]')).toContainText("Council");
    const first = cardsIn(page).first();
    await expect(first.locator(".cw-num")).toHaveText("1");
    await expect(first).toHaveAttribute("data-layout", "floating");
  });
});

test.describe("copilot ui — the collapsed strip card line (floating-panel-collapse-strip)", () => {
  test("UI — card steps: the collapsed strip peeks the newest card; its Pin sends card_pin", async ({ page }) => {
    if (!FAKE) return; // the copilot is the fake world\'s here; qa\'s m4-copilot-loop.spec.ts proves the real core
    const steer = await openCall(page);
    await steer.invoke("window_set_call_layout", { preference: "floating" }, "call-screen");
    await steer.invoke("window_set_collapsed", { collapsed: true }, "call-screen");
    const line = page.locator('[data-region="FP-C2"]');
    await expect(line.locator('[data-variant="peek"]')).toContainText("On 2 Oct");
    // FP-C2: the number and the kind keep their room; the title takes what is left
    const room = await line.evaluate((el) => {
      const w = (sel: string) => el.querySelector<HTMLElement>(sel)!;
      const kind = w(".cw-peek__kind"), num = w(".cw-num"), text = w(".cw-peek__text");
      return { kindClipped: kind.scrollWidth > kind.clientWidth, numWidth: num.getBoundingClientRect().width, textRoom: text.clientWidth };
    });
    expect(room.kindClipped).toBe(false);
    expect(room.numWidth).toBeGreaterThanOrEqual(20);
    expect(room.textRoom).toBeGreaterThan(80);
    await line.getByRole("button", { name: "Pin" }).click();
    await expect.poll(() => sent(page, "card_pin")).toEqual([{ card_id: "card_1" }]);
  });
});

test.describe("copilot ui — Agent Reviews (call-page-agent-reviews)", () => {
  const reviewOf = (w: World, id: string, name: string) => ({
    agent: { ...w.agents.agents[0]!, id: `ag_${id}`, name } as never, summary_id: id, rev: 1, body_md: `${name} reads the call: five sentences.`, user_edited: false, rating: null,
    writer: { runtime: "claude_api_key", model: "Sonnet", skill: "architect.md", skill_version: "v2", generated_at: Date.now(), from_pass: "live" } as never,
  });
  async function openReviews(page: Page, flagOn = true) {
    const steer = await openWindow(page, "main", {
      world: (w) => {
        O.written(w);
        const section = { ...O.sectionOf(w, "summary"), kind: "role_reviews" as const, summary_id: null, rev: null, body_md: null, reviews: [reviewOf(w, "sum_arch", "Architect"), reviewOf(w, "sum_old", "Retired agent")] };
        O.outputsOf(w).sections.push(section);
        const states = ["pinned", "dismissed", "expired"] as const;
        w.cards = w.cards.slice(0, 3).map((c, i) => ({ ...c, id: `card_past_${i}`, call_id: W.PAST_CALL, number: null, state: states[i]! }));
        w.copilot.flag_on = flagOn;
        if (w.app.copilot) w.app.copilot.flag_on = flagOn;
      },
    });
    await windowReady(page);
    await steer.invoke("window_navigate", { target: { type: "call_page", call_id: W.PAST_CALL, tab: "agent_reviews" } });
    return steer;
  }

  test("UI — happy path: every stored review, with its meta line, then the call's cards read-only with their outcome", async ({ page }) => {
    if (!FAKE) return; // the fake world's reviews and cards; the real core's are qa's
    await openReviews(page);
    const view = page.locator('[data-region="PC-R7"]');
    await expect(view.getByRole("region", { name: "Architect" })).toContainText("Claude Code · Sonnet · skill architect.md v2");
    await expect(view.getByRole("region", { name: "Retired agent" })).toBeVisible();
    const cards = view.getByRole("region", { name: "Cards from this call" });
    await expect(cards.locator('[data-component="cpt-noter-component-ui-copilot-card"]')).toHaveCount(3);
    await expect(cards).toContainText("Pinned");
    await expect(cards).toContainText("Dismissed");
    await expect(cards).toContainText("Expired");
    await expect(cards.getByRole("button", { name: "Pin", exact: true })).toHaveCount(0); // read-only: no live action
    await expect(cards.locator(".cw-num")).toHaveCount(0);
  });

  test("UI — other path: with the Agent Reviews view the toolbar's search keeps its width and shows its whole placeholder at 1280 px", async ({ page }) => {
    if (!FAKE) return;
    await openReviews(page);
    await expect(page.locator('[data-region="PC-R1"]').getByRole("tab", { name: "Agent Reviews" })).toBeVisible();
    const host = page.locator('[data-region="PC-R1"] .np-toolbar__searchhost');
    const width = (await host.boundingBox())!.width;
    expect(width).toBeGreaterThanOrEqual(180); // the title block gives way before the search field does
    const input = host.locator("input");
    // the placeholder's text set as the value, in the field's own font and spacing: how far it overflows the field
    const overflow = await input.evaluate((el: HTMLInputElement) => {
      const keep = el.value;
      el.value = el.placeholder;
      const over = el.scrollWidth - el.clientWidth;
      el.value = keep;
      return over;
    });
    expect(overflow, "pixels the placeholder overflows").toBeLessThanOrEqual(0);
  });

  test("UI — other path: Useful sends role_review_rate for that review, a second press clears it", async ({ page }) => {
    if (!FAKE) return;
    await openReviews(page);
    const mine = page.getByRole("region", { name: "Architect" });
    await mine.getByRole("button", { name: "Useful", exact: true }).click();
    await expect.poll(() => sent(page, "role_review_rate")).toEqual([{ summary_id: "sum_arch", rating: "up" }]);
    await expect(mine.getByRole("button", { name: "Useful", exact: true })).toHaveAttribute("aria-pressed", "true");
    await mine.getByRole("button", { name: "Useful", exact: true }).click();
    await expect.poll(() => sent(page, "role_review_rate")).toHaveLength(2);
    await expect(mine.getByRole("button", { name: "Useful", exact: true })).toHaveAttribute("aria-pressed", "false");
  });

  test("UI — other path: the stored call's cards are read with cards_subscribe from the main window", async ({ page }) => {
    if (!FAKE) return;
    await openReviews(page);
    await expect.poll(async () => (await sent(page, "cards_subscribe")).every((a) => a.call_id === W.PAST_CALL)).toBe(true);
    expect((await sent(page, "cards_subscribe")).length).toBeGreaterThan(0);
  });

  test("UI — empty path: with the copilot flag off the view control has no Agent Reviews", async ({ page }) => {
    if (!FAKE) return;
    await openReviews(page, false);
    await expect(page.locator('[data-region="PC-R1"]').getByRole("tab", { name: "Summary" })).toBeVisible();
    await expect(page.getByRole("tab", { name: "Agent Reviews" })).toHaveCount(0);
  });
});
