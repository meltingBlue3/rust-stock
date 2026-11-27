import { Activity, useEffect, useEffectEvent, useRef, useState, type RefObject } from "react";
import { invoke } from "@tauri-apps/api/core";
import { CandlestickSeries, createChart, LineSeries } from "lightweight-charts";

import type {
  Fund, FundHistoryPage, FundPeriod, FundRankingPage, FundSeries, FundSnapshot,
} from "../funds.ts";
import { directionClass, formatAdjustLabel, formatPrice, formatSignedPercent } from "../kline.ts";
import "./FundWorkbench.css";

type RequestResult<T> = { key: string; data: T; error?: never } | { key: string; data?: never; error: string };

function useFundRequest<T>(key: string | null, load: () => Promise<T>, delay = 0) {
  const [result, setResult] = useState<RequestResult<T> | null>(null);
  const run = useEffectEvent(load);

  useEffect(() => {
    if (key === null) return;
    let current = true;
    const timer = window.setTimeout(() => {
      run().then(
        (data) => { if (current) setResult({ key, data }); },
        (error) => { if (current) setResult({ key, error: String(error) }); },
      );
    }, delay);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [key, delay]);

  return result?.key === key ? result : null;
}

function Percent({ value }: { value: number | null | undefined }) {
  return <span className={`num ${directionClass(value)}`}>{formatSignedPercent(value)}</span>;
}

function RequestError({ error, retry }: { error: string; retry?: () => void }) {
  return (
    <div className="fund-error" role="alert">
      <span>{error}</span>
      {retry ? <button type="button" className="btn-secondary" onClick={retry}>重试</button> : null}
    </div>
  );
}

type FundActions = {
  followed: Fund[] | null;
  busy: boolean;
  onSelect: (fund: Fund) => void;
  onToggle: (fund: Fund) => void;
};

export default function FundWorkbench({
  searchInput,
}: {
  searchInput: RefObject<HTMLInputElement | null>;
}) {
  const [followed, setFollowed] = useState<Fund[] | null>(null);
  const [listError, setListError] = useState("");
  const [listAttempt, setListAttempt] = useState(0);
  const [mutationError, setMutationError] = useState("");
  const [mutating, setMutating] = useState(false);
  const [selected, setSelected] = useState<Fund | null>(null);
  const [showRanking, setShowRanking] = useState(false);
  const [query, setQuery] = useState("");
  const [searchAttempt, setSearchAttempt] = useState(0);
  const trimmed = query.trim();
  const active = selected ?? followed?.[0];
  const search = useFundRequest(
    trimmed ? `${trimmed}/${searchAttempt}` : null,
    () => invoke<Fund[]>("search_funds", { query: trimmed }),
    220,
  );
  const needFollowed = followed === null;

  useEffect(() => {
    if (!needFollowed) return;
    let current = true;
    invoke<Fund[]>("list_followed_funds").then(
      (funds) => { if (current) setFollowed(funds); },
      (error) => { if (current) setListError(String(error)); },
    );
    return () => { current = false; };
  }, [listAttempt, needFollowed]);

  function selectFund(fund: Fund) {
    setSelected(fund);
    setQuery("");
    setShowRanking(false);
    setMutationError("");
  }

  async function toggleFund(fund: Fund) {
    if (!followed || mutating) return;
    const remove = followed.some((item) => item.code === fund.code);
    if (!selected && active) setSelected(active);
    setMutating(true);
    setMutationError("");
    try {
      const funds = await invoke<Fund[]>(remove ? "unfollow_fund" : "follow_fund", {
        code: fund.code, name: fund.name, fundType: fund.fundType,
      });
      setFollowed(funds);
    } catch (error) {
      setMutationError(String(error));
    } finally {
      setMutating(false);
    }
  }

  const actions: FundActions = {
    followed, busy: mutating, onSelect: selectFund, onToggle: (fund) => void toggleFund(fund),
  };

  return (
    <main className="workbench fund-workbench" aria-label="基金工作台">
      <aside className="fund-sidebar" aria-label="基金导航">
        <div className="fund-side-tools">
          <div className="fund-segment" aria-label="基金侧栏" role="group">
            <button type="button" aria-pressed={!showRanking} onClick={() => setShowRanking(false)}>
              基金自选{followed ? ` (${followed.length})` : ""}
            </button>
            <button type="button" aria-pressed={showRanking} onClick={() => setShowRanking(true)}>排行榜</button>
          </div>
          <form className="fund-search" role="search" onSubmit={(event) => {
            event.preventDefault();
            if (search?.data?.[0]) selectFund(search.data[0]);
          }}>
            <input
              ref={searchInput}
              aria-label="搜索基金代码、名称或拼音"
              autoComplete="off"
              maxLength={60}
              placeholder="搜索基金代码、名称或拼音"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              onKeyDown={(event) => { if (event.key === "Escape") setQuery(""); }}
            />
            {query ? <button type="button" aria-label="清空基金搜索" onClick={() => {
              setQuery("");
              searchInput.current?.focus();
            }}>×</button> : null}
          </form>
        </div>
        <div className="fund-list">
          {trimmed ? (
            search?.error ? <RequestError error={search.error} retry={() => setSearchAttempt((n) => n + 1)} /> :
            !search ? <p className="fund-status" role="status">正在搜索基金…</p> :
            !search.data?.length ? <p className="fund-status">未找到匹配的基金。</p> :
            search.data.map((fund) => <FundListItem key={fund.code} fund={fund} onSelect={selectFund} />)
          ) : (
            listError ? <RequestError error={listError} retry={() => {
              setListError("");
              setListAttempt((n) => n + 1);
            }} /> :
            !followed ? <p className="fund-status" role="status">正在读取基金自选…</p> :
            !followed.length ? <p className="fund-status">搜索基金或从排行榜添加关注。</p> :
            followed.map((fund) => (
              <FundListItem key={fund.code} fund={fund} onSelect={selectFund}
                current={!showRanking && active?.code === fund.code} />
            ))
          )}
        </div>
      </aside>

      <div className="fund-main">
        {mutationError ? <RequestError error={mutationError} /> : null}
        <Activity mode={showRanking ? "visible" : "hidden"}>
          <FundRanking {...actions} />
        </Activity>
        <Activity mode={showRanking ? "hidden" : "visible"}>
          {active ? <FundDetail key={active.code} fund={active} {...actions} /> : (
            <div className="fund-welcome">
              <h1>基金详情</h1>
              <p>搜索基金代码或名称查看净值。也可以从排行榜选择一只基金。</p>
              <button type="button" className="btn-secondary" onClick={() => setShowRanking(true)}>查看排行榜</button>
            </div>
          )}
        </Activity>
      </div>
    </main>
  );
}

function FundListItem({
  fund, current, onSelect,
}: {
  fund: Fund;
  current?: boolean;
  onSelect: (fund: Fund) => void;
}) {
  return (
    <button type="button" className="fund-list-item" aria-current={current ? "true" : undefined} onClick={() => onSelect(fund)}>
      <strong title={fund.name}>{fund.name}</strong>
      <span><span className="mono">{fund.code}</span> · {fund.isOnExchange ? "场内" : "场外"}{fund.fundType ? ` · ${fund.fundType}` : ""}</span>
    </button>
  );
}

function FollowButton({ fund, followed, busy, onToggle }: Pick<FundActions, "followed" | "busy" | "onToggle"> & { fund: Fund }) {
  const saved = followed?.some((item) => item.code === fund.code);
  return (
    <button type="button" className="btn-secondary fund-follow" disabled={!followed || busy}
      aria-label={`${saved ? "取消关注" : "关注"} ${fund.name}`} onClick={() => onToggle(fund)}>
      {saved ? "取消关注" : "关注基金"}
    </button>
  );
}

const periods = [
  { code: "101", label: "日", limit: 60 },
  { code: "102", label: "周", limit: 20 },
  { code: "103", label: "月", limit: 12 },
] as const;

function FundDetail({ fund, followed, busy, onToggle }: FundActions & { fund: Fund }) {
  const [period, setPeriod] = useState<FundPeriod>("101");
  const [refresh, setRefresh] = useState(0);
  const [accumulated, setAccumulated] = useState(false);
  const snapshot = useFundRequest(
    `${fund.code}/${refresh}`, () => invoke<FundSnapshot>("fund_quote_snapshot", { code: fund.code }),
  );
  const series = useFundRequest(
    `${fund.code}/${period}/${refresh}`,
    () => invoke<FundSeries>("fund_kline", {
      code: fund.code, period, limit: periods.find((item) => item.code === period)?.limit,
    }),
  );
  const valuation = snapshot?.data;
  const data = series?.data;
  const official = valuation?.officialNav;
  const estimated = valuation?.estimatedNav;
  const exchange = valuation?.exchangeQuote;
  const hasAccumulated = data?.nav.some((bar) => bar.accumulatedNav !== null);

  return (
    <section className="fund-detail" aria-label="基金详情">
      <header className="fund-detail-head">
        <div>
          <h1>{fund.name}</h1>
          <div className="fund-subline">
            <span className="mono">{fund.code}</span>
            <span>{fund.isOnExchange ? "场内基金" : "场外基金"}</span>
            {fund.fundType ? <span>{fund.fundType}</span> : null}
          </div>
        </div>
        <div className="fund-head-actions">
          <button type="button" className="btn-secondary" onClick={() => setRefresh((n) => n + 1)}>刷新</button>
          <FollowButton fund={fund} followed={followed} busy={busy} onToggle={onToggle} />
        </div>
      </header>

      <div className="fund-metrics" aria-busy={!snapshot}>
        <FundMetric label="最新公布净值 (DWJZ)" value={official?.unitNav} change={official?.dailyGrowth}
          source={valuation?.officialSource} detail={official
            ? `${official.date} · 累计净值 ${formatPrice(official.accumulatedNav, 4)}`
            : valuation?.officialError ?? snapshot?.error ?? (snapshot ? "暂无公布净值" : "正在获取…")} />
        <FundMetric label="盘中估值 (GSZ)" tone="estimate" value={estimated?.value} change={estimated?.changePercent}
          source={estimated?.source} detail={estimated ? `${estimated.asOf} · 仅供参考` : snapshot ? "暂无估值" : "正在获取…"} />
        <FundMetric label="场内二级市场成交价" tone="exchange" value={exchange?.value} change={exchange?.changePercent}
          source={exchange?.source} detail={exchange ? exchange.asOf : !fund.isOnExchange ? "场外基金不适用"
            : valuation?.exchangeError ?? (snapshot ? "暂无场内报价" : "正在获取…")} />
      </div>

      <div className="fund-detail-grid">
        <section className="fund-series" aria-label="基金趋势">
          <div className="fund-section-head">
            <div className="fund-segment fund-periods" aria-label="基金周期" role="group">
              {periods.map((item) => (
                <button key={item.code} type="button" aria-pressed={period === item.code}
                  onClick={() => setPeriod(item.code)}>{item.label}</button>
              ))}
            </div>
            <div className="fund-chart-meta">
              {data ? <span title={data.source}>{data.sourceLabel}{data.exchange ? ` · ${formatAdjustLabel(data.exchange.actualAdjust)}` : ""}</span> : null}
              {data?.synthetic ? <span className="fund-synthetic">
                {data.period === "102" ? "周净值合成" : data.period === "103" ? "月净值合成" : "净值合成"}
                {fund.isOnExchange ? " · 场内行情兜底" : ""}
              </span> : null}
            </div>
            {data && !data.exchange ? (
              <div className="fund-segment" aria-label="净值类型" role="group">
                <button type="button" aria-pressed={!accumulated || !hasAccumulated} onClick={() => setAccumulated(false)}>单位净值</button>
                <button type="button" aria-pressed={accumulated && !!hasAccumulated} disabled={!hasAccumulated}
                  onClick={() => setAccumulated(true)}>累计净值</button>
              </div>
            ) : null}
          </div>
          {data ? <FundChart series={data} accumulated={accumulated && !!hasAccumulated} /> :
            series?.error ? <RequestError error={series.error} retry={() => setRefresh((n) => n + 1)} /> :
            <p className="fund-status" role="status">正在加载基金趋势…</p>}
        </section>
        <FundHistory code={fund.code} refresh={refresh} />
      </div>
    </section>
  );
}

function FundMetric({
  label, value, change, source, detail, tone,
}: {
  label: string;
  value?: number;
  change?: number | null;
  source?: string | null;
  detail: string;
  tone?: "estimate" | "exchange";
}) {
  return (
    <section className={`fund-metric ${tone ?? ""}`} aria-label={label}>
      <h2>{label}</h2>
      <div className="fund-metric-value">
        <strong className="num">{tone === "exchange" && value != null ? "¥" : ""}{formatPrice(value, tone === "exchange" ? 3 : 4)}</strong>
        {change != null ? <Percent value={change} /> : null}
      </div>
      {source ? <div className="fund-metric-source">{source}</div> : null}
      <div className="fund-metric-detail">{detail}</div>
    </section>
  );
}

function FundChart({ series, accumulated }: { series: FundSeries; accumulated: boolean }) {
  const container = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!container.current) return;
    const chart = createChart(container.current, {
      autoSize: true,
      layout: { textColor: "#4c6075", attributionLogo: false },
      localization: { locale: "zh-CN" },
      grid: { vertLines: { color: "#edf2f7" }, horzLines: { color: "#edf2f7" } },
      timeScale: { borderColor: "#d8e1eb" },
      rightPriceScale: { borderColor: "#d8e1eb" },
    });
    if (series.exchange) {
      const candles = chart.addSeries(CandlestickSeries, {
        upColor: "#c82534", borderUpColor: "#c82534", wickUpColor: "#c82534",
        downColor: "#077b52", borderDownColor: "#077b52", wickDownColor: "#077b52",
        priceFormat: { type: "price", precision: 3, minMove: 0.001 },
      });
      candles.setData(series.exchange.bars.map(({ tradingDate, open, high, low, close }) => (
        { time: tradingDate, open, high, low, close }
      )));
    } else {
      const line = chart.addSeries(LineSeries, {
        color: "#1756a5", lineWidth: 2, pointMarkersVisible: true,
        priceFormat: { type: "price", precision: 4, minMove: 0.0001 },
      });
      line.setData(series.nav.map((bar) => {
        const value = accumulated ? bar.accumulatedNav : bar.close;
        return value === null ? { time: bar.date } : { time: bar.date, value };
      }));
    }
    chart.timeScale().fitContent();
    return () => chart.remove();
  }, [series, accumulated]);
  return <div className="fund-chart" ref={container} role="img" aria-label={
    series.exchange ? "场内基金 K 线" : accumulated ? "累计净值曲线" : "单位净值曲线"
  } />;
}

function FundHistory({ code, refresh }: { code: string; refresh: number }) {
  const [cursors, setCursors] = useState<(string | null)[]>([null]);
  const [attempt, setAttempt] = useState(0);
  const before = cursors[cursors.length - 1];
  const result = useFundRequest(
    `${code}/${before}/${refresh}/${attempt}`, () => invoke<FundHistoryPage>("fund_history_nav", { code, before }),
  );
  const data = result?.data;
  const next = data?.nextBefore;

  return (
    <section className="fund-history" aria-label="历史净值">
      <div className="fund-section-head">
        <h2>历史净值</h2>
        {data ? <span>{data.sourceLabel}</span> : null}
      </div>
      {data?.rows.length ? (
        <div className="fund-table-scroll">
          <table className="fund-table">
            <thead><tr><th>日期</th><th>单位净值</th><th>累计净值</th><th>日涨幅</th></tr></thead>
            <tbody>{data.rows.map((row) => (
              <tr key={row.date}>
                <td className="mono">{row.date}</td><td className="num">{formatPrice(row.unitNav, 4)}</td>
                <td className="num">{formatPrice(row.accumulatedNav, 4)}</td><td><Percent value={row.dailyGrowth} /></td>
              </tr>
            ))}</tbody>
          </table>
        </div>
      ) : result?.error ? <RequestError error={result.error} retry={() => setAttempt((n) => n + 1)} /> :
        <p className="fund-status" role="status">{data ? "暂无历史净值。" : "正在加载历史净值…"}</p>}
      <div className="fund-pagination">
        <button type="button" className="btn-secondary" disabled={cursors.length < 2}
          onClick={() => setCursors((items) => items.slice(0, -1))}>较新</button>
        <span>第 {cursors.length} 页</span>
        <button type="button" className="btn-secondary" disabled={!next}
          onClick={() => { if (next) setCursors((items) => [...items, next]); }}>更早</button>
      </div>
    </section>
  );
}

type RankingMarket = "kf" | "fb";
type RankingSort = "jnzf" | "1nzf" | "short";

function FundRanking({ followed, busy, onSelect, onToggle }: FundActions) {
  const [market, setMarket] = useState<RankingMarket>("kf");
  const [sort, setSort] = useState<RankingSort>("jnzf");
  const [ascending, setAscending] = useState(false);
  const [page, setPage] = useState(1);
  const [attempt, setAttempt] = useState(0);
  const result = useFundRequest(
    `${market}/${sort}/${ascending}/${page}/${attempt}`,
    () => invoke<FundRankingPage>("fund_ranking", { market, sort, ascending, page }),
  );
  const ranking = result?.data;
  const shortTermLabel = market === "fb" ? "近 1 周" : "日涨幅";

  return (
    <section className="fund-ranking" aria-label="基金排行榜">
      <header className="fund-detail-head">
        <div><h1>基金排行榜</h1>{ranking ? <div className="fund-subline">{ranking.source} · {ranking.totalCount} 只</div> : null}</div>
        <div className="fund-head-actions">
          <div className="fund-segment" role="group" aria-label="排行榜市场">
            <button type="button" aria-pressed={market === "kf"} onClick={() => { setMarket("kf"); setPage(1); }}>开放式</button>
            <button type="button" aria-pressed={market === "fb"} onClick={() => { setMarket("fb"); setPage(1); }}>场内基金</button>
          </div>
          <select aria-label="排行榜排序指标" value={sort} onChange={(event) => {
            setSort(event.target.value as RankingSort);
            setPage(1);
          }}>
            <option value="jnzf">今年来</option><option value="1nzf">近 1 年</option><option value="short">{shortTermLabel}</option>
          </select>
          <button type="button" className="btn-secondary" onClick={() => { setAscending(!ascending); setPage(1); }}>
            {ascending ? "↑ 升序" : "↓ 降序"}
          </button>
        </div>
      </header>
      {ranking?.items.length ? (
        <div className="fund-table-scroll">
          <table className="fund-table">
            <thead><tr><th>代码</th><th>基金名称</th><th>净值日期</th><th>单位净值</th>
              <th>{shortTermLabel}</th><th>近 3 月</th><th>近 1 年</th><th>今年来</th><th>关注</th></tr></thead>
            <tbody>{ranking.items.map((item) => (
              <tr key={item.code}>
                <td className="mono">{item.code}</td>
                <td><button type="button" className="fund-name-link" onClick={() => onSelect(item)}>{item.name}</button></td>
                <td className="mono">{item.navDate ?? "—"}</td><td className="num">{formatPrice(item.unitNav, 4)}</td>
                <td><Percent value={market === "fb" ? item.weeklyGrowth : item.dailyGrowth} /></td>
                <td><Percent value={item.threeMonthGrowth} /></td>
                <td><Percent value={item.yearGrowth} /></td><td><Percent value={item.ytdGrowth} /></td>
                <td><FollowButton fund={item} followed={followed} busy={busy} onToggle={onToggle} /></td>
              </tr>
            ))}</tbody>
          </table>
        </div>
      ) : result?.error ? <RequestError error={result.error} retry={() => setAttempt((n) => n + 1)} /> :
        <p className="fund-status" role="status">{ranking ? "暂无排行数据。" : "正在加载基金排行…"}</p>}
      <div className="fund-pagination">
        <button type="button" className="btn-secondary" disabled={page <= 1}
          onClick={() => setPage((n) => n - 1)}>上一页</button>
        <span>第 {ranking?.pageIndex ?? page} 页{ranking?.totalPages ? ` / ${ranking.totalPages}` : ""}</span>
        <button type="button" className="btn-secondary" disabled={!ranking || ranking.pageIndex >= ranking.totalPages}
          onClick={() => setPage((n) => n + 1)}>下一页</button>
      </div>
    </section>
  );
}
