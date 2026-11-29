import { Activity, useEffect, useEffectEvent, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { formatPrice } from "../kline.ts";
import { instrumentKey, instrumentPriceDecimals } from "../quotes.ts";
import {
  count, decimal, direction, fetchedTime, signed, STOCK_SORTS, todayShanghai, yuanToYi,
  type BoardTab, type BoardType, type BoardView, type Constituents, type Constituent,
  type MarketSnapshot, type OpenInstrument, type RefreshMode, type SectorFlow, type SectorPoint,
  type SectorRank, type StockRank, type StockSort, type StockTrendPoint, type StockRankRow,
} from "../marketBoard.ts";
import type { Instrument } from "../types.ts";
import { BoardChart, type TrendSeries } from "./BoardChart.tsx";
import "./MarketBoard.css";

const TABS = [
  { id: "snapshot", label: "市场快照" },
  { id: "industry", label: "行业资金流" },
  { id: "concept", label: "概念资金流" },
  { id: "stock", label: "个股资金流" },
] as const;
const UP = "#c82534";
const DOWN = "#087a54";
const BLUE = "#245ea1";

export default function MarketBoard({ onOpenInstrument }: { onOpenInstrument: OpenInstrument }) {
  const [tab, setTab] = useState<BoardTab>("snapshot");
  const [visited, setVisited] = useState<BoardTab[]>(["snapshot"]);
  return (
    <main className="market-board" aria-label="市场看板">
      <nav className="mb-tabs" aria-label="市场看板视图">
        {TABS.map(({ id, label }) => (
          <button key={id} type="button" aria-pressed={tab === id} onClick={() => {
            if (!visited.includes(id)) setVisited([...visited, id]);
            setTab(id);
          }}>{label}</button>
        ))}
      </nav>
      {TABS.filter(({ id }) => visited.includes(id)).map(({ id }) => (
        <Activity key={id} mode={tab === id ? "visible" : "hidden"}>
          {id === "snapshot" ? <SnapshotView onOpen={onOpenInstrument} />
            : id === "stock" ? <StockFlowView onOpen={onOpenInstrument} />
            : <SectorView boardType={id} onOpen={onOpenInstrument} />}
        </Activity>
      ))}
    </main>
  );
}

function useBoardReplay<T>(fetchView: (date: string | null, mode: RefreshMode) => Promise<BoardView<T>>) {
  const [date, setDate] = useState<string | null>(null);
  const [result, setResult] = useState<{ date: string | null; view: BoardView<T> }>();
  const [failure, setFailure] = useState<{ date: string | null; error: string }>();
  const [busy, setBusy] = useState(false);
  const req = useRef(0);
  const pending = useRef(false);
  const view = result?.date === date ? result.view : undefined;

  async function load(mode: RefreshMode) {
    if (mode === "read" && pending.current) return;
    const id = ++req.current;
    pending.current = true;
    if (mode !== "read") setBusy(true);
    try {
      const data = await fetchView(date, mode);
      if (id !== req.current) return;
      setResult((previous) => {
        // A refresh failure must not replace an already displayed same-mode snapshot.
        if (date === null && data.error && previous?.date === null && hasData(previous.view.data)
          && !hasData(data.data)) return { date, view: { ...previous.view, error: data.error } };
        return { date, view: data };
      });
      setFailure(undefined);
    } catch (error) {
      if (id === req.current) setFailure({ date, error: String(error) });
    } finally {
      if (id === req.current) {
        pending.current = false;
        setBusy(false);
      }
    }
  }

  const reload = useEffectEvent(load);
  useEffect(() => {
    void reload("initial");
    const timer = date === null ? window.setInterval(() => void reload("read"), 15_000) : undefined;
    return () => {
      ++req.current;
      pending.current = false;
      if (timer !== undefined) window.clearInterval(timer);
    };
  }, [date]);

  return {
    date, setDate, view, busy,
    error: (failure?.date === date ? failure.error : undefined) ?? view?.error,
    dates: view?.dates ?? result?.view.dates ?? [],
    refresh: () => void load("manual"),
  };
}

function hasData(data: unknown) {
  return Array.isArray(data) ? data.length > 0 : data != null;
}

type Sample = { tradeDate: string | null; snapMinute: string; fetchedAt: number };
type ReplayControlsProps = {
  date: string | null;
  dates: string[];
  onDate: (date: string | null) => void;
  status?: BoardView<unknown>["status"];
  sample?: Sample;
  latestSample?: Sample;
  source: string;
  error?: string | null;
  busy: boolean;
  refresh: () => void;
};

function ReplayControls({ date, dates, onDate, status, sample, latestSample = sample, source, error, busy, refresh }: ReplayControlsProps) {
  const history = date !== null;
  const readonlySample = sample?.tradeDate === null;
  const missingClose = status === "afterClose" && (!latestSample || latestSample.snapMinute < "15:00");
  const statusLabel = history ? "历史回放 · SQLite 本地回放"
    : error ? "刷新失败"
    : status === "closed" ? sample?.tradeDate ? "非交易日 · 展示最近记录" : "非交易日 · 休市"
    : status === "preopen" ? sample?.tradeDate ? "开盘前 · 展示最近记录" : "开盘前"
    : status === "unknown" ? "交易日待确认"
    : status === "afterClose" ? missingClose ? "已收盘 · 暂无收盘快照" : "已收盘"
    : status === "live" ? "实时" : "正在读取";
  const sourceLabel = history ? ""
    : readonlySample ? ` · ${source} 只读截面`
    : sample?.tradeDate && (status !== "live" || error) ? " · SQLite 本地快照" : ` · ${source}`;
  const timeLabel = sample?.tradeDate
    ? ` · ${sample.tradeDate} ${sample.snapMinute} CST`
    : sample ? ` · 采集 ${fetchedTime(sample.fetchedAt)} CST` : "";

  return (
    <div className="mb-toolbar">
      <div className="mb-buttons" role="group" aria-label="数据模式">
        <button type="button" aria-pressed={!history} onClick={() => onDate(null)}>实时</button>
        <button type="button" aria-pressed={history} onClick={() => {
          if (!history) onDate(dates[0] ?? todayShanghai());
        }}>历史回放</button>
      </div>
      {history ? (
        <>
          <input className="mb-input mono" type="date" aria-label="选择交易日" value={date}
            onChange={(event) => { if (event.target.value) onDate(event.target.value); }} />
          {dates.length > 0 ? (
            <select className="mb-input" aria-label="本地已记录交易日" value={dates.includes(date) ? date : ""}
              onChange={(event) => { if (event.target.value) onDate(event.target.value); }}>
              <option value="" disabled>已有快照日期</option>
              {dates.map((day) => <option key={day} value={day}>● {day}</option>)}
            </select>
          ) : null}
        </>
      ) : null}
      <span className={`mb-provenance ${error || status === "unknown" || missingClose ? "warning" : status === "live" ? "live" : ""}`}
        title={sample ? `采集时间 ${fetchedTime(sample.fetchedAt)} CST` : undefined}>
        <i />{statusLabel}{sourceLabel}{timeLabel}
      </span>
      {history ? <button className="mb-action" type="button" onClick={() => onDate(null)}>回到实时</button>
        : <button className="mb-action primary" type="button" disabled={busy} onClick={refresh}>
            {busy ? "正在刷新…" : "立即刷新"}
          </button>}
    </div>
  );
}

function ReplayEmpty({ date, isTradingDay, dates, busy, error, status, label, endpoint, onDate, refresh }: {
  date: string | null;
  isTradingDay?: boolean | null;
  dates: string[];
  busy: boolean;
  error?: string | null;
  status?: BoardView<unknown>["status"];
  label: string;
  endpoint: string;
  onDate: (date: string | null) => void;
  refresh: () => void;
}) {
  if (busy || (!error && status === undefined)) {
    return (
      <div className="mb-loading" role="status">
        <span className="spinner" aria-hidden="true" />{date ? `正在读取 ${date} 的本地快照…` : `正在加载${label}…`}
        <div className="mb-skeleton" aria-hidden="true"><i /><i /><i /></div>
      </div>
    );
  }
  const history = date !== null;
  const title = error ? `${label}加载失败` : history ? "该日期无记录" : "暂无本地快照";
  const detail = error ? `${history ? "SQLite" : endpoint} · ${error}`
    : history ? `${date} · ${isTradingDay === false ? "非交易日（休市）" : isTradingDay === true
      ? "该交易日无本地采集快照" : "交易日状态待确认"}`
    : status === "unknown" ? "交易日状态待确认，已暂停采集。"
    : status === "closed" ? "当前为非交易日。"
    : status === "afterClose" ? "暂无本交易日收盘快照，可手动刷新。"
    : status === "preopen" ? "尚未到采集时段。" : "等待采集本交易日的快照。";
  return (
    <div className="mb-empty mb-card" role={error ? "alert" : "status"}>
      <h2>{title}</h2>
      <p>{detail}</p>
      <div>
        {history ? <button type="button" className="mb-action primary" onClick={() => onDate(null)}>回到实时</button>
          : <button type="button" className="mb-action primary" onClick={refresh}>{error ? "重试采集" : "立即刷新"}</button>}
        {dates.slice(0, 3).map((day) => (
          <button className="mb-action mono" type="button" key={day} onClick={() => onDate(day)}>{day}</button>
        ))}
      </div>
    </div>
  );
}

function CacheWarning({ error, sample, busy, retry }: {
  error: string;
  sample: Sample;
  busy: boolean;
  retry: () => void;
}) {
  return (
    <div className="mb-warning" role="alert">
      <span><strong>刷新失败</strong> · 保留 {sample.tradeDate ? `${sample.tradeDate} ${sample.snapMinute}` : fetchedTime(sample.fetchedAt)} CST 快照 · {error}</span>
      <button className="mb-action" type="button" disabled={busy} onClick={retry}>立即重试</button>
    </div>
  );
}

function SnapshotView({ onOpen }: { onOpen: OpenInstrument }) {
  const replay = useBoardReplay((date, mode) => date
    ? invoke<BoardView<MarketSnapshot[]>>("market_snapshot_by_date", { date })
    : invoke<BoardView<MarketSnapshot[]>>("market_snapshot_refresh", { mode }));
  const [minute, setMinute] = useState<string | null>(null);
  const [indexError, setIndexError] = useState("");
  const indexRequest = useRef(0);
  useLayoutEffect(() => () => {
    indexRequest.current += 1;
  }, []);
  const samples = replay.view?.data ?? [];
  const found = minute === null ? -1 : samples.findIndex((sample) => sample.snapMinute === minute);
  const selected = found >= 0 ? found : samples.length - 1;
  const point = samples[selected];
  const latest = samples[samples.length - 1];
  const changeDate = (date: string | null) => {
    if (date !== replay.date) {
      indexRequest.current += 1;
      setMinute(null);
      setIndexError("");
      replay.setDate(date);
    }
  };

  async function openIndex(code: string) {
    const request = ++indexRequest.current;
    setIndexError("");
    try {
      const instrument = await invoke<Instrument>("market_snapshot_index", { code });
      if (request === indexRequest.current) onOpen(instrument, "市场快照");
    } catch (error) {
      if (request === indexRequest.current) setIndexError(String(error));
    }
  }

  return (
    <section className="mb-view" aria-label="市场快照">
      <ReplayControls {...replay} onDate={changeDate} status={replay.view?.status} sample={point} latestSample={latest} source="财联社 x-quote" />
      <div className="mb-body">
        {point && latest ? (
          <>
            {replay.error ? <CacheWarning error={replay.error} sample={latest} busy={replay.busy} retry={replay.refresh} /> : null}
            {indexError ? <div className="mb-warning" role="alert">{indexError}</div> : null}
            <div className="mb-indices">
              {point.indices.map((index) => (
                <button type="button" key={index.code} className="mb-card mb-index"
                  onClick={() => void openIndex(index.code)} aria-label={`看盘 ${index.name}`}>
                  <span><b>{index.name}</b><small className="mono">{index.code.toUpperCase()}</small></span>
                  <strong className={`mono ${direction(index.changePercent)}`}>{decimal(index.price)}</strong>
                  <span className={`mono ${direction(index.changePercent)}`}>
                    {signed(index.changePercent, "%")} <small>{signed(index.change)}</small>
                  </span>
                </button>
              ))}
            </div>
            <div className="mb-snapshot-grid">
              <Breadth point={point} />
              <Distribution values={point.distribution} />
            </div>
            {point.tradeDate ? (
              <SnapshotTrend samples={samples} selected={selected} isLatest={minute === null}
                onSelect={(index) => setMinute(samples[index].snapMinute)} onLatest={() => setMinute(null)} />
            ) : null}
            <p className="mb-caption">采集时间 {fetchedTime(point.fetchedAt)} CST</p>
          </>
        ) : (
          <ReplayEmpty {...replay} onDate={changeDate} status={replay.view?.status} isTradingDay={replay.view?.isTradingDay}
            label="财联社市场快照" endpoint="x-quote.cls.cn/quote/index/home" />
        )}
      </div>
    </section>
  );
}

function Breadth({ point }: { point: MarketSnapshot }) {
  const total = Math.max(1, point.riseNum + point.flatNum + point.fallNum + point.suspendNum);
  const metrics = [
    ["上涨占比", decimal(point.upRatio, "%")], ["涨跌比", decimal(point.upDownRatio)],
    ["平均涨幅", signed(point.averageRise, "%")], ["市场情绪", point.sentimentDesc],
    ["涨停", count(point.limitUp)], ["跌停", count(point.limitDown)], ["涨跌停比", decimal(point.limitRatio)],
  ];
  return (
    <section className="mb-card">
      <div className="mb-card-head"><h2>全市场涨跌家数与情绪</h2><span>单位 家</span></div>
      <div className="mb-breadth">
        <div className="mb-breadth-count">
          <b className="mb-up">上涨 {count(point.riseNum)}</b>
          <span>平盘 {count(point.flatNum)} · 停牌 {count(point.suspendNum)}</span>
          <b className="mb-down">下跌 {count(point.fallNum)}</b>
        </div>
        <div className="mb-breadth-strip" aria-hidden="true">
          {[point.riseNum, point.flatNum, point.suspendNum, point.fallNum].map((value, i) => (
            <i key={i} style={{ width: `${value * 100 / total}%` }} />
          ))}
        </div>
        <dl className="mb-metrics">
          {metrics.map(([key, value]) => <div key={key}><dt>{key}</dt><dd>{value}</dd></div>)}
        </dl>
        <div className="mb-exchange">
          {([["沪市", point.shCounts], ["深市", point.szCounts]] as const).map(([name, market]) => (
            <span key={name}>
              <b>{name}</b> {market ? <>涨 <i className="mb-up">{count(market.upNum)}</i> ·
                跌 <i className="mb-down">{count(market.downNum)}</i> · 平 {count(market.flatNum)}</> : "—"}
            </span>
          ))}
        </div>
      </div>
    </section>
  );
}

const BUCKET_LABELS = ["−10", "−8", "−6", "−4", "−2", "0", "+2", "+4", "+6", "+8", "+10"];

function Distribution({ values }: { values: number[] }) {
  const max = Math.max(1, ...values);
  const total = values.reduce((sum, n) => sum + n, 0);
  return (
    <section className="mb-card">
      <div className="mb-card-head"><h2>11 档涨跌幅分布</h2><span>财联社分档</span></div>
      <div className="mb-distribution">
        {values.map((value, index) => {
          const label = BUCKET_LABELS[index];
          return (
            <div key={label} title={`${label}% · ${count(value)} 家 · ${decimal(total ? value * 100 / total : 0, "%")}`}>
              <div className="mb-dist-bar" style={{ color: index < 5 ? DOWN : index > 5 ? UP : "#71849d" }}>
                <span className="mono">{count(value)}</span><i style={{ height: `${value / max * 100}%` }} />
              </div>
              <small className="mono">{label}%</small>
            </div>
          );
        })}
      </div>
    </section>
  );
}

function SnapshotTrend({ samples, selected, isLatest, onSelect, onLatest }: {
  samples: MarketSnapshot[];
  selected: number;
  isLatest: boolean;
  onSelect: (index: number) => void;
  onLatest: () => void;
}) {
  const [metric, setMetric] = useState<"both" | "breadth" | "limits">("both");
  const lines: TrendSeries[] = [];
  if (metric !== "limits") {
    lines.push({ label: "上涨", color: UP, values: samples.map((s) => s.riseNum) },
      { label: "下跌", color: DOWN, values: samples.map((s) => s.fallNum) });
  }
  if (metric !== "breadth") {
    const axis = metric === "both" ? "right" : undefined;
    lines.push({ label: "涨停", color: "#ec6971", axis, dash: true, values: samples.map((s) => s.limitUp) },
      { label: "跌停", color: "#299d9b", axis, dash: true, values: samples.map((s) => s.limitDown) });
  }
  const times = samples.map((sample) => sample.snapMinute);
  return (
    <section className="mb-card">
      <div className="mb-card-head">
        <h2>日内涨跌家数与涨跌停走势</h2>
        <div className="mb-buttons" role="group" aria-label="走势指标">
          {([["both", "双轴叠加"], ["breadth", "涨跌家数"], ["limits", "涨停 / 跌停"]] as const).map(([id, label]) => (
            <button type="button" key={id} aria-pressed={metric === id} onClick={() => setMetric(id)}>{label}</button>
          ))}
        </div>
      </div>
      <ChartLegend lines={lines} />
      <BoardChart title="市场涨跌走势" unit=" 家" labels={times} lines={lines} cursor={selected} onSelect={onSelect} />
      <div className="mb-timeline">
        <Timeline times={times} selected={selected} onSelect={onSelect} />
        <button type="button" className="mb-action" disabled={isLatest} onClick={onLatest}>恢复最新</button>
      </div>
    </section>
  );
}

function Timeline({ times, selected, onSelect }: {
  times: string[];
  selected: number;
  onSelect: (index: number) => void;
}) {
  return (
    <>
      <span className="mono">{times[0]}</span>
      <input type="range" aria-label="回放时间" aria-valuetext={times[selected]} min={0} max={times.length - 1}
        value={selected} disabled={times.length < 2} onChange={(event) => onSelect(event.currentTarget.valueAsNumber)} />
      <output className="mono">{times[selected]}</output>
    </>
  );
}

function ChartLegend({ lines }: { lines: TrendSeries[] }) {
  return (
    <div className="mb-legend">
      {lines.map((line) => <span key={line.label}>
        <i style={{ background: line.color }} />{line.label}{line.axis === "right" ? "（右轴）" : ""}
      </span>)}
    </div>
  );
}

function SectorView({ boardType, onOpen }: { boardType: BoardType; onOpen: OpenInstrument }) {
  const replay = useBoardReplay((date, mode) => date
    ? invoke<BoardView<SectorRank | null>>("sector_fund_flow_rank", { boardType, date })
    : invoke<BoardView<SectorRank | null>>("sector_fund_flow_refresh", { boardType, mode }));
  const [viewMode, setViewMode] = useState<"rank" | "trend">("rank");
  const [drawer, setDrawer] = useState<SectorFlow | null>(null);
  const rank = replay.view?.data;
  const label = boardType === "industry" ? "行业资金流" : "概念资金流";
  const changeDate = (date: string | null) => {
    if (date !== replay.date) {
      setDrawer(null);
      replay.setDate(date);
    }
  };
  return (
    <section className="mb-view" aria-label={label}>
      <ReplayControls {...replay} onDate={changeDate} status={replay.view?.status} sample={rank ?? undefined} source="东方财富" />
      <div className="mb-body">
        {rank ? (
          <>
            {replay.error ? <CacheWarning error={replay.error} sample={rank} busy={replay.busy} retry={replay.refresh} /> : null}
            <div className="mb-view-heading">
              <h2>{label}</h2>
              <div className="mb-buttons" role="group" aria-label="资金流视图">
                <button type="button" aria-pressed={viewMode === "rank"} onClick={() => setViewMode("rank")}>主力净流入排行</button>
                <button type="button" aria-pressed={viewMode === "trend"} onClick={() => setViewMode("trend")}>日内趋势</button>
              </div>
            </div>
            {viewMode === "rank" ? <SectorRanking rows={rank.rows} onSelect={setDrawer} />
              : <SectorTrend key={rank.tradeDate} boardType={boardType} rank={rank} onConstituents={setDrawer} />}
          </>
        ) : (
          <ReplayEmpty {...replay} onDate={changeDate} status={replay.view?.status} isTradingDay={replay.view?.isTradingDay}
            endpoint="data.eastmoney.com/dataapi/bkzj/getbkzj" label={label} />
        )}
      </div>
      {drawer ? <ConstituentsDrawer key={drawer.bkCode} sector={drawer} onOpen={onOpen} onClose={() => setDrawer(null)} /> : null}
    </section>
  );
}

function SectorRanking({ rows, onSelect }: { rows: SectorFlow[]; onSelect: (row: SectorFlow) => void }) {
  const inflows = rows.filter((row) => row.netInflowYuan > 0).slice(0, 20);
  const outflows = rows.filter((row) => row.netInflowYuan < 0).reverse().slice(0, 20);
  const scale = Math.max(inflows[0]?.netInflowYuan ?? 0, Math.abs(outflows[0]?.netInflowYuan ?? 0), 1);

  function bar(row: SectorFlow | undefined, negative: boolean) {
    if (!row) return <span />;
    return (
      <button type="button" className={`mb-sector-bar ${negative ? "negative" : "positive"}`}
        onClick={() => onSelect(row)}
        aria-label={`${row.bkName}成分股 ${signed(yuanToYi(row.netInflowYuan), " 亿元")}`}>
        <i style={{ width: `${Math.abs(row.netInflowYuan) / scale * 100}%` }} />
        <span><b>{row.bkName}</b><small className="mono">{signed(yuanToYi(row.netInflowYuan))}</small></span>
      </button>
    );
  }

  function list(ranked: SectorFlow[], title: string) {
    return (
      <section className="mb-card">
        <div className="mb-card-head"><h3>{title} Top 20</h3><span>单位 亿元</span></div>
        {ranked.length ? (
          <table className="mb-table">
            <thead><tr><th scope="col">排名</th><th scope="col">板块</th><th scope="col">主力净流入</th><th scope="col">成分股</th></tr></thead>
            <tbody>
              {ranked.map((row, i) => (
                <tr key={row.bkCode}>
                  <td className="mono">{i + 1}</td>
                  <th scope="row"><button type="button" className="mb-link" onClick={() => onSelect(row)}>{row.bkName}</button>
                    <small className="mono">{row.bkCode}</small></th>
                  <td className={`mono ${direction(row.netInflowYuan)}`}>{signed(yuanToYi(row.netInflowYuan))}</td>
                  <td><button type="button" className="mb-link" onClick={() => onSelect(row)}
                    aria-label={`查看${row.bkName}成分股`}>查看 ↗</button></td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : <p className="mb-inline-empty">暂无{title}板块</p>}
      </section>
    );
  }

  return (
    <>
      <section className="mb-card">
        <div className="mb-card-head"><h3>主力资金净流入 / 净流出</h3><span>各前 10 · 单位 亿元</span></div>
        <div className="mb-divergent">
          <div className="mb-divergent-head"><span className="mb-down">← 净流出</span><span className="mb-up">净流入 →</span></div>
          {Array.from({ length: Math.min(10, Math.max(inflows.length, outflows.length)) }, (_, i) => (
            <div className="mb-divergent-row" key={i}>{bar(outflows[i], true)}{bar(inflows[i], false)}</div>
          ))}
          {!inflows.length && !outflows.length ? <p className="mb-inline-empty">本次采集主力净流入均为零</p> : null}
        </div>
      </section>
      <div className="mb-two-columns">{list(inflows, "净流入")}{list(outflows, "净流出")}</div>
    </>
  );
}

const TREND_COLORS = [UP, DOWN, BLUE, "#b07425", "#855bb5", "#a64d71",
  "#247c91", "#716029", "#3746a6", "#597027", "#b14d2b", "#647790"];

function SectorTrend({ boardType, rank, onConstituents }: {
  boardType: BoardType;
  rank: SectorRank;
  onConstituents: (row: SectorFlow) => void;
}) {
  const [added, setAdded] = useState<string[]>([]);
  const [focused, setFocused] = useState<string | null>(null);
  const [minute, setMinute] = useState<string | null>(null);
  const [playing, setPlaying] = useState(false);
  const [speed, setSpeed] = useState(1);
  const lead = [...rank.rows].sort((a, b) => Math.abs(b.netInflowYuan) - Math.abs(a.netInflowYuan))
    .slice(0, 5).map((row) => row.bkCode);
  const available = new Map(rank.rows.map((row) => [row.bkCode, row]));
  const pinned = [...new Set(focused ? [focused, ...added] : added)].filter((code) => available.has(code));
  const retained = new Set([...new Set([...pinned, ...lead])].slice(0, 12));
  const codes = [...new Set([...lead, ...pinned])].filter((code) => retained.has(code));
  const requestKey = `${rank.tradeDate}:${codes.join(",")}`;
  const trend = useRemote(requestKey, () => invoke<SectorPoint[]>("sector_fund_flow_trend",
    { boardType, date: rank.tradeDate, codes }), rank.fetchedAt);
  const values = new Map<string, Map<string, number>>();
  for (const point of trend.data ?? []) {
    let row = values.get(point.snapMinute);
    if (!row) {
      row = new Map();
      values.set(point.snapMinute, row);
    }
    row.set(point.bkCode, point.netInflowYuan);
  }
  const times = [...values.keys()].sort();
  const current = minute === null ? -1 : times.indexOf(minute);
  const selected = current < 0 ? times.length - 1 : current;
  const focusedRow = focused ? available.get(focused) : undefined;
  const lines: TrendSeries[] = codes.map((code, i) => ({
    label: available.get(code)?.bkName ?? code,
    color: TREND_COLORS[i],
    values: times.map((time) => yuanToYi(values.get(time)?.get(code) ?? null)),
    muted: codes.includes(focused ?? "") && focused !== code,
  }));

  const advance = useEffectEvent(() => {
    if (selected >= times.length - 1) {
      setPlaying(false);
      return;
    }
    setMinute(times[selected + 1]);
  });
  useEffect(() => {
    if (!playing) return;
    const timer = window.setInterval(advance, 900 / speed);
    return () => window.clearInterval(timer);
  }, [playing, speed]);

  return (
    <section className="mb-card mb-sector-trend">
      <div className="mb-card-head">
        <div><h3>板块主力净流入趋势</h3><span>单位 亿元</span></div>
        <div className="mb-trend-options">
          <select className="mb-input" aria-label="添加对比板块" value="" disabled={codes.length >= 12}
            onChange={(event) => {
              if (event.target.value) setAdded([...added, event.target.value]);
            }}>
            <option value="">添加对比板块</option>
            {rank.rows.filter((row) => !codes.includes(row.bkCode)).map((row) =>
              <option key={row.bkCode} value={row.bkCode}>{row.bkName} · {row.bkCode}</option>)}
          </select>
          {added.length ? <button type="button" className="mb-action" onClick={() => { setAdded([]); setFocused(null); }}>清除添加</button> : null}
          {focusedRow ? <button type="button" className="mb-action" onClick={() => onConstituents(focusedRow)}>查看{focusedRow.bkName}成分股 ↗</button> : null}
        </div>
      </div>
      {trend.error ? <InlineError error={trend.error} retry={trend.reload} /> : null}
      {times.length ? (
        <>
          <div className="mb-legend" aria-label="高亮显示板块">
            {lines.map((line, i) => (
              <button type="button" key={codes[i]} aria-pressed={focused === codes[i]}
                onClick={() => setFocused(focused === codes[i] ? null : codes[i])}>
                <i style={{ background: line.color }} />{line.label}
              </button>
            ))}
          </div>
          <BoardChart title="板块资金流日内趋势" labels={times} lines={lines} signed unit=" 亿元"
            cursor={selected} onSelect={(index) => { setPlaying(false); setMinute(times[index]); }} />
          <div className="mb-timeline">
            <button type="button" className="mb-action" disabled={times.length < 2} onClick={() => {
              if (!playing && selected === times.length - 1) setMinute(times[0]);
              setPlaying(!playing);
            }}>{playing ? "暂停" : "播放"}</button>
            <select className="mb-input mono" aria-label="回放倍速" value={speed}
              onChange={(event) => setSpeed(Number(event.target.value))}>
              <option value={1}>1×</option><option value={2}>2×</option><option value={4}>4×</option>
            </select>
            <Timeline times={times} selected={selected} onSelect={(index) => { setPlaying(false); setMinute(times[index]); }} />
            <button type="button" className="mb-action" onClick={() => { setPlaying(false); setMinute(null); }}>恢复最新</button>
          </div>
        </>
      ) : !trend.error ? <p className="mb-inline-empty" role="status">{trend.busy ? "正在读取日内趋势…" : "暂无日内趋势数据"}</p> : null}
    </section>
  );
}

function useRemote<T>(key: string, fetchData: () => Promise<T>, version?: number) {
  const [result, setResult] = useState<{ key: string; data: T }>();
  const [error, setError] = useState<{ key: string; message: string }>();
  const [pending, setPending] = useState(true);
  const [attempt, setAttempt] = useState(0);
  const request = useEffectEvent(fetchData);

  useEffect(() => {
    let ignore = false;
    setPending(true);
    setError(undefined);
    void request().then((data) => {
      if (!ignore) setResult({ key, data });
    }).catch((error: unknown) => {
      if (!ignore) setError({ key, message: String(error) });
    }).finally(() => {
      if (!ignore) setPending(false);
    });
    return () => { ignore = true; };
  }, [key, version, attempt]);

  const data = result?.key === key ? result.data : undefined;
  const message = error?.key === key ? error.message : undefined;
  return { data, error: message, busy: pending || (data === undefined && !message), reload: () => setAttempt((n) => n + 1) };
}

function InlineError({ error, retry }: { error: string; retry: () => void }) {
  return <div className="mb-warning" role="alert"><span>{error}</span>
    <button type="button" className="mb-action" onClick={retry}>重试</button></div>;
}

function Drawer({ title, subtitle, onClose, children, wide = false }: {
  title: string;
  subtitle: string;
  onClose: () => void;
  children: ReactNode;
  wide?: boolean;
}) {
  const close = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    const trigger = document.activeElement;
    close.current?.focus();
    return () => {
      if (trigger instanceof HTMLElement && trigger.offsetParent && document.activeElement === document.body) {
        trigger.focus();
      }
    };
  }, []);
  return (
    <aside className={`mb-drawer ${wide ? "wide" : ""}`} aria-label={title}
      onKeyDown={(event) => { if (event.key === "Escape") onClose(); }}>
      <header className="mb-drawer-head">
        <div><h2>{title}</h2><p>{subtitle}</p></div>
        <button type="button" ref={close} className="mb-action" aria-label="关闭详情" onClick={onClose}>关闭</button>
      </header>
      <div className="mb-drawer-body">{children}</div>
    </aside>
  );
}

function ConstituentsDrawer({ sector, onOpen, onClose }: { sector: SectorFlow; onOpen: OpenInstrument; onClose: () => void }) {
  const details = useRemote(sector.bkCode, () => invoke<Constituents>("sector_constituents", { code: sector.bkCode }));
  const context = `${sector.bkName}成分股`;
  const open = (row: Constituent) => onOpen(row.instrument, context);
  return (
    <Drawer title={context} subtitle={`${sector.bkCode} · 成分股实时行情`} onClose={onClose} wide>
      {details.error ? <InlineError error={details.error} retry={details.reload} /> : null}
      {details.data ? (
        <>
          <div className="mb-drawer-meta">
            <span className={`mb-provenance ${details.data.source === "push2" ? "live" : "warning"}`}>
              <i />来源 东财 {details.data.source === "mixed" ? "push2 + push2delay（部分页降级）"
                : details.data.source === "push2delay" ? "push2delay（主域降级）" : "push2"} · {fetchedTime(details.data.fetchedAt)} CST
            </span>
            <span>{count(details.data.rows.length)} 只</span>
          </div>
          {details.data.rows.length ? (
            <div className="mb-table-scroll" tabIndex={0} aria-label="成分股行情表">
              <table className="mb-table mb-constituents-table">
                <thead><tr>{["标的", "最新价", "涨跌幅", "主力净流入（亿）", "看盘", "涨跌额", "成交量（手）",
                  "成交额（亿）", "换手率", "量比", "总市值（亿）", "流通市值（亿）", "动态市盈率", "主力占比"]
                  .map((item) => <th scope="col" key={item}>{item}</th>)}</tr></thead>
                <tbody>
                  {details.data.rows.map((row) => (
                    <tr key={instrumentKey(row.instrument)} onClick={() => open(row)}>
                      <th scope="row"><b>{row.instrument.name}</b><small className="mono">{row.instrument.market}:{row.instrument.symbol}</small></th>
                      <td className="mono">{decimal(row.price)}</td>
                      <td className={`mono ${direction(row.changePercent)}`}>{signed(row.changePercent, "%")}</td>
                      <td className={`mono ${direction(row.netInflowYuan)}`}>{signed(yuanToYi(row.netInflowYuan))}</td>
                      <td><button type="button" className="mb-link" aria-label={`看盘 ${row.instrument.name}`}
                        onClick={(event) => { event.stopPropagation(); open(row); }}>看盘 ↗</button></td>
                      <td className="mono">{signed(row.change)}</td>
                      <td className="mono">{row.volume === null ? "—" : count(row.volume)}</td>
                      <td className="mono">{decimal(yuanToYi(row.amount))}</td>
                      <td className="mono">{decimal(row.turnover, "%")}</td>
                      <td className="mono">{decimal(row.volumeRatio)}</td>
                      <td className="mono">{decimal(yuanToYi(row.marketCap))}</td>
                      <td className="mono">{decimal(yuanToYi(row.floatCap))}</td>
                      <td className="mono">{decimal(row.pe)}</td>
                      <td className="mono">{signed(row.netInflowPercent, "%")}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : <p className="mb-inline-empty">暂无成分股</p>}
        </>
      ) : !details.error ? <p className="mb-inline-empty" role="status">正在加载成分股…</p> : null}
    </Drawer>
  );
}

function StockFlowView({ onOpen }: { onOpen: OpenInstrument }) {
  const [sort, setSort] = useState<StockSort>("netamount");
  const [drawer, setDrawer] = useState<Instrument | null>(null);
  const rank = useRemote(sort, () => invoke<StockRank>("stock_money_rank", { sort }));
  const sortOption = STOCK_SORTS.find((option) => option.id === sort) ?? STOCK_SORTS[0];
  return (
    <section className="mb-view" aria-label="个股资金流">
      <div className="mb-toolbar">
        <label className="mb-sort-label">排序
          <select className="mb-input" value={sort} onChange={(event) => {
            const option = STOCK_SORTS.find(({ id }) => id === event.target.value);
            if (option) setSort(option.id);
          }}>
            {STOCK_SORTS.map(({ id, label }) => <option key={id} value={id}>{label}</option>)}
          </select>
        </label>
        <span className="mb-provenance live"><i />新浪实时排行（不支持按历史日回放）
          {rank.data ? ` · ${fetchedTime(rank.data.fetchedAt)} CST` : ""}</span>
        <button type="button" className="mb-action primary" disabled={rank.busy} onClick={rank.reload}>
          {rank.busy ? "正在加载…" : "刷新排行"}
        </button>
      </div>
      <div className="mb-body">
        {rank.error ? <InlineError error={rank.error} retry={rank.reload} /> : null}
        <section className="mb-card">
          <div className="mb-card-head"><h2>个股资金流 Top 20</h2><span>按{sortOption.label}降序</span></div>
          {rank.data?.rows.length ? (
            <table className="mb-table mb-stock-table">
              <thead><tr>{["排名", "标的", "最新价", "涨跌幅", "换手率", `${sortOption.label}（${sortOption.unit}）`, "趋势 / 看盘"]
                .map((column) => <th scope="col" key={column}>{column}</th>)}</tr></thead>
              <tbody>
                {rank.data.rows.map((row: StockRankRow, i) => (
                  <tr key={instrumentKey(row.instrument)} onClick={() => setDrawer(row.instrument)}>
                    <td className="mono">{i + 1}</td>
                    <th scope="row"><b>{row.instrument.name}</b><small className="mono">{row.instrument.market}:{row.instrument.symbol}</small></th>
                    <td className="mono">{formatPrice(row.price, instrumentPriceDecimals(row.instrument))}</td>
                    <td className={`mono ${direction(row.changePercent)}`}>{signed(row.changePercent, "%")}</td>
                    <td className="mono">{decimal(row.turnoverPercent, "%")}</td>
                    <td className={`mono ${direction(row[sortOption.field])}`}>{decimal(row[sortOption.field])}</td>
                    <td>
                      <button type="button" className="mb-link" onClick={(event) => { event.stopPropagation(); setDrawer(row.instrument); }}>趋势</button>
                      <button type="button" className="mb-link" onClick={(event) => { event.stopPropagation(); onOpen(row.instrument, "个股资金流"); }}>看盘 ↗</button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          ) : !rank.error ? <p className="mb-inline-empty" role="status">{rank.busy ? "正在读取新浪个股资金排行…" : "暂无个股资金流排行"}</p> : null}
        </section>
      </div>
      {drawer ? <StockTrendDrawer key={instrumentKey(drawer)} instrument={drawer} onOpen={onOpen} onClose={() => setDrawer(null)} /> : null}
    </section>
  );
}

function StockTrendDrawer({ instrument, onOpen, onClose }: {
  instrument: Instrument;
  onOpen: OpenInstrument;
  onClose: () => void;
}) {
  const input = instrumentKey(instrument);
  const trend = useRemote(input, () => invoke<StockTrendPoint[]>("stock_money_trend", { input }));
  const times = trend.data?.map((point) => point.date.slice(5)) ?? [];
  const lines: TrendSeries[] = [
    { label: "总净流入", color: BLUE, values: trend.data?.map((point) => point.totalNet) ?? [] },
    { label: "主力净流入", color: UP, values: trend.data?.map((point) => point.mainNet) ?? [] },
  ];
  return (
    <Drawer title={`${instrument.name} · 个股资金流`}
      subtitle={`${instrument.market}:${instrument.symbol} · 新浪近 20 个交易日`} onClose={onClose}>
      <div className="mb-drawer-meta">
        <span>净流入（万元）</span>
        <button type="button" className="mb-action primary" onClick={() => onOpen(instrument, "个股资金流")}>在看盘工作台打开 ↗</button>
      </div>
      {trend.error ? <InlineError error={trend.error} retry={trend.reload} /> : null}
      {times.length ? (
        <>
          <ChartLegend lines={lines} />
          <BoardChart title="近 20 个交易日个股净流入" labels={times} lines={lines} unit=" 万元" signed />
          <table className="mb-table">
            <thead><tr><th scope="col">交易日</th><th scope="col">总净流入</th><th scope="col">主力净流入</th></tr></thead>
            <tbody>
              {[...(trend.data ?? [])].reverse().map((point) => (
                <tr key={point.date}>
                  <th scope="row" className="mono">{point.date}</th>
                  <td className={`mono ${direction(point.totalNet)}`}>{signed(point.totalNet)}</td>
                  <td className={`mono ${direction(point.mainNet)}`}>{signed(point.mainNet)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      ) : !trend.error ? <p className="mb-inline-empty" role="status">{trend.busy ? "正在读取资金趋势…" : "暂无日级资金趋势"}</p> : null}
    </Drawer>
  );
}
