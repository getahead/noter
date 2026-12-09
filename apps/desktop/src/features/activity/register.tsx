// Registers Activity with the shell: the sixth section (⌘6).
import { useState } from "react";
import { t } from "../../i18n/format";
import { registerPage } from "../shell/pages";
import { ActivityPage } from "./ActivityPage";
import type { ActivityFilter } from "./activity";

function Page() {
  const [filter, setFilter] = useState<ActivityFilter>("all");
  return <ActivityPage filter={filter} setFilter={setFilter} />;
}

registerPage("activity", { title: () => t("activity.title"), render: () => <Page />, search: false });
