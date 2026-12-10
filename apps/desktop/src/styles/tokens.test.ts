// Contrast and material checks of the token stylesheet (docs/features/ui/tokens-theming.md).
// Reads tokens.css as text: Playwright cannot emulate Reduce transparency, so the
// opaque-material rule is checked here on the stylesheet itself.
import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { checkContrast, compositeColor, contrastRatio, NON_TEXT_PAIRS, RECDOT_PAIR, resolveTokens, rootBlocks, TEXT_PAIRS, type Tokens } from "./tokens";

const css = readFileSync(fileURLToPath(new URL("./tokens.css", import.meta.url)), "utf8");

describe("contrastRatio", () => {
  it("is 21 for black on white and 1 for equal colours", () => {
    expect(contrastRatio("#000000", "#FFFFFF")).toBeCloseTo(21, 5);
    expect(contrastRatio("#1E1E1E", "#1E1E1E")).toBeCloseTo(1, 5);
  });

  it("composites a translucent foreground and background before measuring", () => {
    // black 60 % on white is #666666
    expect(contrastRatio("rgba(0,0,0,.60)", "#FFFFFF")).toBeCloseTo(contrastRatio("#666666", "#FFFFFF"), 1);
    // a tint is laid over its base first
    expect(contrastRatio("#000000", "rgba(255,255,255,.5)", "#000000")).toBeCloseTo(contrastRatio("#000000", "#808080"), 1);
  });

  it("takes the colour out of a box-shadow value", () => {
    expect(contrastRatio("0 0 0 3px #0064D1", "#FFFFFF")).toBeCloseTo(contrastRatio("#0064D1", "#FFFFFF"), 5);
  });

  it("reads the short and alpha hex forms the production CSS minifier writes", () => {
    expect(contrastRatio("#000", "#fff")).toBeCloseTo(21, 5);
    expect(contrastRatio("#0008", "#FFFFFF")).toBe(contrastRatio("#00000088", "#FFFFFF"));
    expect(contrastRatio("#00000099", "#FFFFFF")).toBeCloseTo(contrastRatio("rgba(0,0,0,0.6)", "#FFFFFF"), 10);
    // 0.24.1 shipped --side-bg: rgba(242,242,244,.62) as #f2f2f49e
    expect(contrastRatio("#000000", "#f2f2f49e", "#fff")).toBeCloseTo(contrastRatio("#000000", "rgba(242,242,244,0.62)", "#FFFFFF"), 2);
    expect(() => contrastRatio("#00000", "#FFFFFF")).toThrow(/no colour/);
  });

  it("rejects a value without a colour and a translucent background without a base", () => {
    expect(() => contrastRatio("none", "#FFFFFF")).toThrow(/no colour/);
    expect(() => contrastRatio("#000000", "rgba(0,0,0,.5)")).toThrow(/opaque/);
  });

  it("rejects a colour syntax it cannot read rather than passing it", () => {
    expect(() => contrastRatio("rgb(0 0 0 / 50%)", "#FFFFFF")).toThrow(/no colour/);
    expect(() => contrastRatio("#000000", "rgba(0,0,0,50%)", "#FFFFFF")).toThrow(/no colour/);
  });
});

describe("tokens.css", () => {
  it("is loaded by the app through tokens.ts, where its @cpt markers are", () => {
    const main = readFileSync(fileURLToPath(new URL("../main.tsx", import.meta.url)), "utf8");
    expect(main).toMatch(/^import "\.\/styles\/tokens";$/m);
  });

  // no component file holds a literal colour: every colour comes from a token (docs/features/ui/tokens-theming.md › acceptance)
  it("no component file holds a literal colour", () => {
    const src = fileURLToPath(new URL("..", import.meta.url));
    const files = (readdirSync(src, { recursive: true }) as string[]).filter((f) => /\.(css|tsx)$/.test(f) && !/\.test\.|(^|\/)tokens\.css$/.test(f));
    expect(files).toContain("styles/components/00-base.css");
    const literal = /#[0-9a-fA-F]{3,8}\b|\b(?:rgb|hsl)a?\(/;
    const offenders = files.filter((f) => literal.test(readFileSync(`${src}/${f}`, "utf8").replace(/\/\*[\s\S]*?\*\//g, "")));
    expect(offenders).toEqual([]);
  });

  // cpt-noter-dod-ui-tokens-theming-contrast-check
  it.each(["LIGHT_CONTRAST", "DARK_CONTRAST"] as const)("meets WCAG 2.2 AA under Increase Contrast (%s)", (appearance) => {
    expect(checkContrast(resolveTokens(css, appearance))).toEqual([]);
  });

  it("checks the prototype's text pairs outside DESIGN's table: token chips and white on the error fill", () => {
    expect(TEXT_PAIRS).toContainEqual(["--accent-text", "--sel-accent"]);
    expect(TEXT_PAIRS).toContainEqual(["--accent-text", "--sel-accent", "--card-bg"]);
    expect(TEXT_PAIRS).toContainEqual(["--on-accent", "--error-fill"]);
    // the prototype's values miss AA (PR #30): 4.29 light, 4.27 dark (3.77 on a card), 2.82 on the dark error fill
    const proto = { ...resolveTokens(css, "DARK_CONTRAST"), "--accent-text": "#4DA3FF", "--error-fill": "#FF6961" };
    expect(checkContrast(proto)).toEqual([
      "--accent-text on --sel-accent: 4.27 < 4.5",
      "--accent-text on --sel-accent over --card-bg: 3.77 < 4.5",
      "--on-accent on --error-fill: 2.82 < 4.5",
      "--on-accent on --error-fill: 2.82 < 3"]); // the recording dot's warning glyph (RECDOT_PAIR)
    expect(checkContrast({ ...resolveTokens(css, "LIGHT_CONTRAST"), "--accent-text": "#0064D1" })).toEqual(["--accent-text on --sel-accent: 4.29 < 4.5", "--accent-text on --sel-accent over --card-bg: 4.29 < 4.5"]);
  });

  it("checks the white warning glyph of the recording dot, filled with --error-fill under Increase Contrast", () => {
    expect(RECDOT_PAIR).toEqual(["--on-accent", "--error-fill"]);
    expect(NON_TEXT_PAIRS).toContainEqual(RECDOT_PAIR);
    // the prototype fills the dot with --rec: 2.82:1 under the white glyph in dark Increase Contrast
    expect(checkContrast(resolveTokens(css, "DARK_CONTRAST"), [], [["--on-accent", "--rec"]])).toEqual(["--on-accent on --rec: 2.82 < 3"]);
    const more = mediaBodies(css).filter(([q]) => q === "(prefers-contrast: more)").map(([, body]) => body).join("\n");
    expect(more).toMatch(/:root:root \.np-recdot:not\(\.is-paused\)[^{]*\{[^}]*background:\s*var\(--error-fill\)/);
    // the paused ring keeps --rec: the rule never reaches it
    expect(more).not.toMatch(/\.np-recdot(?!:not\(\.is-paused\))[^{,]*[,{]/);
  });

  it("reports every pair below its target", () => {
    const weak = { ...resolveTokens(css, "LIGHT_CONTRAST"), "--label-2": "#999999", "--ctrl-border": "rgba(0,0,0,.2)" };
    const failures = checkContrast(weak);
    expect(failures).toContain("--label-2 on --content-bg: 2.85 < 4.5");
    expect(failures.some((f) => f.startsWith("--ctrl-border on --content-bg"))).toBe(true);
  });

  it("resolves the prototype's values for each appearance", () => {
    expect(resolveTokens(css, "LIGHT")["--label"]).toBe("rgba(0,0,0,.85)");
    expect(resolveTokens(css, "DARK")["--content-bg"]).toBe("#1E1E1E");
    expect(resolveTokens(css, "LIGHT_CONTRAST")["--glass-bg"]).toBe("rgba(255,255,255,.94)");
    const dc = resolveTokens(css, "DARK_CONTRAST");
    expect(dc["--glass-bg"]).toBe("rgba(38,38,40,.96)");
    expect(dc["--focus-ring"]).toBe("0 0 0 3px #4DA3FF");
    expect(dc["--content-bg"]).toBe("#1E1E1E");
    expect(() => resolveTokens("", "LIGHT")).toThrow(/no :root block/);
  });

  it("makes the materials opaque when Reduce transparency is on", () => {
    const light = resolveTokens(css, "LIGHT", true);
    expect(light["--glass-blur"]).toBe("none");
    expect(light["--side-bg"]).toBe("#F3F3F3");
    expect(light["--glass-bg"]).toBe("var(--card-bg)");
    expect(resolveTokens(css, "DARK_CONTRAST", true)["--side-bg"]).toBe("#232323");
    expect(resolveTokens(css, "DARK")["--glass-blur"]).toBe("blur(22px) saturate(185%)");
  });

  it("styles the document from the tokens: body text, window background, no browser margin", () => {
    // 00-base.css: body { color: var(--label); font: 13px/1.38 var(--font) }, on the window background
    const body = /(?:^|\n)body\s*\{([^}]*)\}/.exec(css.replace(/\/\*[\s\S]*?\*\//g, ""))?.[1] ?? "";
    expect(body).toMatch(/margin:\s*0\b/);
    expect(body).toMatch(/background:\s*var\(--win-bg\)/);
    expect(body).toMatch(/color:\s*var\(--label\)/);
    expect(body).toMatch(/font:\s*13px\/1\.38 var\(--font\)/);
  });

  it("keeps no prototype-only tokens or toggles", () => {
    expect(css).not.toMatch(/--(wall|desk|chrome)-|data-theme|data-contrast/);
  });

  it("blurs only through --glass-blur, or turns the blur off", () => {
    const filters = css.match(/backdrop-filter\s*:[^;}]+/g) ?? [];
    expect(filters.length).toBeGreaterThan(0);
    for (const f of filters) expect(f).toMatch(/:\s*(var\(--glass-blur\)|none)\s*$/);
  });

  it("ports the component treatments of 02-contrast.css under Increase Contrast", () => {
    const more = mediaBodies(css).filter(([q]) => q === "(prefers-contrast: more)").map(([, body]) => body).join("\n");
    for (const c of ["np-badge", "np-lang", "np-agent", "np-prov--chip", "np-token"]) expect(more).toMatch(new RegExp(`\\.${c}\\b[^{]*\\{[^}]*inset 0 0 0 1px currentColor`));
    expect(more).toMatch(/:focus-visible\s*\{\s*outline:\s*3px solid var\(--accent\)/);
    for (const c of ["np-btn", "np-popup select", "np-field__input", "np-check__box", "np-radio__dot", "np-toggle__track"])
      expect(more).toMatch(new RegExp(`\\.${c}\\b[^{]*\\{[^}]*inset 0 0 0 1px var\\(--ctrl-border\\)`));
    expect(more).toMatch(/\.np-btn--primary\s*\{\s*box-shadow:\s*none/);
    expect(more).toMatch(/\.np-sidebar[^{]*\.np-menu[^{]*\.np-pop[^{]*\{[^}]*backdrop-filter:\s*none/);
  });

  it.each(["(prefers-reduced-transparency: reduce)", "(prefers-contrast: more)"])("drops the blur and keeps no backdrop-filter under %s", (query) => {
    expect(rootBlocks(css)[query]["--glass-blur"]).toBe("none");
    for (const [q, body] of mediaBodies(css)) if (q.includes(query)) expect(body).not.toMatch(/backdrop-filter\s*:(?!\s*none)/);
  });

  it("makes materials opaque under Reduce transparency", () => {
    const rt = rootBlocks(css)["(prefers-reduced-transparency: reduce)"];
    for (const t of ["--side-bg", "--glass-bg", "--glass-bg-strong"]) expect(rt[t]).not.toMatch(/rgba|transparent/);
  });

  it("stops motion under Reduce motion except the row spinner and level meters", () => {
    const body = mediaBodies(css).find(([q]) => q === "(prefers-reduced-motion: reduce)")?.[1] ?? "";
    expect(body).toMatch(/transition-duration:\s*0s !important/);
    expect(body).toMatch(/animation-duration:\s*0s !important/);
    expect(body).toMatch(/:not\(\.np-spin\)/);
    expect(body).toMatch(/:not\(\.np-meter \*\)/);
  });
});

// #1377, #1536: secondary text is drawn on more than the content background (window, sidebar, selected and tinted rows,
// glass popovers); in every appearance it meets AA 4.5:1 on each, composited the way the app stacks them.
describe("secondary text (--label-2)", () => {
  /** Lay each surface over the one before it, bottom first: the opaque colour the text is drawn on. */
  const stack = (t: Tokens, ...layers: string[]) => layers.slice(1).reduce((base, l) => compositeColor(value(t, l), base), value(t, layers[0]));
  // Reduce transparency points the glass at another token: var(--card-bg)
  const value = (t: Tokens, name: string): string => t[name].replace(/^var\((--[\w-]+)\)$/, (_, ref: string) => value(t, ref));
  // not --match: the Find highlight draws its words in --label (.np-hl-match, checked below), never in --label-2
  const TINTS = ["--sel-unemph", "--sel-accent", "--evidence", "--diff-ins", "--diff-del", "--error-tint", "--warning-tint", "--success-tint", "--info-tint"];
  const surfaces = (t: Tokens): [string, string][] => [
    ...["--content-bg", "--card-bg", "--win-bg"].map((s): [string, string] => [s, value(t, s)]),
    ["--side-bg over --win-bg", stack(t, "--win-bg", "--side-bg")],
    ["--glass-bg over --win-bg", stack(t, "--win-bg", "--glass-bg")],
    ["--glass-bg-strong over --win-bg", stack(t, "--win-bg", "--glass-bg-strong")],
    // a selected or hovered sidebar row carries its count badge in --label-2
    ["--sel-unemph over --side-bg", stack(t, "--win-bg", "--side-bg", "--sel-unemph")],
    ["--sel-accent over --side-bg", stack(t, "--win-bg", "--side-bg", "--sel-accent")],
    ...TINTS.flatMap((tint) => ["--content-bg", "--win-bg"].map((s): [string, string] => [`${tint} over ${s}`, stack(t, s, tint)])),
  ];
  const failures = (t: Tokens) =>
    surfaces(t).flatMap(([name, bg]) => {
      const ratio = contrastRatio(t["--label-2"], bg);
      return ratio < 4.5 ? [`--label-2 on ${name}: ${ratio.toFixed(2)} < 4.5`] : [];
    });
  const APPEARANCES = ["LIGHT", "DARK", "LIGHT_CONTRAST", "DARK_CONTRAST"] as const;

  it.each(APPEARANCES.flatMap((a) => [false, true].map((opaque) => [a, opaque] as const)))(
    "meets AA 4.5:1 on every surface in %s (Reduce transparency %s)",
    (appearance, opaque) => {
      expect(failures(resolveTokens(css, appearance, opaque))).toEqual([]);
    },
  );

  it("is the lightest black that passes in default light: .55 misses on the selected sidebar row, .50 everywhere", () => {
    const light = resolveTokens(css, "LIGHT");
    expect(light["--label-2"]).toBe("rgba(0,0,0,.56)");
    // the value before #1377: 3.98 on white
    expect(failures({ ...light, "--label-2": "rgba(0,0,0,.50)" })).toContain("--label-2 on --content-bg: 3.98 < 4.5");
    expect(failures({ ...light, "--label-2": "rgba(0,0,0,.55)" })).toContain("--label-2 on --sel-unemph over --side-bg: 4.48 < 4.5");
  });

  // #1536: dark and Increase Contrast take the smallest step from their old values that passes; one step less fails
  it.each([
    ["DARK", "rgba(255,255,255,.59)", "rgba(255,255,255,.58)", "--label-2 on --diff-ins over --win-bg: 4.43 < 4.5"],
    ["LIGHT_CONTRAST", "#5E5E5E", "#5F5F5F", "--label-2 on --sel-accent over --side-bg: 4.44 < 4.5"],
    ["DARK_CONTRAST", "#B2B2B2", "#B1B1B1", "--label-2 on --diff-ins over --win-bg: 4.47 < 4.5"],
  ] as const)("is the smallest passing step in %s: %s, not %s", (appearance, value, step, miss) => {
    const t = resolveTokens(css, appearance);
    expect(t["--label-2"]).toBe(value);
    expect(failures({ ...t, "--label-2": step })).toContain(miss);
  });

  // the Find highlight sits on transcript rows (--content-bg), hovered (--sel-unemph) or playing (--sel-accent)
  it("draws Find matches in --label at 4.5:1 on every transcript row, so the highlight never carries secondary text", () => {
    const base = readFileSync(fileURLToPath(new URL("./components/00-base.css", import.meta.url)), "utf8");
    // WebKit draws <mark> black: 3.57:1 on the dark highlight before #1536
    expect(base).toMatch(/\.np-hl-match \{[^}]*\bcolor: var\(--label\);/);
    const misses = APPEARANCES.flatMap((appearance) => {
      const t = resolveTokens(css, appearance);
      const rows: [string, string][] = [["--content-bg", stack(t, "--content-bg", "--match")], ...["--sel-unemph", "--sel-accent"].map((r): [string, string] => [r, stack(t, "--content-bg", r, "--match")])];
      return rows.flatMap(([row, bg]) => (contrastRatio(t["--label"], bg) < 4.5 ? [`${appearance} on ${row}: ${contrastRatio(t["--label"], bg).toFixed(2)}`] : []));
    });
    expect(misses).toEqual([]);
    // the dark highlight before #1536 misses on a playing row
    const dark = resolveTokens(css, "DARK");
    expect(contrastRatio(dark["--label"], stack({ ...dark, "--match": "rgba(255,214,10,.38)" }, "--content-bg", "--sel-accent", "--match"))).toBeLessThan(4.5);
  });

  // text moved from --label-3 to --label-2 gains contrast on every surface in every appearance, so no appearance gets worse
  it.each(APPEARANCES)("reads at least as well as --label-3 on every surface (%s)", (appearance) => {
    const t = resolveTokens(css, appearance);
    for (const [name, bg] of surfaces(t)) expect(contrastRatio(t["--label-2"], bg), name).toBeGreaterThanOrEqual(contrastRatio(t["--label-3"], bg));
  });

  it("keeps --label-3 off text: component sheets use it only for icons, rules, fills and disabled controls", () => {
    const src = fileURLToPath(new URL("..", import.meta.url));
    const sheets = (readdirSync(src, { recursive: true }) as string[]).filter((f) => f.endsWith(".css") && !/(^|\/)tokens\.css$/.test(f));
    // non-text uses (WCAG 1.4.11 icons and graphics, decoration) and inactive controls, which 1.4.3 exempts
    const allowed = new Set([
      ".rp-countdown span", ".cw-seg__text.is-lowconf", ".e-agrow__grip", ".fr-perm__icon", ".e-status--off .e-status__icon",
      ".np-search__icon", ".np-prov--chip .np-ic", ".np-empty__glyph", ".lb-audiodel",
      ".np-prov:disabled", ".np-prov.is-disabled", ".ak-ref:disabled",
    ]);
    const offenders: string[] = [];
    for (const f of sheets) {
      const text = readFileSync(`${src}/${f}`, "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
      for (const [, selectors, body] of text.matchAll(/([^{}]+)\{([^{}]*)\}/g))
        if (/var\(--label-3\)/.test(body)) for (const s of selectors.split(",")) if (!allowed.has(s.trim())) offenders.push(`${f}: ${s.trim()}`);
    }
    expect(offenders).toEqual([]);
  });
});

/** [query, body] of each top-level @media block. */
function mediaBodies(text: string): [string, string][] {
  const src = text.replace(/\/\*[\s\S]*?\*\//g, "");
  const out: [string, string][] = [];
  for (let i = src.indexOf("@media"); i >= 0; i = src.indexOf("@media", i + 1)) {
    const open = src.indexOf("{", i);
    let depth = 1;
    let j = open + 1;
    for (; depth > 0; j++) depth += src[j] === "{" ? 1 : src[j] === "}" ? -1 : 0;
    out.push([src.slice(i + 6, open).trim(), src.slice(open + 1, j - 1)]);
    i = j;
  }
  return out;
}
