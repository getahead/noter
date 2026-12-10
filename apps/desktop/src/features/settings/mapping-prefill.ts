// The Add Mapping prefill a deep link carries: the brief sheet's **Add Mapping…** opens Settings › Repositories with
// the project key the dialog starts with. Each request opens the dialog once, however often the pane mounts.
import type { Bridge } from "../../app/bridge/bridge";
import type { NavTarget } from "../../core/bindings";

// @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-mapping
export function mappingPrefill(nav: NavTarget | null, seen: WeakSet<object>): string | null {
  if (!nav || nav.type !== "settings" || nav.pane !== "repositories" || seen.has(nav)) return null;
  const key = nav.unmapped_key?.trim();
  if (!key) return null;
  seen.add(nav);
  return key;
}
// @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-mapping

/** Open the Add Mapping dialog with the key a deep link carries, once per request. */
export function openPrefilled(nav: NavTarget | null, seen: WeakSet<object>, sheets: { open: (id: string, props?: Record<string, unknown>) => unknown }, bridge: Bridge): void {
  const key = mappingPrefill(nav, seen);
  if (key) sheets.open("add-mapping", { bridge, sourceKey: key });
}
