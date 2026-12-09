// Registers Agents with the shell: the seventh section (⌘7), with its own toolbar (AG-R1).
import { t } from "../../i18n/format";
import { registerPage } from "../shell/pages";
import { agentIdOf } from "./actions";
import { AgentsPage } from "./AgentsPage";
import { AgentsToolbar } from "./AgentsToolbar";

registerPage("agents", {
  title: () => t("agents.title"),
  render: (route) => <AgentsPage agentId={agentIdOf(route.key)} />,
  toolbar: AgentsToolbar,
  search: false,
});
