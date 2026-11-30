import { useEffect, useEffectEvent, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { eventKey, fmt, marketDate, tone, useResearch, yuan, type EventRow, type Feed, type OpenStock, type TdxStatus } from "../../research.ts";
import { BoardChart } from "../BoardChart.tsx";
import { Feedback, Provenance, Refresh, Segments, Table, TextInput } from "./shared.tsx";

const sources = [["eastmoney", "东方财富异动"], ["tdx", "通达信异动"]] as const;
const modes = [["live", "实时监控"], ["history", "历史明细"], ["stats", "异动统计"]] as const;
const markets = [["SH", "沪市 SH"], ["SZ", "深市 SZ"], ["BJ", "北交所 BJ"]] as const;
const allTypes = [
  [8201, "火箭发射"], [8202, "快速反弹"], [8193, "大笔买入"], [4, "封涨停板"], [32, "打开跌停板"], [64, "有大买盘"],
  [8207, "竞价上涨"], [8209, "高开5日线"], [8211, "向上缺口"], [8213, "60日新高"], [8215, "60日大幅上涨"], [16, "打开涨停板"],
  [8204, "加速下跌"], [8203, "高台跳水"], [8194, "大笔卖出"], [8, "封跌停板"], [128, "有大卖盘"],
  [8208, "竞价下跌"], [8210, "低开5日线"], [8212, "向下缺口"], [8214, "60日新低"], [8216, "60日大幅下跌"],
] as const;
const typeIds = allTypes.map(([id]) => Number(id));
const bearishIds = new Set(typeIds.slice(12));
type Source = typeof sources[number][0];
type EventPage = { rows: EventRow[]; total: number; warning?: string };
type StatRow = { key: string; label: string; date: string; direction: number; count: number };
type Stats = { date: string; rows: StatRow[]; types: string[]; firstStocks: string[]; typeLeaders: Record<string, [string, string]> };
type Filter = { from: string; through: string; market: string; query: string; industry: string; concept: string; minVolume: string; minAmount: string; minChange: string; maxChange: string; labels: string[] };
const emptyFilter: Filter = { from: "", through: "", market: "", query: "", industry: "", concept: "", minVolume: "", minAmount: "", minChange: "", maxChange: "", labels: [] };

function useAutoRefresh(enabled: boolean, seconds: number, reload: () => void) {
  const [left, setLeft] = useState(seconds);
  const refresh = useEffectEvent(reload);
  useEffect(() => {
    if (!enabled) return;
    setLeft(seconds);
    const timer = window.setInterval(() => setLeft((value) => value - 1), 1_000);
    return () => window.clearInterval(timer);
  }, [enabled, seconds]);
  useEffect(() => {
    if (enabled && left <= 0) { refresh(); setLeft(seconds); }
  }, [enabled, left, seconds]);
  return left;
}

export function UnusualPanel({ open, follow, followed, status, toggle, statusError, trading, showTdx }: {
  open: OpenStock; follow: (market: string, code: string) => Promise<void>; followed: ReadonlySet<string>;
  status?: TdxStatus; toggle: (enabled: boolean) => void; statusError: string; trading: boolean; showTdx: number;
}) {
  const [source, setSource] = useState<Source>(showTdx ? "tdx" : "eastmoney");
  const lastTdxCommand = useRef(showTdx);
  useEffect(() => {
    if (showTdx !== lastTdxCommand.current) {
      lastTdxCommand.current = showTdx;
      setSource("tdx");
    }
  }, [showTdx]);
  return <section className="research-view" aria-label="盘中异动">
    <div className="mb-toolbar research-toolbar">
      <Segments options={sources} value={source} set={setSource} label="异动来源" />
      <button type="button" className="mb-action research-collector" aria-pressed={!!status?.enabled} disabled={!status} onClick={() => toggle(!status?.enabled)}>
        通达信采集 · {status?.enabled ? (status.markets.some((item) => item.error) ? "局部异常" : status.trading ? "盘中运行" : "非交易时段暂停") : "未开启"}
      </button>
      {source === "eastmoney" ? <button type="button" className="mb-link" onClick={() => setSource("tdx")}>查看沪深北状态</button> : null}
    </div>
    {statusError ? <div className="research-warning" role="alert">{statusError}</div> : null}
    <div className="research-source" hidden={source !== "eastmoney"}><EastmoneyPanel open={open} followed={followed} active={source === "eastmoney"} trading={trading} /></div>
    <div className="research-source" hidden={source !== "tdx"}><TdxPanel open={open} follow={follow} followed={followed} active={source === "tdx"} status={status} toggle={toggle} /></div>
  </section>;
}

function EastmoneyPanel({ open, followed, active, trading }: { open: OpenStock; followed: ReadonlySet<string>; active: boolean; trading: boolean }) {
  const [mode, setMode] = useState<typeof modes[number][0]>("live");
  const [types, setTypes] = useState(typeIds);
  const [showTypes, setShowTypes] = useState(false);
  const [watchOnly, setWatchOnly] = useState(false);
  const [market, setMarket] = useState("");
  const [page, setPage] = useState(0);
  const [auto, setAuto] = useState(true);
  const [saving, setSaving] = useState(false);
  const [message, setMessage] = useState("");
  const [saveError, setSaveError] = useState("");
  const [filter, setFilter] = useState(emptyFilter);
  const [draft, setDraft] = useState(filter);
  const [days, setDays] = useState(10);
  const live = useResearch(JSON.stringify([types, page, market, watchOnly]), () => invoke<Feed<EventPage>>("research_eastmoney_unusual", { types, page, save: false, market, watchOnly }), active && mode === "live");
  const history = useResearch(JSON.stringify([page, types, watchOnly, market, filter]), () => loadHistory("eastmoney", { ...filter, market }, page, watchOnly, types), active && mode === "history");
  const stats = useResearch(String(days), () => invoke<Stats>("research_unusual_stats", { source: "eastmoney", days }), active && mode === "stats");
  const left = useAutoRefresh(active && auto && trading && mode === "live", 10, () => { if (!live.busy) live.reload(); });
  const data = mode === "live" ? live.data?.data : history.data;
  const rows = data?.rows ?? [];
  const remote = mode === "live" ? live : mode === "history" ? history : stats;
  const updateTypes = (next: number[]) => { setTypes(next); setPage(0); };
  const save = () => {
    setSaving(true); setMessage(""); setSaveError("");
    void invoke<Feed<EventPage>>("research_eastmoney_unusual", { types: typeIds, page: 0, save: true, market: "", watchOnly: false }).then((result) => {
      setMessage(`已存入 ${result.data.total} 条新异动`);
      if (result.data.warning) setSaveError(result.data.warning);
      live.reload();
      history.reload();
      stats.reload();
    }).catch((error: unknown) => setSaveError(String(error))).finally(() => setSaving(false));
  };
  return <>
    <div className="mb-toolbar research-toolbar">
      <Segments options={modes} value={mode} set={(value) => { setMode(value); setPage(0); }} label="东方财富异动视图" />
      {mode !== "stats" ? <>
        <label className="research-check"><input type="checkbox" checked={watchOnly} onChange={(event) => { setWatchOnly(event.currentTarget.checked); setPage(0); }} />仅自选</label>
        <MarketSelect market={market} set={(value) => { setMarket(value); setPage(0); }} />
        <button className="mb-action" type="button" onClick={() => setShowTypes(!showTypes)} aria-expanded={showTypes}>异动类型 ({types.length}/22)</button>
      </> : <Days value={days} set={setDays} />}
      {mode === "live" ? <label className="research-check"><input type="checkbox" checked={auto} onChange={(event) => setAuto(event.currentTarget.checked)} />{!trading ? "非交易时段暂停" : auto ? `${left}s 自动刷新` : "10s 自动刷新"}</label> : null}
      <Provenance fetchedAt={mode === "live" ? live.data?.fetchedAt : undefined} live={mode === "live" && trading && !!live.data} warning={!!remote.error || !!data?.warning}>东方财富 · {mode === "live" ? data?.warning ? "交易日待确认" : rows[0]?.date || "实时行情" : "本地历史"}</Provenance>
      <button className="mb-action" type="button" onClick={save} disabled={saving}>{saving ? "正在存入…" : "存入历史"}</button>
      <Refresh busy={remote.busy} run={remote.reload} />
    </div>
    {showTypes && mode !== "stats" ? <div className="research-type-panel mb-card">
      <div className="research-inline">{[["全选", typeIds], ["仅看多", typeIds.filter((id) => !bearishIds.has(id))], ["仅看空", typeIds.filter((id) => bearishIds.has(id))], ["清空", []]].map(([title, ids]) =>
        <button className="mb-action" key={String(title)} type="button" onClick={() => updateTypes(ids as number[])}>{title}</button>)}</div>
      <div className="research-checkbox-list">{allTypes.map(([id, title]) => <label className={`research-check research-tag ${bearishIds.has(id) ? "bear" : "bull"}`} key={id}>
        <input type="checkbox" checked={types.includes(id)} onChange={() => updateTypes(types.includes(id) ? types.filter((value) => value !== id) : [...types, id])} />{title}
      </label>)}</div>
    </div> : null}
    {message ? <div className="research-info" role="status">{message}</div> : null}
    {saveError ? <div className="research-warning" role="alert">{saveError}</div> : null}
    {data?.warning ? <div className="research-warning" role="status">{data.warning}</div> : null}
    <div className="research-body">
      {mode === "history" ? <HistoryFilters filter={draft} set={setDraft} submit={() => { setPage(0); setFilter(draft); }} /> : null}
      {mode === "stats" ? <StatsContent remote={stats} open={open} source="eastmoney" /> : <section className="mb-card">
        <header className="mb-card-head"><h2>{mode === "live" ? "东方财富实时异动" : "东方财富历史明细"}</h2><span>{data ? `${data.total} 条` : ""}</span></header>
        <Feedback busy={remote.busy} error={remote.error} hasData={!!rows.length} retry={remote.reload} empty={types.length ? mode === "live" ? "当前筛选暂无异动" : "没有符合筛选的历史异动" : "请选择至少一个异动类型"} />
        <EventTable rows={rows} open={open} followed={followed} context={mode === "history" ? "东方财富异动 · 历史明细" : "东方财富异动 · 实时监控"} />
        {data ? <Pager page={page} set={setPage} total={data.total} size={mode === "live" ? 100 : 50} /> : null}
      </section>}
    </div>
  </>;
}

function Days({ value, set, tdx = false }: { value: number; set: (days: number) => void; tdx?: boolean }) {
  return <select className="mb-input" aria-label="统计窗口" value={value} onChange={(event) => set(Number(event.currentTarget.value))}>
    {(tdx ? [5, 10, 20, 30] : [5, 10, 20]).map((days) => <option key={days} value={days}>近 {days} 日</option>)}
  </select>;
}

function MarketSelect({ market, set }: { market: string; set: (value: string) => void }) {
  return <select className="mb-input" aria-label="异动市场" value={market} onChange={(event) => set(event.currentTarget.value)}><option value="">全市场</option>
    {markets.map(([id, title]) => <option key={id} value={id}>{title}</option>)}
  </select>;
}

function loadHistory(source: Source, filter: Filter, page: number, watchOnly = false, types: number[] | null = null) {
  const numeric = (value: string) => value && Number.isFinite(Number(value)) ? Number(value) : null;
  return invoke<EventPage>("research_unusual_history", { source, page, filter: { ...filter,
    minVolume: numeric(filter.minVolume), minAmount: numeric(filter.minAmount), minChange: numeric(filter.minChange), maxChange: numeric(filter.maxChange), watchOnly, types,
  } });
}

function HistoryFilters({ filter, set, submit, tdx, types = [] }: { filter: Filter; set: (filter: Filter) => void; submit: () => void; tdx?: boolean; types?: string[] }) {
  const update = (key: keyof Filter, value: string | string[]) => set({ ...filter, [key]: value });
  return <form className="research-inline research-filters mb-card" onSubmit={(event) => { event.preventDefault(); submit(); }}>
    <label>起始（北京时间） <TextInput type="datetime-local" label="开始时间" value={filter.from} set={(value) => update("from", value)} /></label>
    <label>截止（北京时间） <TextInput type="datetime-local" label="结束时间" value={filter.through} set={(value) => update("through", value)} /></label>
    <TextInput value={filter.query} set={(value) => update("query", value)} label="代码或名称" placeholder="代码或名称" />
    {tdx ? <><MarketSelect market={filter.market} set={(value) => update("market", value)} />
      <details className="research-disclosure"><summary>异动类型 {filter.labels.length ? `(${filter.labels.length})` : ""}</summary><div className="research-checkbox-list">
        {types.map((label) => <label className="research-check" key={label}><input type="checkbox" checked={filter.labels.includes(label)} onChange={() => update("labels", filter.labels.includes(label) ? filter.labels.filter((value) => value !== label) : [...filter.labels, label])} />{label}</label>)}
        {!types.length ? <span>暂无已收录类型</span> : null}
      </div></details></> : <>
      {([["minVolume", "最小手数"], ["minAmount", "最小金额（元）"], ["minChange", "最小涨跌幅（%）"], ["maxChange", "最大涨跌幅（%）"], ["industry", "行业"], ["concept", "概念"]] as const).map(([key, label]) =>
        <TextInput key={key} label={label} placeholder={label} value={filter[key]} set={(value) => update(key, value)} type={key === "industry" || key === "concept" ? "text" : "number"} step="any" />)}
    </>}
    <button className="mb-action primary" type="submit">查询</button>
  </form>;
}

function Pager({ page, set, total, size }: { page: number; set: (page: number) => void; total: number; size: number }) {
  const last = Math.max(1, Math.ceil(total / size));
  return <div className="research-inline research-pager">
    <button type="button" className="mb-action" disabled={!page} onClick={() => set(page - 1)}>上一页</button><span>{page + 1} / {last}</span>
    <button type="button" className="mb-action" disabled={page + 1 >= last} onClick={() => set(page + 1)}>下一页</button>
  </div>;
}

function EventTable({ rows, open, follow, followed, context }: {
  rows: EventRow[]; open: OpenStock; follow?: (market: string, code: string) => Promise<void>; followed: ReadonlySet<string>; context: string;
}) {
  const [error, setError] = useState("");
  const [pending, setPending] = useState<string>();
  if (!rows.length) return null;
  return <>{error ? <div className="research-warning" role="alert">{error}</div> : null}
    <Table sticky headers={follow ? ["标的", "日期", "时间", "异动类型", "数值", "操作"] : ["标的", "日期", "时间", "异动类型", "价格", "涨跌幅", "手数", "金额", "行业 / 概念", "操作"]}>
      {rows.map((row) => {
        const key = `${row.market}:stock:${row.code}`;
        return <tr key={eventKey(row)}><td><button className="mb-link research-stock" type="button" onClick={() => open(row.market, row.code, context)}>
          <span className="research-tag">{row.market}</span> <b>{row.name || row.code}</b> <small>{row.code}</small></button></td>
          <td>{row.date || "—"}</td><td>{row.time}</td><td><span className={`research-tag ${tone(row.direction)}`}>{row.typeName}</span></td>
          {follow ? <td>{row.value || "—"}</td> : <><td>{fmt(row.price)}</td><td className={tone(row.changePercent)}>{fmt(row.changePercent, "%")}</td>
            <td>{fmt(row.volume)}</td><td>{yuan(row.amount)}</td><td title={row.concepts.join(" · ")}>{[row.industry, ...row.concepts.slice(0, 3)].filter(Boolean).join(" · ") || "—"}</td></>}
          <td className="research-actions"><button className="mb-link" type="button" onClick={() => open(row.market, row.code, context)}>看盘 ↗</button>
            {follow ? <>
              <button className="mb-link" type="button" onClick={() => open(row.market, row.code, context, true)}>分时</button>
              <button className="mb-link" type="button" disabled={followed.has(key) || !!pending} onClick={() => {
                setPending(key); setError(""); void follow(row.market, row.code).catch((error: unknown) => setError(String(error))).finally(() => setPending(undefined));
              }}>{followed.has(key) ? "已自选" : pending === key ? "添加中…" : "+ 自选"}</button>
            </> : null}
          </td>
        </tr>;
      })}
    </Table>
  </>;
}

function TdxPanel({ open, follow, followed, status, toggle, active }: {
  open: OpenStock; follow: (market: string, code: string) => Promise<void>; followed: ReadonlySet<string>;
  status?: TdxStatus; toggle: (enabled: boolean) => void; active: boolean;
}) {
  const [days, setDays] = useState(10);
  const [auto, setAuto] = useState(true);
  const [filter, setFilter] = useState(emptyFilter);
  const [draft, setDraft] = useState(filter);
  const [page, setPage] = useState(0);
  const stats = useResearch(String(days), () => invoke<Stats>("research_unusual_stats", { source: "tdx", days }), active);
  const history = useResearch(JSON.stringify([page, filter]), () => loadHistory("tdx", filter, page), active);
  const reload = () => { if (!stats.busy) stats.reload(); if (!history.busy) history.reload(); };
  const left = useAutoRefresh(active && auto, 60, reload);
  const rows = history.data?.rows ?? [];
  return <>
    <div className="mb-toolbar research-toolbar research-tdx-status">
      {markets.map(([id, title], index) => {
        const cursor = status?.markets[index];
        const text = !status ? "读取中" : !status.enabled ? "采集未开启" : cursor?.error ? `分页中断 · 保留游标 #${cursor.next} 下轮续读` : cursor?.ready ? `基线就绪 · 游标 #${cursor.next} · ${status.trading ? "增量监控" : "休市暂停"}` : status.trading ? "首轮建立基线中（不补发）" : "等待交易时段建立基线";
        return <span key={id} title={cursor?.error ?? undefined}><Provenance warning={!!status?.enabled && !!cursor?.error} live={!!status?.trading && !!cursor?.ready}>{title} · {text}</Provenance></span>;
      })}
      <Days value={days} set={setDays} tdx />
      <label className="research-check"><input type="checkbox" checked={auto} onChange={(event) => setAuto(event.currentTarget.checked)} />{auto ? `${left}s 自动刷新` : "60s 自动刷新"}</label>
      <Refresh busy={stats.busy || history.busy} run={reload} />
    </div>
    <div className="research-body">
      {!status?.enabled && status ? <div className="research-info">通达信采集已关闭。<button className="mb-link" type="button" onClick={() => toggle(true)}>开启盘中采集</button></div> : null}
      <StatsContent remote={stats} open={open} source="tdx" />
      <section className="mb-card"><header className="mb-card-head"><h2>异动明细</h2><span>{history.data ? `${history.data.total} 条` : ""}</span></header>
        <HistoryFilters filter={draft} set={setDraft} submit={() => { setPage(0); setFilter(draft); }} tdx types={stats.data?.types} />
        <Feedback busy={history.busy} error={history.error} hasData={!!rows.length} retry={history.reload} empty="本地没有符合筛选的通达信异动" />
        <EventTable rows={rows} open={open} follow={follow} followed={followed} context="通达信异动 · 明细" />
        {history.data ? <Pager page={page} set={setPage} total={history.data.total} size={50} /> : null}
      </section>
    </div>
  </>;
}

type Bins = { key: string; label: string; bull: number; bear: number; neutral: number; total: number; dates: Set<string> };

function bins(rows: StatRow[], identify: (row: StatRow) => string, label: (row: StatRow) => string): Bins[] {
  const items = new Map<string, Bins>();
  for (const row of rows) {
    const key = identify(row);
    const item = items.get(key) ?? { key, label: label(row), bull: 0, bear: 0, neutral: 0, total: 0, dates: new Set<string>() };
    item[tone(row.direction)] += row.count; item.total += row.count; item.dates.add(row.date); items.set(key, item);
  }
  return [...items.values()].sort((a, b) => b.total - a.total || a.key.localeCompare(b.key));
}

function StatsContent({ remote, source, open }: { remote: { data?: Stats; busy: boolean; error?: string; reload: () => void }; source: Source; open: OpenStock }) {
  const [selection, setSelection] = useState<{ key: string; label: string } | null>(null);
  const [distributionDate, setDistributionDate] = useState("");
  const tdx = source === "tdx";
  const stats = remote.data;
  const rows = stats?.rows ?? [];
  const today = stats?.date ?? marketDate();
  const stocks = rows.filter((row) => row.key.includes(":"));
  const byStock = bins(stocks, (row) => row.key, (row) => row.label || row.key.split(":")[1]);
  const marketRows = stocks.filter((row) => row.date === today);
  const days = rows.filter((row) => row.key === "日");
  const daily = days.filter((row) => row.date === today);
  const daysOnFile = [...new Set(days.map((row) => row.date))].sort();
  const todayBins = bins(daily, () => "day", () => "今日")[0];
  const activity = stats ? new Set(marketRows.map((row) => row.key)).size : null;
  const groups = [
    { name: "异动活跃个股", data: byStock.slice(0, 12), key: "stock" },
    ...["行业", "概念"].map((name) => ({ name: `异动活跃${name}`, data: bins(rows.filter((row) => row.key === name), (row) => row.label, (row) => row.label).slice(0, 12), key: name })),
  ];
  const trendRows = selection && !tdx ? rows.filter((row) => selection.key === "stock" ? row.key === selection.label : row.key === selection.key && row.label === selection.label) : days;
  const distribution = daysOnFile.includes(distributionDate) ? distributionDate : daysOnFile[daysOnFile.length - 1] ?? today;
  const byType = bins(rows.filter((row) => row.key === "类型" && (tdx || row.date === distribution)), (row) => row.label, (row) => row.label).slice(0, 12);
  const firstKeys = new Set(stats?.firstStocks ?? []);
  const first = byStock.filter((item) => firstKeys.has(item.key));
  const marketBreakdown = markets.map(([id, label]) => [label, first.filter((item) => item.key.startsWith(`${id}:`)).length] as const);
  const trend = bins(trendRows, (row) => row.date, (row) => row.date).sort((a, b) => a.key.localeCompare(b.key));
  const byTime = bins(rows.filter((row) => row.key === "分时"), (row) => row.label, (row) => row.label);
  return <>
    <Feedback busy={remote.busy} error={remote.error} hasData={!!rows.length} retry={remote.reload} empty={tdx ? "统计窗口内暂无已采集的增量异动" : "统计窗口内暂无已保存的东财异动"} />
    {tdx && stats ? <div className="research-kpis five">{[["今日异动总数", todayBins?.total ?? 0], ["利好异动", todayBins?.bull ?? 0], ["利空异动", todayBins?.bear ?? 0], ["中性异动", todayBins?.neutral ?? 0], ["活跃股票数", activity ?? 0]].map(([label, count], index) =>
      <div className="mb-card" key={label}><span>{label}</span><strong className={index === 1 ? "bull" : index === 2 ? "bear" : ""}>{count}</strong>{index === 4 && todayBins ? <MiniBar item={todayBins} /> : null}</div>)}</div> : null}
    {!tdx && stats && rows.length ? <div className="research-grid three">{groups.map((group) => <section className="mb-card" key={group.key}>
      <header className="mb-card-head"><h2>{group.name} Top</h2></header>
      <RankBars values={group.data} onSelect={(item) => setSelection({ key: group.key, label: item.key })} selected={selection?.key === group.key ? selection.label : ""} />
    </section>)}</div> : null}
    {stats && rows.length ? <div className={`research-grid research-charts ${tdx ? "three" : "two"}`}>
      <section className="mb-card"><header className="mb-card-head"><h2>{!tdx && selection ? `逐日多空趋势 · ${groups.find((group) => group.key === selection.key)?.data.find((row) => row.key === selection.label)?.label ?? selection.label}` : "逐日异动趋势"}</h2>
        {!tdx && selection ? <button className="mb-link" type="button" onClick={() => setSelection(null)}>全部</button> : null}</header>
        {trend.length ? <><div className="research-inline research-card-pad"><span>总数</span><span className="bull">利好</span><span className="bear">利空</span></div>
          <BoardChart title="异动逐日趋势" labels={trend.map((row) => row.label.slice(5))} lines={[
            { label: "总数", color: "#1756a5", values: trend.map((row) => row.total), bars: tdx },
            { label: "利好", color: "#c82534", values: trend.map((row) => row.bull) },
            { label: "利空", color: "#077b52", values: trend.map((row) => row.bear) },
          ]} unit=" 条" /></> : <Feedback hasData={false} empty="暂无所选维度的趋势" />}
      </section>
      <section className="mb-card"><header className="mb-card-head"><h2>异动类型分布</h2>{tdx ? null :
        <select className="mb-input" aria-label="类型分布记录日期" value={distribution} onChange={(event) => setDistributionDate(event.currentTarget.value)}>
          {[...daysOnFile].reverse().map((date) => <option key={date}>{date}</option>)}
        </select>}</header><RankBars values={byType} leaders={stats.typeLeaders} openLeader={open} /></section>
      {tdx ? <section className="mb-card"><header className="mb-card-head"><h2>今日分时热度</h2><small>11:30–13:00 午休</small></header><HeatChart data={byTime} /></section> : null}
    </div> : null}
    {tdx && stats && rows.length ? <div className="research-grid two">
      <section className="mb-card"><header className="mb-card-head"><h2>近窗口活跃股 Top</h2></header><RankBars values={byStock.slice(0, 15)} stock={open} streakFrom={today} /></section>
      <section className="mb-card"><header className="mb-card-head"><h2>今日首次异动股票</h2></header>
        <div className="research-inline research-card-pad">{marketBreakdown.map(([label, count]) => <span className="research-tag" key={label}>{label} {count}{first.length ? ` · ${fmt(count / first.length * 100, "%")}` : ""}</span>)}</div>
        {first.length ? <div className="research-market-bar" aria-hidden="true">{marketBreakdown.map(([label, count]) => <i key={label} style={{ width: `${count / first.length * 100}%` }} />)}</div> : null}
        <RankBars values={first.slice(0, 15)} stock={open} /></section>
    </div> : null}
  </>;
}

function MiniBar({ item }: { item: Bins }) {
  return <span className="research-mini-bar" title={`利好 ${item.bull} · 利空 ${item.bear} · 中性 ${item.neutral}`}>
    <i style={{ width: `${item.bull / item.total * 100}%` }} /><i style={{ width: `${item.bear / item.total * 100}%` }} /><i style={{ width: `${item.neutral / item.total * 100}%` }} />
  </span>;
}

function RankBars({ values, onSelect, selected, stock, streakFrom, leaders, openLeader }: {
  values: Bins[]; onSelect?: (value: Bins) => void; selected?: string; stock?: OpenStock; streakFrom?: string;
  leaders?: Stats["typeLeaders"]; openLeader?: OpenStock;
}) {
  if (!values.length) return <Feedback hasData={false} empty="暂无数据" />;
  return <ul className="research-rank">{values.map((item) => {
    const [market, code] = item.key.split(":");
    const leader = leaders?.[item.label];
    let streak = 0;
    if (streakFrom) {
      const day = new Date(`${streakFrom}T00:00:00Z`);
      for (let offset = 0; offset <= item.dates.size; offset++) {
        if (item.dates.has(day.toISOString().slice(0, 10))) streak++;
        else if (offset > 0) break;
        day.setUTCDate(day.getUTCDate() - 1);
      }
    }
    return <li key={item.key}>
      <span>{onSelect ? <button type="button" className="mb-link" aria-pressed={selected === item.key} onClick={() => onSelect(item)}>{item.label}</button> : stock ? <button type="button" className="mb-link" onClick={() => stock(market, code, "通达信异动 · 统计")}>{item.label} <small>{code}</small></button> : item.label}
        {leader && openLeader ? <small className="research-leader">领跑 <button className="mb-link" type="button" onClick={() => {
          const [market, code] = leader[0].split(":"); openLeader(market, code, "通达信异动 · 统计");
        }}>{leader[1] || leader[0].split(":")[1]}</button></small> : null}
        {streak > 1 ? <span className="research-tag bull">{streak} 连天</span> : null}</span>
      <MiniBar item={item} /><b>{item.total}</b>
    </li>;
  })}</ul>;
}

function HeatChart({ data }: { data: Bins[] }) {
  const times = ["09:30", "10:00", "10:30", "11:00", "11:30", "13:00", "13:30", "14:00", "14:30", "15:00"];
  const counts = times.map((time) => data.find((row) => row.label === time)?.total ?? 0);
  return <BoardChart title="今日每半小时异动次数" labels={times} lines={[{ label: "异动次数", color: "#1756a5", values: counts, bars: true }]} unit=" 条" dividerBefore={5} />;
}
