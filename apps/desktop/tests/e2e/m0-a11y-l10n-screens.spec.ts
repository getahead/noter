// M0 — Accessibility and localisation on the screens that exist (docs/features/ui/accessibility-l10n.md ›
// Acceptance criteria; main-window-shell.md: no truncation in the pseudo-localised build).
// The three M0 screens are the main window, the first-run window and the Settings window: each is
// run keyboard-only (Tab from the page start, every stop has an accessible name, no trap) and in the
// Cyrillic (+40 %) and German (+30 %) pseudo-localised build, failing on any truncated label.
import type { Page } from "@playwright/test";

import { STEP_ORDER } from "../../src/features/first-run/steps";
import { PANES as SETTINGS_PANES } from "../../src/features/settings/search";
import { setPseudo, t, type Pseudo } from "../../src/i18n/format";
import * as W from "../support/world-presets";
import { openWindow } from "./support/app";
import { startSelfTest } from "./support/self-test";
import { expect, test } from "./support/fixtures";

const frame = (page: Page) => page.locator('[data-region="window"]');

const TRUNCATABLE =
  'button, [role="menuitem"], [role="tab"], [role="option"], [role="listitem"], [role="heading"], h1, h2, h3, label, [data-region="MW-R2"] *';

/** Labels clipped across (ellipsis) or down (line clamp, fixed height); containers that only scroll are not labels. */
const truncatedLabels = (page: Page) =>
  page.$$eval(TRUNCATABLE, (els) =>
    els
      .filter((el) => {
        const own = [...el.childNodes].some((n) => n.nodeType === Node.TEXT_NODE && (n.textContent ?? "").trim() !== "");
        const leaf = own || el.matches("button, [role='menuitem'], [role='tab']");
        const clipsDown = getComputedStyle(el).overflowY !== "visible"; // a line box a pixel taller than its button is not a clipped label
        return leaf && (el.scrollWidth > el.clientWidth + 1 || (clipsDown && el.scrollHeight > el.clientHeight + 1));
      })
      .map((el) => (el.textContent ?? "").trim() || el.getAttribute("aria-label") || el.tagName),
  );

const pseudo = (mode: Pseudo, key: Parameters<typeof t>[0]) => {
  setPseudo(mode);
  const text = t(key);
  setPseudo("off");
  return text;
};

/**
 * The focused element after a key press, in one round trip: its marker (a Tab stop the scan has not marked yet, such as a
 * control the walk itself enabled, gets the next one) and the accessible name a screen reader would speak for it.
 * Querying only the focused element keeps a walk step from re-measuring every control on the page.
 */
const focused = (page: Page) =>
  page.evaluate(() => {
    const el = document.activeElement as HTMLElement | null;
    if (!el || el === document.body) return null;
    if (!el.hasAttribute("data-kbd") && el.tabIndex >= 0) el.setAttribute("data-kbd", String(document.querySelectorAll("[data-kbd]").length));
    const byId = (ids: string | null) => (ids ?? "").split(/\s+/).map((i) => document.getElementById(i)?.textContent ?? "").join(" ").trim();
    const labelled = (el as HTMLInputElement).labels ? [...(el as HTMLInputElement).labels!].map((l) => l.textContent ?? "").join(" ").trim() : "";
    const name =
      el.getAttribute("aria-label")?.trim() ||
      byId(el.getAttribute("aria-labelledby")) ||
      labelled ||
      (el.textContent ?? "").trim() ||
      el.getAttribute("title")?.trim() ||
      el.getAttribute("placeholder")?.trim() ||
      "";
    return { mark: el.getAttribute("data-kbd"), tag: el.tagName.toLowerCase(), role: el.getAttribute("role"), name };
  });
type Stop = NonNullable<Awaited<ReturnType<typeof focused>>>;

/** Every control a user can reach by Tab: natively focusable or tabindex >= 0, enabled, drawn. Each gets a marker to be told apart. */
const markTabbable = (page: Page, frames = 0) =>
  page.evaluate(async (frames) => {
    // `frames` animation frames pass first: the page's own updates land on frames, not on a fixed sleep
    for (let i = 0; i < frames; i++) await new Promise((r) => requestAnimationFrame(r));
    const sel = 'a[href], button, input:not([type="hidden"]), select, textarea, summary, [contenteditable="true"], [tabindex]';
    const els = [...document.querySelectorAll<HTMLElement>(sel)].filter((el) => {
      const r = el.getBoundingClientRect();
      const st = getComputedStyle(el);
      // a radio group is one Tab stop (the checked radio, or the first); arrows move inside it
      if (el instanceof HTMLInputElement && el.type === "radio" && el.name) {
        const group = [...document.querySelectorAll<HTMLInputElement>(`input[type="radio"][name="${el.name}"]`)];
        if (group.some((o) => o.checked) ? !el.checked : group[0] !== el) return false;
      }
      return el.tabIndex >= 0 && !(el as HTMLButtonElement).disabled && !el.closest("fieldset:disabled, [inert], [hidden]") && st.visibility !== "hidden" && st.display !== "none" && r.width > 0 && r.height > 0;
    });
    // idempotent: controls that became enabled since (a selection enables Remove) are marked on the next call
    let next = document.querySelectorAll("[data-kbd]").length;
    els.filter((el) => !el.hasAttribute("data-kbd")).forEach((el) => el.setAttribute("data-kbd", String(next++)));
    return next;
  }, frames);

/** Walk Tab (or Shift+Tab) from the page start until the walk repeats or leaves the controls; return the markers reached, in order, and every element focus landed on. */
async function walk(page: Page, key: "Tab" | "Shift+Tab", limit: number): Promise<{ reached: string[]; stops: Stop[] }> {
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  const reached: string[] = [];
  const stops: Stop[] = [];
  for (let i = 0; i < limit; i++) {
    await page.keyboard.press(key);
    const stop = await focused(page);
    if (!stop) break; // focus left the page: not trapped
    if (stop.mark !== null && reached.includes(stop.mark)) break; // came round: not trapped
    stops.push(stop);
    // a programmatic target such as the page heading (tabindex -1) has no marker: keep walking
    if (stop.mark !== null) reached.push(stop.mark);
  }
  return { reached, stops };
}

/** Wait until the set of Tab stops stops changing (a streaming line, a late chip), so the walk is not racing the page's own updates. */
async function settleTabbable(page: Page): Promise<void> {
  let last = -1;
  for (let same = 0; same < 4; ) {
    const n = await markTabbable(page, 3);
    same = n === last ? same + 1 : 0;
    last = n;
  }
}

/** The controls (by identity) that `key` never lands on in a walk from the page start; Tab-reachable ones are all of them, or the screen traps focus. */
async function unreachable(page: Page, key: "Tab" | "Shift+Tab"): Promise<{ missed: string[]; reached: number; total: number; stops: Stop[] }> {
  await settleTabbable(page);
  await page.evaluate(() => document.querySelectorAll("[data-kbd]").forEach((e) => e.removeAttribute("data-kbd")));
  let total = await markTabbable(page);
  const { reached, stops } = await walk(page, key, total + 5);
  total = await markTabbable(page); // a control a stop enabled (selecting a row enables Remove) counts too
  // a roving list (Today's item rows) is one stop that moves with focus: a row that stopped being the stop during the walk is not owed a visit
  const missed = await page.$$eval("[data-kbd]", (els, got) => els.filter((e) => (e as HTMLElement).tabIndex >= 0 && !got.includes(e.getAttribute("data-kbd")!)).map((e) => `${e.tagName.toLowerCase()}${e.getAttribute("role") ? `[${e.getAttribute("role")}]` : ""} "${(e.getAttribute("aria-label") || e.textContent || "").trim().slice(0, 40)}"`), reached);
  return { missed, reached: reached.length, total, stops };
}

/** Tab and Shift+Tab reach every control of the screen as it is now, each named, and the walk ends. */
async function assertReachable(page: Page, where: string): Promise<void> {
  let total = 0;
  for (const key of ["Tab", "Shift+Tab"] as const) {
    const r = await unreachable(page, key);
    total = r.total;
    expect(r.missed, `${key} on ${where} did not reach (${r.reached} of ${r.total} reached)`).toEqual([]);
    // every Tab stop of the walk is named (the walk from the page start covers each stop a Tab user lands on)
    for (const f of r.stops) expect(f.name, `an unnamed ${f.tag}${f.role ? `[role=${f.role}]` : ""} took a ${key} stop on ${where}`).not.toBe("");
  }
  expect(total, `${where} has controls`).toBeGreaterThan(0);
}

// Each walk presses Tab and Shift+Tab once per control, so a screen with many steps or panes is split into one test per
// part: every part keeps its own walk and the default test time, however slow the machine running it.
const KEYBOARD = "Tab and Shift+Tab reach every control, each with an accessible name, and the walk ends (no trap)";
test.describe("cpt-noter-flow-ui-accessibility-l10n-keyboard", () => {
  test(`UI — main: ${KEYBOARD}`, async ({ page }) => {
    await openWindow(page, "main");
    await expect(frame(page)).toHaveAttribute("data-state", /ready|capturing|pane|step/);
    await assertReachable(page, "main");
  });

  // Every step of the wizard twice, as the walk always did: each step as reached from the step the wizard opens on (the
  // one the core's setup has reached: Back towards Welcome, Continue past it), then each step Continue reaches from Welcome.
  const firstRunWalks = [
    ...STEP_ORDER.map((step) => ({ step, way: "opening" as const })),
    ...STEP_ORDER.slice(1).map((step) => ({ step, way: "forward" as const })),
  ];
  for (const { step, way } of firstRunWalks) {
    test(`UI — first-run, ${step} step ${way === "opening" ? "reached from the opening step" : "reached with Continue from Welcome"}: ${KEYBOARD}`, async ({ page }) => {
      await openWindow(page, "first-run");
      await expect(frame(page)).toHaveAttribute("data-state", /ready|capturing|pane|step/);
      const back = page.getByRole("button", { name: "Back", exact: true });
      const next = page.getByRole("button", { name: "Continue", exact: true });
      const screen = page.locator('[data-component="cpt-noter-component-screen-first-run"]');
      const stepAt = async () => {
        const state = await screen.getAttribute("data-state");
        return STEP_ORDER.findIndex((s) => s.replaceAll("_", "-") === state);
      };
      // Continue saves through the core before the wizard moves: walk the next step, not the one being left
      const moveWith = async (button: typeof next) => {
        const from = await screen.getAttribute("data-variant");
        await button.click();
        await expect(screen).not.toHaveAttribute("data-variant", from!);
      };
      const goTo = async (target: number) => {
        for (let i = 0; i < STEP_ORDER.length; i++) {
          const at = await stepAt();
          expect(at, "the wizard shows one of its steps").toBeGreaterThanOrEqual(0);
          if (at === target) return;
          await moveWith(at > target ? back : next);
        }
      };
      if (way === "forward") await goTo(0);
      await goTo(STEP_ORDER.indexOf(step));
      await expect(screen).toHaveAttribute("data-state", step.replaceAll("_", "-"));
      await assertReachable(page, `first-run ${step} (${way})`);
    });
  }

  for (const [i, pane] of SETTINGS_PANES.entries()) {
    test(`UI — settings, ${pane.label} pane: ${KEYBOARD}`, async ({ page }) => {
      await openWindow(page, "settings");
      await expect(frame(page)).toHaveAttribute("data-state", /ready|capturing|pane|step/);
      const panes = page.locator('[data-region="ST-R1"] [role="listbox"] > [role="option"]');
      await expect(panes).toHaveCount(SETTINGS_PANES.length); // a pane added to the window gets its own test here
      await expect(panes.nth(i)).toHaveText(pane.label);
      await panes.nth(i).click();
      await assertReachable(page, `settings pane ${i + 1} (${pane.label})`);
    });
  }
});

test("the reachability check fails on a two-control trap with an unreachable third action", async ({ page }) => {
  await page.setContent(`<button id="a">A</button><button id="b">B</button><button id="c">C</button>
    <script>
      // Tab cycles only A and B, as a broken focus manager would
      addEventListener("keydown", (e) => {
        if (e.key !== "Tab") return;
        e.preventDefault();
        document.getElementById(document.activeElement.id === "a" ? "b" : "a").focus();
      });
    </script>`);
  const r = await unreachable(page, "Tab");
  expect(r.missed).toEqual(['button "C"']);
});

test.describe("cpt-noter-dod-ui-accessibility-l10n-strings — pseudo-localisation", () => {
  for (const mode of ["cyrillic", "german"] as const) {
    test(`UI — main window in ${mode} pseudo-localisation: no truncated sidebar label, group header or toolbar button`, async ({ page }) => {
      await openWindow(page, `main&pseudo=${mode}`);
      await expect(frame(page)).toHaveAttribute("data-state", /ready|capturing/);
      await expect(page.locator('[data-region="MW-R2"]')).toBeVisible();
      const truncated = await truncatedLabels(page);
      expect(truncated, `truncated: ${truncated.join(", ")}`).toEqual([]);
    });

    test(`UI — first-run window in ${mode} pseudo-localisation: no truncated label on any step`, async ({ page }) => {
      await openWindow(page, `first-run&pseudo=${mode}`);
      await expect(frame(page)).toHaveAttribute("data-state", /ready|step/);
      // the wizard opens on the step the core's setup has reached (the fake: the last, the real core: the first):
      // Back walks to Welcome, Continue then walks every step to Finish
      const back = page.getByRole("button", { name: pseudo(mode, "first_run.back"), exact: true });
      const next = page.getByRole("button", { name: pseudo(mode, "first_run.continue"), exact: true });
      await expect(back).toBeVisible();
      let visited = 0;
      const check = async () => {
        visited++;
        const truncated = await truncatedLabels(page);
        expect(truncated, `step view ${visited} truncated: ${truncated.join(", ")}`).toEqual([]);
      };
      await check();
      for (let i = 0; i < 6 && !(await back.isDisabled()); i++) {
        await back.click();
        await check();
      }
      for (let i = 0; i < 6 && (await next.count()) && !(await next.isDisabled()); i++) {
        await next.click();
        await check();
      }
      expect(visited, "the pass walked more than one step").toBeGreaterThan(1);
    });

    test(`UI — Settings window in ${mode} pseudo-localisation: no truncated label in any pane`, async ({ page }) => {
      await openWindow(page, `settings&pseudo=${mode}`);
      const panes = page.locator('[data-region="ST-R1"] [role="listbox"] > [role="option"]');
      await expect(panes.first()).toBeVisible();
      const count = await panes.count();
      expect(count).toBe(SETTINGS_PANES.length);
      for (let i = 0; i < count; i++) {
        await panes.nth(i).click();
        const truncated = await truncatedLabels(page);
        expect(truncated, `pane ${i + 1} truncated: ${truncated.join(", ")}`).toEqual([]);
      }
    });
  }
  test("the truncation check fails on a deliberately long label", async ({ page }) => {
    await page.setContent(`<button style="width: 60px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis">Keep Recording Anyway</button><button>Fits</button>`);
    expect(await truncatedLabels(page)).toEqual(["Keep Recording Anyway"]);
  });
});

test.describe("cpt-noter-dod-ui-accessibility-l10n-strings — lang", () => {
  test("UI — Settings: the document is English and every content cell of the glossary carries a lang", async ({ page }) => {
    await openWindow(page, "settings");
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await page.getByRole("navigation", { name: t("settings.panes") }).getByRole("option").filter({ hasText: t("settings.pane.audio_and_transcription") }).click();
    const rows = page.locator("table tbody tr");
    await expect(rows.first()).toBeVisible();
    const cells = rows.locator("td");
    expect(await cells.count()).toBeGreaterThan(0);
    for (const cell of await cells.all()) await expect(cell).toHaveAttribute("lang", /^(ru|und)$/); // glossary terms are content: Cyrillic is ru, the rest und
    for (const cell of await rows.locator("td:nth-child(3)").all()) await expect(cell).toHaveAttribute("lang", "ru");
  });

  test("UI — first-run: every sentence of the self-test's live transcript line carries a lang (und where the core sends none)", async ({ page }) => {
    await openWindow(page, "first-run", {
      world: (w) => {
        W.firstRun(w);
        W.permission(w, "microphone", "granted");
        W.permission(w, "system_audio", "granted");
      },
    });
    await startSelfTest(page);
    await expect(page.locator(".fr-st__passed")).toBeVisible({ timeout: 20_000 });
    const sentences = page.locator(".fr-st__live > span:not(.np-dim)");
    expect(await sentences.count(), "the self-test showed a transcript line").toBeGreaterThan(0);
    for (const sentence of await sentences.all()) await expect(sentence).toHaveAttribute("lang", /^(ru|und)$/);
  });
});
