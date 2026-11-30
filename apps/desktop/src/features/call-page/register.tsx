// Registers the call page with the shell: the Library routes that name a call (`call:<id>:<tab>`) show it, with its
// own toolbar (PC-R1), banner slot (PC-R2) and Call info docked in the inspector slot (PC-R4).
import { registerPage } from "../shell/pages";
import { AgentReviewsView } from "./AgentReviewsView";
import { CallBanners } from "./CallBanners";
import { CallInfo } from "./CallInfo";
import { CallPage } from "./CallPage";
import { CallToolbar } from "./CallToolbar";
import { parseCallKey } from "./logic";
import { OutputsView } from "./OutputsView";
import { views } from "./views";
import { t } from "../../i18n/format";

const at = (key: string) => parseCallKey(key)!;

// Summary (call-page-outputs) registers its view with the page body seam; the page draws it for the `summary` tab.
views.summary = ({ bridge, callId }) => <OutputsView bridge={bridge} callId={callId} />;
// Agent Reviews (copilot) registers its view the same way; `useViews` offers it while the copilot flag is on.
views.agent_reviews = ({ bridge, callId }) => <AgentReviewsView bridge={bridge} callId={callId} />;

registerPage(
  "library",
  {
    title: () => t("callpage.title"),
    render: (route, bridge) => <CallPage bridge={bridge!} callId={at(route.key).callId} tab={at(route.key).tab} span={at(route.key).span} />,
    toolbar: CallToolbar,
    banners: CallBanners,
    inspector: { width: 280, label: "callpage.info", openByDefault: true, render: (route, bridge) => <CallInfo bridge={bridge} callId={at(route.key).callId} /> },
  },
  (route) => parseCallKey(route.key) !== null,
);
