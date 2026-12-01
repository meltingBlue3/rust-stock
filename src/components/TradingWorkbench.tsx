import { Activity } from "react";
import { tradeTabs, type Editor, type Jump, type PlanSnapshot, type Tab } from "../trading.ts";
import type { AllMarketSessions } from "../types.ts";
import { Journal } from "./trading/Journal.tsx";
import { Plans } from "./trading/Plans.tsx";

export default function TradingWorkbench({ enabled, visible, tab, onTab, journalVersion, plans, error, sessions, detailId, onDetail,
  refreshPlans, openChannels, edit, jump }: {
  enabled: boolean; visible: boolean; tab: Tab; onTab: (value: Tab) => void; journalVersion: number; plans?: PlanSnapshot;
  error: string; sessions: AllMarketSessions | null; detailId: number | null; onDetail: (id: number | null) => void;
  refreshPlans: () => Promise<void>; openChannels: () => void; edit: (draft: Editor) => void; jump: (target: Jump) => void;
}) {
  return <main className="phase4e-workbench" hidden={!visible}>
    <nav className="phase4e-tabs" aria-label="交易计划页签">
      {Object.entries(tradeTabs).map(([key, label]) => <button key={key} type="button" aria-current={key === tab ? "page" : undefined}
        onClick={() => onTab(key as Tab)}>{label}</button>)}
    </nav>
    <Activity mode={visible && tab === "journal" ? "visible" : "hidden"}>
      <Journal enabled={enabled} visible={visible && tab === "journal"} version={journalVersion}
        sessions={sessions} edit={edit} jump={jump} />
    </Activity>
    <Activity mode={visible && tab === "plans" ? "visible" : "hidden"}>
      <Plans enabled={enabled} visible={visible && tab === "plans"} data={plans} loadError={error} sessions={sessions} detailId={detailId}
        onDetail={onDetail} reload={refreshPlans} settings={openChannels} edit={edit} jump={jump} />
    </Activity>
  </main>;
}
