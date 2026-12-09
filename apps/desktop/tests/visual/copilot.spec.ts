// Live copilot cards (cpt-noter-feature-ui-copilot): the council column with the copilot flag on, one screenshot per
// state the FEATURE's definitions of done and the design brief list, against the fake core and a frozen clock. Card
// ages are set from the frozen clock (now, 45 s, 2 min) so the fresh and aged styles are both in the picture.
import { expect, test, type Page } from "@playwright/test";

import { openWindow } from "../e2e/support/app";
import type { World } from "../support/scenario";
import * as W from "../support/world-presets";
import { freeze, NOW, settled } from "./freeze";

type Win = Partial<{ layout: "dedicated" | "floating"; collapsed: boolean; show_share_warning: boolean }>;

/** The fixture's three numbered cards, aged now, 45 s and 2 min against the frozen clock. */
function council(w: World): void {
  w.live_script = [];
  const ages = [0, 45_000, 120_000];
  w.cards.filter((c) => c.number !== null).forEach((c, i) => (c.created_at = NOW - (ages[i] ?? 0)));
}

async function shot(page: Page, name: string, world: (w: World) => void = () => {}, win: Win = {}) {
  await page.setViewportSize(win.layout === "floating" ? (win.collapsed ? { width: 420, height: 56 } : { width: 420, height: 640 }) : { width: 1280, height: 800 });
  await openWindow(page, "call-screen", { world: (w) => (council(w), world(w)) });
  await page.evaluate((p) => {
    const f = (globalThis as unknown as { __noterFake: { callWindow: object; publish(e: string): void } }).__noterFake;
    Object.assign(f.callWindow, { show_share_warning: false, ...p });
    f.publish("window:call");
  }, win);
  await expect(page.locator('[data-component="cpt-noter-component-shell-call-window"]')).toBeVisible();
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await settled(page);
  await expect(page).toHaveScreenshot(`${name}.png`);
}

test.beforeEach(({ page }) => freeze(page));

test.describe("cpt-noter-dod-ui-copilot-cards cards, sources and outcomes", () => {
  test("council: three numbered cards, fresh and aged, with sources and the key legend", async ({ page }) => shot(page, "council"));
  test("single agent: Copilot, no agent badges", async ({ page }) => shot(page, "single-agent", (w) => void (w.copilot.single_agent = true)));
  test("listening: no card yet", async ({ page }) => shot(page, "listening", (w) => void (w.cards = [])));
});

test.describe("cpt-noter-dod-ui-copilot-status mute, budget and flag layouts", () => {
  test("muted: banner with Unmute, no cards, legend or numbers", async ({ page }) =>
    shot(page, "muted", (w) => void (w.copilot.muted = { scope: { type: "this_call" }, until: null })));
  test("budget paused: Raise Cap", async ({ page }) =>
    shot(page, "budget-paused", (w) => void (w.copilot.budget = { spent_usd: 1, cap_usd: 1, level: "paused", on_account: false })));
  test("sensitive off: no local model", async ({ page }) =>
    shot(page, "sensitive-off", (w) => void (w.app.degraded.states = [{ type: "copilot_off", call_id: W.LIVE_CALL, reason: "sensitive_no_local_model" }])));
});

test.describe("cpt-noter-dod-ui-copilot-status local fallback and flag-off layouts", () => {
  test("local fallback: switched to the local model, trying Claude again in 10 min", async ({ page }) =>
    shot(page, "local-fallback", (w) => {
      Object.assign(w.copilot, { mode: "switched_to_local" });
      w.app.degraded.states = [{ type: "switched_to_local", call_id: W.LIVE_CALL, reason: "rate_limited", retry_at: NOW + 10 * 60_000 }]; // flips the mode indicator and the footer too
    }));
  test("flag off: the copilot is off", async ({ page }) => shot(page, "flag-off", W.copilotOff));
});

// AC "Keyboard, VoiceOver, Reduce motion, dark appearance, Increase Contrast and mixed Russian/German/English card
// language": the council in the four appearance states and under Reduce motion, and cards in three languages.
const APPEARANCES = {
  dark: { colorScheme: "dark", contrast: "no-preference" },
  "light-contrast": { colorScheme: "light", contrast: "more" },
  "dark-contrast": { colorScheme: "dark", contrast: "more" },
} as const;

test.describe("cpt-noter-dod-ui-copilot-cards appearance and language", () => {
  for (const [name, media] of Object.entries(APPEARANCES)) {
    test(`council in ${name}`, async ({ page }) => {
      await page.emulateMedia(media);
      await shot(page, `council-${name}`);
    });
  }
  test("council under Reduce motion", async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await shot(page, "council-reduce-motion");
  });
  test("mixed Russian, German and English cards", async ({ page }) =>
    shot(page, "mixed-languages", (w) => {
      const titles = ["Кто отвечает за ширину ящика?", "Wer ist für die Breite der Schublade zuständig?", "Who owns the drawer width?"];
      w.cards.filter((c) => c.number !== null).slice(0, 3).forEach((c, i) => Object.assign(c, { lang: (["ru", "de", "en"] as const)[i], title: titles[i] }));
    }));
});

test.describe("cpt-noter-dod-ui-copilot-actions floating and collapsed", () => {
  test("floating: the council line, legend and the cards the height fits", async ({ page }) => shot(page, "floating", () => {}, { layout: "floating" }));
  test("collapsed: the newest card's peek", async ({ page }) => shot(page, "collapsed", () => {}, { layout: "floating", collapsed: true }));
});
