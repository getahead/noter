import type { Ref } from "react";

import { Icon } from "../icons";
import { base, cx, type Common } from "./attrs";

/** A choice with `group` sits under that group's header (consecutive choices share one). */
export type Choice = string | { value: string; label: string; disabled?: boolean; group?: string };
export const choiceValue = (c: Choice) => (typeof c === "string" ? c : c.value);
export const choiceLabel = (c: Choice) => (typeof c === "string" ? c : c.label);

const groupOf = (c: Choice) => (typeof c === "string" ? undefined : c.group);
/** Consecutive choices of the same group, in order. */
const runs = (options: Choice[]) =>
  options.reduce<[string | undefined, Choice[]][]>((acc, c) => {
    const last = acc.at(-1);
    if (last && last[0] === groupOf(c)) last[1].push(c);
    else acc.push([groupOf(c), [c]]);
    return acc;
  }, []);

export interface PopupButtonProps extends Common {
  options: Choice[];
  value: string;
  /** form (24 high), toolbar (on glass) or inline (borderless, in table cells). */
  variant?: "form" | "toolbar" | "inline";
  /** default, open, focus, disabled or mixed (Anna +1), set by the owner. */
  state?: string;
  /** The VoiceOver name; the control reads it with its current value. */
  label?: string;
  disabled?: boolean;
  onAction?: (value: string) => void;
  /** The root element, for an owner that measures the layout (the segmented control's fallback). */
  ref?: Ref<HTMLSpanElement>;
}

// @cpt-dod:cpt-noter-dod-ui-primitives-controls:p1
/** popup-button: a native select, so Space or ↓ opens it, type-ahead works and Return chooses. */
export function PopupButton({ options, value, variant = "form", label, disabled, onAction, id, ref, ...o }: PopupButtonProps) {
  // @cpt-begin:cpt-noter-algo-ui-primitives-fit-labels:p1:inst-tail-truncate
  const current = options.find((c) => choiceValue(c) === value);
  // @cpt-end:cpt-noter-algo-ui-primitives-fit-labels:p1:inst-tail-truncate
  return (
    <span ref={ref} className={cx("np-popup", `np-popup--${variant}`, o.cls)} {...base("popup-button", { ...o, variant })}>
      {/* a long value tail-truncates; the help tag keeps its full text (fit labels › inst-tail-truncate) */}
      <select id={id} aria-label={label} title={current && choiceLabel(current)} disabled={disabled} value={value} onChange={(e) => onAction?.(e.target.value)}>
        {runs(options).map(([group, list]) => {
          const items = list.map((c) => (
            <option key={choiceValue(c)} value={choiceValue(c)} disabled={typeof c !== "string" && c.disabled}>
              {choiceLabel(c)}
            </option>
          ));
          return group ? <optgroup key={group} label={group}>{items}</optgroup> : items;
        })}
      </select>
      <Icon name="updown" size={11} cls="np-popup__chev" />
    </span>
  );
}
