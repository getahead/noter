// MW-R1: the unified toolbar of the prototype's `toolbar()`: Back and Forward in one capsule, the page title and
// subtitle, the page's actions and the search field. At Narrow, actions overflow into » from the trailing side
// and the search field becomes an icon button; Back, the title and the primary action never overflow.
import { useState, type ReactNode } from "react";

import { t } from "../../i18n/format";
import { IconButton } from "../../ui/primitives/icon-button";
import { Menu } from "../../ui/primitives/menu";
import { Popover } from "../../ui/primitives/popover";
import { PushButton } from "../../ui/primitives/push-button";
import { SearchField } from "../../ui/primitives/search-field";
import { Toolbar, ToolbarSpacer } from "../../ui/primitives/toolbar";
import type { Bridge } from "../../app/bridge/bridge";
import { listKey, tagMatches } from "../library/tag-suggest";
import type { PageDef } from "./pages";
import type { Route } from "./history";

export interface ToolbarProps {
  /** The toolbar's region: MW-R1, or the page's own (PC-R1). */
  region?: string;
  title: string;
  /** Replaces the title's text (a title being renamed in place); the heading stays. */
  titleNode?: ReactNode;
  /** The page's centre item (the Call page's view control). */
  center?: ReactNode;
  /** The page's trailing items, after its actions and before the search field. */
  trailing?: ReactNode;
  subtitle?: string;
  actions: NonNullable<PageDef["actions"]>;
  hasSearch: boolean;
  narrow: boolean;
  canBack: boolean;
  canForward: boolean;
  /** The sidebar is hidden or collapsed: its toggle sits here. */
  showToggle: boolean;
  search: string;
  /** The narrow search field is open. */
  searchOpen: boolean;
  onBack: () => void;
  onForward: () => void;
  onToggleSidebar: () => void;
  onSearch: (value: string) => void;
  onRunSearch: (value: string) => void;
  onOpenSearch: () => void;
  onSearchBlur?: () => void;
  /** Tags in use: typing `#` offers them in the search field. */
  tagChoices?: string[];
  /** A tag chosen from the # list. */
  onPickTag?: (tag: string) => void;
}

/** The » menu: the page actions that do not fit at Narrow, opened under the overflow button. */
export function OverflowMenu({ actions, anchor, onClose }: { actions: NonNullable<PageDef["actions"]>; anchor: HTMLElement; onClose: () => void }) {
  return (
    <Popover variant="toolbar-overflow" anchor={anchor} align="end" label={t("shell.more")} onClose={onClose}>
      <Menu
        items={actions.map((a) => ({
          label: a.label,
          checked: a.checked,
          onSelect: () => {
            onClose();
            a.onAction();
          },
        }))}
        onClose={onClose}
      />
    </Popover>
  );
}

// @cpt-dod:cpt-noter-dod-ui-main-window-shell-frame:p1
export function MainToolbar(p: ToolbarProps) {
  const [anchor, setAnchor] = useState<HTMLElement | null>(null);
  const [active, setActive] = useState(-1);
  const matches = tagMatches(p.search, p.tagChoices ?? []);
  const primary = p.actions.filter((a) => a.primary);
  const shown = p.narrow ? primary : p.actions;
  const overflow = p.narrow ? p.actions.filter((a) => !a.primary) : [];
  return (
    <Toolbar region={p.region ?? "MW-R1"}>
      {p.showToggle && <IconButton icon="sidebar" label={t("shell.show_sidebar")} help={t("shell.show_sidebar_help")} onAction={p.onToggleSidebar} />}
      <span className="np-toolbar__nav">
        <IconButton icon="back" label={t("shell.back")} help={t("shell.back_help")} disabled={!p.canBack} onAction={p.onBack} />
        <IconButton icon="forward" label={t("shell.forward")} help={t("shell.forward_help")} disabled={!p.canForward} onAction={p.onForward} />
      </span>
      <div className="np-toolbar__titles">
        <h1 className="np-toolbar__title" title={p.title}>
          {p.titleNode ?? p.title}
        </h1>
        {p.subtitle && <span className="np-toolbar__sub" title={p.subtitle}>{p.subtitle}</span>}
      </div>
      <ToolbarSpacer />
      {p.center && (
        <>
          {p.center}
          <ToolbarSpacer />
        </>
      )}
      {(shown.length > 0 || overflow.length > 0) && (
        <div className="np-toolbar__actions">
          {shown.map((a) => (
            <PushButton key={a.label} label={a.label} icon={a.icon} variant={a.primary ? "primary" : "secondary"} onAction={a.onAction} />
          ))}
          {overflow.length > 0 && (
            <>
              <IconButton id="mw-overflow" icon="ellipsis" label={t("shell.more")} attrs={{ "aria-haspopup": "menu", "aria-expanded": String(anchor !== null) }} onAction={() => setAnchor(anchor ? null : globalThis.document?.getElementById("mw-overflow") ?? null)} />
              {anchor && <OverflowMenu actions={overflow} anchor={anchor} onClose={() => setAnchor(null)} />}
            </>
          )}
        </div>
      )}
      {p.trailing}
      {p.hasSearch &&
        (p.narrow && !p.searchOpen ? (
          <IconButton icon="search" label={t("shell.search")} onAction={p.onOpenSearch} />
        ) : (
          <span
            className="np-toolbar__searchhost"
            onKeyDownCapture={(e) => {
              // ↓ from the field walks into Search results
              if (e.key === "ArrowDown" && !matches.length) {
                const hit = globalThis.document?.querySelector<HTMLElement>(".lb-hit");
                if (hit) (e.preventDefault(), hit.focus());
                return;
              }
              const k = listKey(e.key, active, matches.length);
              if (!k) return;
              e.preventDefault();
              e.stopPropagation();
              const tag = k.pick === undefined ? undefined : matches[k.pick];
              if (tag !== undefined) return void (setActive(-1), p.onPickTag?.(tag));
              if (k.pick !== undefined) return;
              setActive(k.active);
            }}
          >
            <SearchField id="mw-search" cls="np-toolbar__search" placeholder={t("shell.search_placeholder")} value={p.search} onChange={(v) => (setActive(-1), p.onSearch(v))} onEnter={p.onRunSearch} onBlur={() => !p.search && p.onSearchBlur?.()} />
            {matches.length > 0 && (
              <ul className="np-tagpop" role="listbox" aria-label={t("search.tags_list")}>
                {matches.map((x, i) => (
                  <li key={x} role="option" aria-selected={i === active} className="np-tagpop__item" onMouseDown={(e) => (e.preventDefault(), p.onPickTag?.(x))}>
                    {`#${x}`}
                  </li>
                ))}
              </ul>
            )}
          </span>
        ))}
    </Toolbar>
  );
}

/** The page's own toolbar when it registered one, the shell's otherwise. */
export function ToolbarHost({ page, route, bridge, inspectorOpen, onToggleInspector, ...base }: ToolbarProps & { page: PageDef; route: Route; bridge: Bridge; inspectorOpen: boolean; onToggleInspector: () => void }) {
  const Own = page.toolbar;
  return Own ? <Own route={route} bridge={bridge} base={base} inspectorOpen={inspectorOpen} onToggleInspector={onToggleInspector} /> : <MainToolbar {...base} />;
}
