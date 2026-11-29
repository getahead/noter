// AG-R1: Agents' toolbar, its live count and the Add Agent pull-down (Security Reviewer, QA, Customer, Finance, Blank).
import { useState } from "react";

import type { AgentTemplate } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { t } from "../../i18n/format";
import { Menu, type MenuItem } from "../../ui/primitives/menu";
import { Popover } from "../../ui/primitives/popover";
import { PullDownButton } from "../../ui/primitives/pull-down-button";
import type { PageToolbarProps } from "../shell/pages";
import { MainToolbar } from "../shell/toolbar";
import { createAgent, useAgents } from "./actions";

const TEMPLATES: [AgentTemplate, MsgKey][] = [["security_reviewer", "agents.tpl.security_reviewer"], ["qa", "agents.tpl.qa"], ["customer", "agents.tpl.customer"], ["finance", "agents.tpl.finance"]];

export function AgentsToolbar({ base, bridge }: PageToolbarProps) {
  const count = useAgents().view?.agents.length ?? null;
  const [menu, setMenu] = useState<HTMLElement | null>(null);
  const add = (tpl: AgentTemplate) => () => (setMenu(null), void createAgent(bridge, tpl));
  const items: MenuItem[] = [...TEMPLATES.map(([tpl, key]) => ({ label: t(key), onSelect: add(tpl) })), { divider: true }, { label: t("agents.tpl.blank"), onSelect: add("blank") }];
  const trailing = (
    <>
      <PullDownButton id="ag-add" icon="plus" label={t("agents.add")} variant="toolbar" open={menu !== null} onAction={() => setMenu(menu ? null : globalThis.document?.getElementById("ag-add") ?? null)} />
      {menu && (
        <Popover variant="item-menu" anchor={menu} align="end" label={t("agents.add")} onClose={() => setMenu(null)}>
          <Menu label={t("agents.add")} onClose={() => setMenu(null)} items={items} />
        </Popover>
      )}
    </>
  );
  return <MainToolbar {...base} region="AG-R1" title={t("agents.title")} subtitle={count === null ? undefined : t("agents.subtitle", { count })} hasSearch={false} trailing={trailing} />;
}
