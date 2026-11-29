// ⌘F in the stored transcript remembers the line it was opened from (#1306, m2-speakers-ui ":423"): the handler sits
// in a memoised shortcut table, so it must read the focused line at the moment of the key, not from its render.
import { describe, expect, it, vi } from "vitest";

import type { ShortcutTable } from "../../app/a11y/keys";
import { find, rendered } from "../../ui/testing";
import { buildRows } from "./model";
import { seg } from "./testing";

const { tables, refs } = vi.hoisted(() => ({ tables: [] as ShortcutTable[], refs: [] as { current: unknown }[] }));
vi.mock("../../app/a11y/keys", async (original) => ({
  ...(await original<typeof import("../../app/a11y/keys")>()),
  useWindowShortcuts: (table: ShortcutTable) => void tables.push(table),
}));
// state updaters run at once (a static render never commits them); refs are collected to read what ⌘F stored
vi.mock("react", async (importOriginal) => {
  const react = await importOriginal<typeof import("react")>();
  return {
    ...react,
    useState: <T,>(initial: T | (() => T)) => {
      const [value] = react.useState(initial);
      return [value, (next: T | ((previous: T) => T)) => void (typeof next === "function" ? (next as (previous: T) => T)(value) : next)] as const;
    },
    useRef: (value: unknown) => {
      const ref = react.useRef(value);
      refs.push(ref);
      return ref;
    },
  };
});

import { TranscriptView } from "./transcript-view";

describe("TranscriptView ⌘F return line", () => {
  it("remembers the line focused when ⌘F is pressed, even with the shortcut table from an earlier render", () => {
    const rows = buildRows({ segments: [seg("a", 0), seg("b", 5000)], hypotheses: [], gaps: [], marks: [] }, "stored");
    const tree = rendered(TranscriptView, { variant: "stored", rows, speakers: [], loaded: true });
    const openFind = tables.at(-1)!["Meta+KeyF"]!; // built while no line had focus
    const scroller = find(tree, (p) => p.className === "cw-tv__scroll");
    const line = { getAttribute: (name: string) => (name === "data-segment-id" ? "b" : null) };
    (scroller.props.onFocus as (e: unknown) => void)({ target: { closest: () => line } }); // focus moves to line b

    openFind();
    expect(refs.some((r) => r.current === "a")).toBe(false); // not the first line, the fallback for "no focus yet"
    expect(refs.filter((r) => r.current === "b")).toHaveLength(2); // the focused line, and the line Esc returns to
  });
});
