import { Activity, useState, type ReactNode } from "react";
import type { OpenStock, ResearchTab, TdxStatus } from "../research.ts";
import { DocumentPanel, NewsPanel, PolicyPanel } from "./research/NewsPanels.tsx";
import { BoardsPanel } from "./research/BoardsPanel.tsx";
import { UnusualPanel } from "./research/UnusualPanel.tsx";
import "./MarketBoard.css";

const tabs = [["news", "快讯 · 彭博"], ["policy", "部委政策"], ["documents", "公告 · 研报"], ["boards", "龙虎榜 · 涨停"], ["unusual", "盘中异动"]] as const;

export default function ResearchWorkbench({ tab, setTab, open, follow, followed, trading, status, toggle, statusError, showTdx, navigationError }: {
  tab: ResearchTab; setTab: (tab: ResearchTab) => void; open: OpenStock;
  follow: (market: string, code: string) => Promise<void>; followed: ReadonlySet<string>;
  trading: boolean; status?: TdxStatus; toggle: (enabled: boolean) => void; statusError: string; showTdx: number; navigationError: string;
}) {
  const [visited, setVisited] = useState<ResearchTab[]>([tab]);
  const ids = visited.includes(tab) ? visited : [...visited, tab];
  if (ids !== visited) setVisited(ids);
  const panels: Record<ResearchTab, ReactNode> = {
    news: <NewsPanel open={open} />,
    policy: <PolicyPanel />,
    documents: <DocumentPanel open={open} />,
    boards: <BoardsPanel open={open} />,
    unusual: <UnusualPanel open={open} follow={follow} followed={followed} status={status} toggle={toggle} trading={trading} statusError={statusError} showTdx={showTdx} />,
  };
  return <main className="market-board research-workbench" aria-label="资讯与异动工作台">
    <nav className="mb-tabs research-tabs" aria-label="资讯与异动页面">{tabs.map(([id, text]) =>
      <button key={id} type="button" aria-pressed={tab === id} onClick={() => setTab(id)}>{text}</button>)}</nav>
    {navigationError ? <div className="research-warning" role="alert">{navigationError}</div> : null}
    {ids.map((id) => <Activity key={id} mode={tab === id ? "visible" : "hidden"}>{panels[id]}</Activity>)}
  </main>;
}
