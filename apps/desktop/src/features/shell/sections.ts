import type { NavTarget } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import type { IconName } from "../../ui/icons";
import type { Route, SectionKey } from "./history";

export interface Section {
  key: SectionKey;
  label: MsgKey;
  icon: IconName;
  /** ⌘1 to ⌘8. */
  digit: number;
}

/** The sidebar's eight sections in their three groups (the prototype's SECTIONS). */
export const GROUPS: ReadonlyArray<{ title: MsgKey | null; sections: readonly Section[] }> = [
  {
    title: null,
    sections: [
      { key: "today", label: "section.today", icon: "sun", digit: 1 },
      { key: "ask", label: "section.ask", icon: "bubble", digit: 2 },
    ],
  },
  {
    title: "group.library",
    sections: [
      { key: "library", label: "section.library", icon: "list", digit: 3 },
      { key: "people", label: "section.people", icon: "people", digit: 4 },
      { key: "topics", label: "section.topics", icon: "thread", digit: 5 },
    ],
  },
  {
    title: "group.workspace",
    sections: [
      { key: "activity", label: "section.activity", icon: "inbox", digit: 6 },
      { key: "agents", label: "section.agents", icon: "agent", digit: 7 },
      { key: "performance", label: "section.performance", icon: "gauge", digit: 8 },
    ],
  },
];

export const SECTIONS: readonly Section[] = GROUPS.flatMap((g) => g.sections);

export const sectionOf = (key: SectionKey): Section => SECTIONS.find((s) => s.key === key)!;

/** Return in the search field opens Library › Search results (its page arrives with M3). */
export const searchRoute = (query: string): Route => ({ section: "library", key: ["search", query].join(":") });

/** The words of a Search results route, or null for any other route: the toolbar field shows them on arrival and on Back. */
export const searchWords = (route: Route): string | null =>
  route.section === "library" && route.key.startsWith("search:") ? route.key.slice("search:".length) : null;

/** Where a `nav:request` of the core lands in the main window, or null when another window shows it (Settings, first run). */
export function navRoute(target: NavTarget): Route | null {
  switch (target.type) {
    case "ask":
      // @cpt-begin:cpt-noter-flow-ui-ask-question:p1:inst-open
      return { section: "ask", key: target.thread_id ? `thread:${target.thread_id}` : "root" };
      // @cpt-end:cpt-noter-flow-ui-ask-question:p1:inst-open
    case "today":
    case "activity":
      return { section: target.type, key: "root" };
    case "performance":
      return { section: "performance", key: target.call_id ? `call:${target.call_id}` : "root" };
    case "agents":
      return { section: "agents", key: target.agent_id ? `agent:${target.agent_id}` : "root" };
    case "call_page":
      // @cpt-begin:cpt-noter-flow-ui-call-page-outputs-read-edit:p1:inst-nt-click
      // @cpt-begin:cpt-noter-flow-ui-call-page-outputs-notification:p1:inst-route
      return { section: "library", key: ["call", target.call_id, target.tab, ...(target.span ? [target.span.t0_ms, target.span.t1_ms] : [])].join(":") };
      // @cpt-end:cpt-noter-flow-ui-call-page-outputs-notification:p1:inst-route
      // @cpt-end:cpt-noter-flow-ui-call-page-outputs-read-edit:p1:inst-nt-click
    case "item":
      return { section: "activity", key: ["item", target.item_id].join(":") };
    case "person":
      return { section: "people", key: ["person", target.person_id].join(":") };
    case "topic":
      return { section: "topics", key: ["topic", target.topic_id].join(":") };
    case "settings":
    case "first_run":
    case "delete_old_audio": // a sheet over the current page (D-17), not a route
    case "last_summary": // the core resolves it to the call page before it sends `nav:request`
    case "call_ask": // the call screen focuses its Ask field; not a main-window route
      return null;
  }
}
