
import { Fragment, useMemo, useState } from "react";
import {
  buckets, bucketKeys, entryKey, exportSheets, includesStock, resultMetadata, resultMetadataHeaders, scanNumber, scanPercent, scanTone, strategies, strategyKeys, trends,
  type Bucket, type ChartTarget, type Entry, type Fill, type Progress, type ScanActions, type Sheet, type Stat, type Statistics, type Strategy,
} from "../../scan.ts";
import { Chips, Empty, Pager, RowActions, StockButton, TrendScore, pageSize } from "./controls.tsx";

const context = "MASS 规则回测";
const symbols = { triggered: "", expired: " · 强平", open: " · 估" };
const closeLabels = { triggered: "正常触发", expired: "到期强平 (40日)", open: "未平仓 · 末根估算" };
const ratio = (value?: number | null) => value === 99 ? "99（无亏损）" : scanNumber(value);
const percentPlain = (value?: number | null) => value == null ? "—" : scanNumber(value) + "%";
const returns = (fill: Fill) => fill.returnPct ?? fill.estimatedReturnPct;
const bestOf = (cells: Stat[], bucket: Bucket, minimum: number) => cells.reduce<Stat | undefined>((best, next) =>
  next.bucket === bucket && next.trades >= minimum && (next.avgRet ?? -Infinity) > (best?.avgRet ?? -Infinity) ? next : best, undefined);

const matchesBucket = (score: number, bucket: Bucket) => {
  switch (bucket) {
    case "gte3": return score >= 3;
    case "gte4": return score >= 4;
    case "eq5": return score === 5;
    case "lte2": return score <= 2;
    default: return true;
  }
};

function StatDetail({ cell, filter }: { cell: Stat; filter: () => void }) {
  const values = [
    ["笔数", cell.trades], ["盈利笔数", cell.wins], ["胜率", percentPlain(cell.winRate)], ["平均收益", scanPercent(cell.avgRet)],
    ["中位收益", scanPercent(cell.medRet)], ["平均盈利", scanPercent(cell.avgWin)], ["平均亏损", scanPercent(cell.avgLoss)],
    ["盈亏比", ratio(cell.profitFactor)], ["最大单笔亏损", scanPercent(cell.maxLoss)], ["平均持有天数", scanNumber(cell.avgHold, 1)],
  ];
  return <div className="scan-stat-detail">
    <strong>{strategies[cell.strategy]} · {buckets[cell.bucket]}</strong>
    <dl>{values.map(([label, value]) => <div key={label}><dt>{label}</dt><dd>{value}</dd></div>)}</dl>
    <button type="button" onClick={filter}>按此趋势桶筛选明细</button>
  </div>;
}

function Summary({ stats, progress, filter }: { stats: Statistics; progress?: Progress; filter: (bucket: Bucket) => void }) {
  const [picked, setPicked] = useState<{ strategy: Strategy; bucket: Bucket }>();
  const index = useMemo(() => new Map(stats.cells.map((c) => [c.strategy + "|" + c.bucket, c])), [stats.cells]);
  const get = (strategy: Strategy, bucket: Bucket) => index.get(strategy + "|" + bucket);
  const winners = new Map(bucketKeys.map((bucket) => [bucket, bestOf(stats.cells, bucket, 10)?.strategy]));
  const best = bestOf(stats.cells, "gte3", 10);
  const comparison = best && get(best.strategy, "lte2");
  const selected = picked && get(picked.strategy, picked.bucket);
  const total = stats.triggered + stats.expired + stats.open;
  return <>
    <div className="scan-kpis">
      <article><span>样本覆盖与入场</span><strong>{progress?.valid ?? 0} / {progress?.total ?? 0} 只</strong><small>{progress?.hits ?? 0} 次入场</small></article>
      <article><span>趋势≥3 · 最佳策略</span><strong>{best ? strategies[best.strategy] : "样本不足 10 笔"}</strong><small>{best ? "胜率 " + percentPlain(best.winRate) + " · 均收益 " + scanPercent(best.avgRet) + " · 盈亏比 " + ratio(best.profitFactor) : "—"}</small></article>
      <article><span>趋势≥3 对比趋势≤2</span><strong>{comparison?.winRate != null && best?.winRate != null ? scanNumber(best.winRate - comparison.winRate) + " pp" : "—"}</strong>
        <small>均收益差 {comparison?.avgRet != null && best?.avgRet != null ? scanNumber(best.avgRet - comparison.avgRet) + " pp" : "—"}</small></article>
      <article><span>平仓结构</span><strong>{total ? percentPlain(stats.triggered * 100 / total) : "—"} 正常触发</strong><small>强平 {stats.expired} 笔 · 未平仓 {stats.open} 笔</small></article>
    </div>
    <section className="scan-card scan-matrix">
      <header className="scan-card-header"><h3>卖出策略 × 趋势分桶</h3><span>统计含末根估算 · 最佳标记要求 ≥10 笔</span></header>
      <div className="scan-matrix-body">
        <div className="scan-table-wrap"><table className="scan-table">
          <thead><tr><th>卖出策略</th>{bucketKeys.map((k) => <th key={k}>{buckets[k]}</th>)}</tr></thead>
          <tbody>{strategyKeys.map((strategy) => <tr key={strategy}>
            <th scope="row">{strategies[strategy]}</th>
            {bucketKeys.map((bucket) => {
              const cell = get(strategy, bucket);
              const isBest = winners.get(bucket) === strategy;
              return <td key={bucket}><button type="button" className={"scan-matrix-cell" + (isBest ? " best" : "")}
                aria-pressed={picked?.strategy === strategy && picked.bucket === bucket}
                title={cell?.trades ? "胜率 " + percentPlain(cell.winRate) + " · 均收益 " + scanPercent(cell.avgRet) + " · " + cell.trades + " 笔" : "无样本"}
                onClick={() => setPicked({ strategy, bucket })}>
                <span>{percentPlain(cell?.winRate)}</span><b className={scanTone(cell?.avgRet)}>{scanPercent(cell?.avgRet)}</b>
                <small>{cell?.trades ?? 0} 笔 {isBest ? <em>最佳</em> : null}</small>
              </button></td>;
            })}
          </tr>)}</tbody>
        </table></div>
        {selected ? <StatDetail cell={selected} filter={() => filter(selected.bucket)} /> : null}
      </div>
    </section>
  </>;
}

function Pairs({ entry }: { entry: Entry }) {
  return <table className="scan-pairs">
    <thead><tr><th>卖出策略</th><th>买入日 / 价</th><th>卖出日 / 价</th><th>持有天数</th><th>平仓状态 / 原因</th><th>单笔收益率</th><th>末根标记</th></tr></thead>
    <tbody>{entry.fills.map((fill) => <tr key={fill.strategy}>
      <td>{strategies[fill.strategy]}</td><td>{entry.signalDate} / {scanNumber(entry.buyPrice)}</td>
      <td>{fill.sellDate ?? "—"} / {scanNumber(fill.sellPrice)}</td><td>{fill.hold}</td>
      <td><span className={"scan-badge " + fill.state}>{closeLabels[fill.state]}</span>{fill.state === "triggered" ? <small>{fill.reason}</small> : null}</td>
      <td className={scanTone(fill.returnPct)}>{scanPercent(fill.returnPct)}</td>
      <td>{fill.markDate ? fill.markDate + " / " + scanNumber(fill.markPrice) + " · " + scanPercent(fill.estimatedReturnPct) : "—"}</td>
    </tr>)}</tbody>
  </table>;
}

function detailSheet(events: Entry[], progress?: Progress): Sheet {
  const metadata = resultMetadata(progress);
  return {
    name: "买卖配对",
    headers: ["代码", "名称", "市场", "入场日", "买入价", "趋势分", "趋势证据", "MI", "进入线", "阈值类型", "卖出策略", "卖出日", "卖出价",
      "持有天数", "平仓状态", "平仓原因", "已实现收益率(%)", "末根日期", "末根价", "估算收益率(%)", ...resultMetadataHeaders],
    rows: events.flatMap((event) => event.fills.map((fill) => [
      event.stock.code, event.stock.name, event.stock.market, event.signalDate, event.buyPrice, event.trendScore,
      event.evidence.filter((e) => e.hit).map((e) => trends[e.key]).join("、"), event.mi, event.enter, event.adaptive ? "自适应 P90" : "经典",
      strategies[fill.strategy], fill.sellDate, fill.sellPrice, fill.hold, closeLabels[fill.state], fill.reason, fill.returnPct, fill.markDate, fill.markPrice, fill.estimatedReturnPct,
      ...metadata,
    ])),
  };
}

function matrixSheet(stats: Statistics, progress?: Progress): Sheet {
  const metadata = resultMetadata(progress);
  return {
    name: "策略统计矩阵",
    headers: ["卖出策略", "趋势分桶", "笔数（含估算）", "盈利笔数", "胜率(%)", "平均收益(%)", "中位收益(%)", "平均盈利(%)", "平均亏损(%)",
      "盈亏比", "最大单笔亏损(%)", "平均持有天数", "有效标的", "计划标的", ...resultMetadataHeaders],
    rows: stats.cells.map((s) => [
      strategies[s.strategy], buckets[s.bucket], s.trades, s.wins, s.winRate, s.avgRet, s.medRet, s.avgWin, s.avgLoss, s.profitFactor, s.maxLoss,
      s.avgHold, progress?.valid ?? null, progress?.total ?? null, ...metadata,
    ]),
  };
}

export function Backtest({ rows, statistics, progress, previous, running, actions }: {
  rows: Entry[]; statistics?: Statistics | null; progress?: Progress; previous: boolean; running: boolean; actions: ScanActions;
}) {
  const [bucket, setBucket] = useState<Bucket>("all");
  const [keyword, setKeyword] = useState("");
  const [unclosed, setUnclosed] = useState(false);
  const [focus, setFocus] = useState<Strategy | "">("");
  const [includeMatrix, setIncludeMatrix] = useState(true);
  const [expanded, setExpanded] = useState("");
  const [page, setPage] = useState(1);
  const [exporting, setExporting] = useState(false);
  const [message, setMessage] = useState("");
  const visible = useMemo(() => {
    const focusedReturn = (row: Entry) => {
      const fill = row.fills.find((f) => f.strategy === focus);
      return fill ? returns(fill) ?? -Infinity : -Infinity;
    };
    return rows.filter((row) => matchesBucket(row.trendScore, bucket) && (!unclosed || row.fills.some((f) => f.state === "open")) && includesStock(row.stock, keyword))
      .sort((a, b) => (focus ? focusedReturn(b) - focusedReturn(a) : 0) || b.signalDate.localeCompare(a.signalDate) || entryKey(a).localeCompare(entryKey(b)));
  }, [rows, bucket, unclosed, keyword, focus]);
  const currentPage = Math.min(page, Math.max(1, Math.ceil(visible.length / pageSize)));

  const updateBucket = (value: Bucket) => { setBucket(value); setPage(1); };

  async function save() {
    if (!progress) return;
    setExporting(true); setMessage("");
    const sheets = [detailSheet(visible, progress)];
    if (includeMatrix && statistics) sheets.push(matrixSheet(statistics, progress));
    try {
      const path = await exportSheets(`MASS规则回测-任务${progress.id}.xlsx`, sheets);
      if (path) setMessage("已导出 " + path);
    } catch (reason) { setMessage(String(reason)); } finally { setExporting(false); }
  }

  return <>
    {statistics ? <Summary stats={statistics} progress={progress ?? undefined} filter={updateBucket} /> : running ? <div className="scan-feedback" role="status">回测中 · 结束后汇总统计矩阵</div> : null}
    <section className="scan-card">
      <header className="scan-card-header"><h3>入场事件与买卖配对</h3><span>保留最近 1,000 条入场明细</span></header>
      <div className="scan-toolbar">
        <Chips label="趋势分桶" options={bucketKeys.map((key) => [key, buckets[key]])} value={[bucket]} onChange={(values) => updateBucket(values[values.length - 1] ?? "all")} />
        <label><input type="checkbox" checked={unclosed} onChange={(e) => { setUnclosed(e.target.checked); setPage(1); }} />仅含未平仓</label>
        <label>焦点策略<select value={focus} onChange={(e) => { setFocus(e.target.value as Strategy | ""); setPage(1); }}>
          <option value="">按信号日</option>{strategyKeys.map((k) => <option value={k} key={k}>{strategies[k]}</option>)}
        </select></label>
        <input placeholder="股票代码或名称" aria-label="筛选股票代码或名称" value={keyword}
          onChange={(e) => { setKeyword(e.target.value); setPage(1); }} />
        <label className="scan-export"><input type="checkbox" checked={includeMatrix} disabled={!statistics} onChange={(e) => setIncludeMatrix(e.target.checked)} />含统计矩阵</label>
        <button type="button" disabled={!progress || (!visible.length && !(includeMatrix && statistics)) || exporting} onClick={() => void save()}>{exporting ? "正在导出…" : previous ? "↓ 导出上次任务 Excel" : "↓ 导出明细 Excel"}</button>
      </div>
      {message ? <p className="scan-feedback" role="status">{message}</p> : null}
      {visible.length ? <>
        <div className="scan-table-wrap"><table className="scan-table">
          <thead><tr><th>股票</th><th>信号日</th><th>买入价</th><th>趋势分</th><th>MI / 进入线</th><th>策略收益（%）</th><th>操作</th></tr></thead>
          <tbody>{visible.slice((currentPage - 1) * pageSize, currentPage * pageSize).map((entry) => {
            const key = entryKey(entry);
            const target: ChartTarget = { period: "101", time: entry.signalDate, massEnd: entry.signalDate };
            return <Fragment key={key}>
              <tr>
                <td><div className="scan-expand"><button type="button" aria-expanded={expanded === key} aria-label={(expanded === key ? "收起 " : "展开 ") + entry.stock.name + " 的配对"}
                  onClick={() => setExpanded(expanded === key ? "" : key)}>{expanded === key ? "−" : "+"}</button>
                  <StockButton stock={entry.stock} onClick={() => actions.open(entry.stock, context, target)} /></div></td>
                <td>{entry.signalDate}<small>{entry.adaptive ? "自适应 P90" : "经典 27 / 26.5"}</small></td>
                <td>{scanNumber(entry.buyPrice)}</td><td><TrendScore evidence={entry.evidence} /></td>
                <td>{scanNumber(entry.mi)} / {scanNumber(entry.enter)}</td>
                <td><div className="scan-returns">{entry.fills.map((fill) => <span key={fill.strategy}
                  title={strategies[fill.strategy] + " · " + closeLabels[fill.state]}
                  className={"scan-badge " + fill.state + " " + scanTone(returns(fill))}>{scanPercent(returns(fill))}{symbols[fill.state]}</span>)}</div></td>
                <td><RowActions actions={actions} stock={entry.stock} context={context} target={target} showMonitor /></td>
              </tr>
              {expanded === key ? <tr className="scan-expanded"><td colSpan={7}><Pairs entry={entry} /></td></tr> : null}
            </Fragment>;
          })}</tbody>
        </table></div>
        <Pager page={currentPage} total={visible.length} hasNext={currentPage * pageSize < visible.length} change={setPage} />
      </> : <Empty>{running ? "正在回测，入场事件将逐步显示。" : rows.length ? "当前筛选无事件。" : statistics ? "本次样本没有入场事件。" : "选择日 K 回看范围，开始回测后查看 9 种策略。"}</Empty>}
    </section>
  </>;
}
