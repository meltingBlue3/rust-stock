import { invoke } from "@tauri-apps/api/core";
import { useEffect, useMemo, useState } from "react";
import { instrumentDisplayCode, instrumentPriceDecimals, selectMarketSessionForInstrument } from "../../quotes.ts";
import { beijingDateTime, numeric, referenceLines, type Direction, type Editor, type Journal as JournalData, type Jump, type TradeRow } from "../../trading.ts";
import { calculateFifo } from "../../tradingFifo.ts";
import type { AllMarketSessions } from "../../types.ts";
import { Dialog, NumberCell, StockLabel } from "./shared.tsx";
import { useLiveQuotes } from "./useLiveQuotes.ts";

const emptyRows: TradeRow[] = [];
const pageSize = 20;
const datePreset = ["全部", "本月", "近30日", "今日"] as const;
type DatePreset = typeof datePreset[number];
const dateMinus = (today: string, days: number) => new Date(new Date(today + "T00:00:00Z").getTime() - days * 86_400_000).toISOString().slice(0, 10);
const columns = ["标的", "方向", "成交价", "数量", "成交金额", "手续费", "当日收盘 / 现价", "FIFO 盈亏额", "收益率", "交易时间", "止损 / 止盈", "交易理由与心态", "操作"];

export function Journal({ enabled, visible, version, sessions, edit, jump }: {
  enabled: boolean; visible: boolean; version: number; sessions: AllMarketSessions | null;
  edit: (draft: Editor) => void; jump: (target: Jump) => void;
}) {
  const [data, setData] = useState<JournalData>();
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [loading, setLoading] = useState(false);
  const [importOpen, setImportOpen] = useState(false);
  const [remove, setRemove] = useState<TradeRow>();
  const [busy, setBusy] = useState(false);
  const [audit, setAudit] = useState(false);
  const [refresh, setRefresh] = useState(0);
  const [query, setQuery] = useState("");
  const [filterQuery, setFilterQuery] = useState("");
  const [direction, setDirection] = useState<Direction | "">("");
  const [start, setStart] = useState("");
  const [end, setEnd] = useState("");
  const [preset, setPreset] = useState<DatePreset | "">("全部");
  const [page, setPage] = useState(1);
  const records = data?.records ?? emptyRows;
  const today = data?.today ?? beijingDateTime().slice(0, 10);
  const trading = records.some((record) => selectMarketSessionForInstrument(sessions, record.instrument)?.phase === "open");
  useEffect(() => {
    const task = window.setTimeout(() => { setFilterQuery(query.trim().toLocaleLowerCase()); setPage(1); }, 400);
    return () => window.clearTimeout(task);
  }, [query]);
  useEffect(() => {
    if (!enabled || !visible) return;
    let disposed = false;
    let busy = false;
    const fetchJournal = async (initial = false) => {
      if (busy) return;
      busy = true;
      if (initial) setLoading(true);
      try {
        const journal = await invoke<JournalData>("trading_journal");
        if (disposed) return;
        setData(journal);
        if (initial) { setError(""); setLoading(false); }
        if (journal.records.some((record) => record.closePrice === null && record.tradingTime.slice(0, 10) < journal.today)) {
          if (await invoke<boolean>("trading_backfill") && !disposed) {
            const updated = await invoke<JournalData>("trading_journal");
            if (!disposed) setData(updated);
          }
        }
      } catch (error) {
        if (!disposed) setError(String(error));
      } finally {
        busy = false;
        if (!disposed) setLoading(false);
      }
    };
    void fetchJournal(true);
    const timer = window.setInterval(() => void fetchJournal(), 10_000);
    return () => { disposed = true; window.clearInterval(timer); };
  }, [visible, enabled, version, refresh]);
  const quoteKeys = useMemo(() => [...new Set(records.map((record) => record.instrumentKey))], [records]);
  const live = useLiveQuotes(quoteKeys, visible && enabled, refresh);
  const fifo = useMemo(() => calculateFifo(records, live.quotes, today), [records, live.quotes, today]);
  const filtered = useMemo(() => records.filter((row) => {
    const date = row.tradingTime.slice(0, 10);
    return (!start || date >= start) && (!end || date <= end) && (!direction || row.direction === direction) &&
      (!filterQuery || (row.instrument.name + " " + instrumentDisplayCode(row.instrument)).toLowerCase().includes(filterQuery));
  }).reverse(), [records, start, end, direction, filterQuery]);
  const pages = Math.max(1, Math.ceil(filtered.length / pageSize));
  const activePage = Math.min(page, pages);
  const resetPage = () => setPage(1);
  function setRange(option: DatePreset) {
    setPreset(option);
    setStart(option === "全部" ? "" : option === "本月" ? today.slice(0, 7) + "-01" : option === "近30日" ? dateMinus(today, 29) : today);
    setEnd(option === "全部" ? "" : today);
    resetPage();
  }
  async function perform(command: "trading_import" | "trading_template" | "trading_delete", id?: number) {
    if (busy) return;
    setBusy(true); setNotice(""); setError("");
    try {
      const result = await invoke(command, id === undefined ? undefined : { id });
      if (command === "trading_import" && result) { setImportOpen(false); setRefresh((i) => i + 1); }
      if (command === "trading_template" && typeof result === "string") setNotice("模板已保存至 " + result);
      if (command === "trading_delete") { setRemove(undefined); setRefresh((i) => i + 1); }
    } catch (error) { setError(String(error)); }
    finally { setBusy(false); }
  }
  const add = () => edit({ type: "trade" });
  return <section className="phase4e-scroll" aria-label="手工交易日志">
    <section className="phase4e-card phase4e-summary">
      <header className="phase4e-section-head">
        <div><h2>全量 FIFO 盈亏</h2><small>基于全量流水核算 · 列表筛选不影响统计</small></div>
        <div><span className="phase4e-tag">{trading ? "盘中估值" : "休市 · 最近收盘估值"}{live.refreshed ? " · " + live.refreshed : ""}</span>
          <button type="button" className="btn-secondary" onClick={() => setAudit(!audit)} aria-expanded={audit}>{audit ? "收起批次" : "核对 FIFO 持仓批次"}</button></div>
      </header>
      {[...fifo.currencies.entries()].map(([currency, stats]) => {
        const total = [
          ["持仓股票数", stats.symbols.size], ["持仓成本", stats.cost], ["持仓市值", stats.value],
          ["总买入", stats.buy], ["总卖出", stats.sell], ["总盈亏", stats.pnl], ["总收益率", stats.returnPct],
        ] as const;
        const daily = [
          ["当日买入", stats.dayBuy], ["当日卖出", stats.daySell], ["当日已实现", stats.dayRealized], ["当日浮动", stats.dayFloating],
          ["当日总盈亏", stats.dayPnl], ["当日收益率", stats.dayReturnPct],
        ] as const;
        return <div className="phase4e-currency" key={currency}>
          <div className="phase4e-kpis">{total.map(([label, value], index) => <div key={label}>
            <small>{label}{index === 0 || index === 6 ? "" : " · " + currency}</small>
            <strong title={index === 5 ? "已实现 " + numeric.format(stats.sell - stats.soldCost) + " · 浮盈 " + numeric.format(stats.value - stats.cost) + " · 费用 " + numeric.format(stats.fees) : undefined}>
              {index === 0 ? value.toLocaleString("zh-CN") : <NumberCell value={value} sign={index >= 5} percent={index === 6} />}
            </strong>
          </div>)}</div>
          <div className="phase4e-kpis daily">{daily.map(([label, value], index) => <div key={label}>
            <small>{label}</small><strong><NumberCell value={value} sign={index >= 2} percent={index === 5} /></strong>
          </div>)}</div>
          {stats.unpriced ? <small>{stats.unpriced} 个批次暂无报价或收盘快照，暂按成本估值。</small> : null}
        </div>;
      })}
      {audit ? <div className="phase4e-audit">
        <strong>剩余买入批次</strong>
        {fifo.positions.length ? <div className="phase4e-table-wrap"><table className="phase4e-table compact"><thead><tr>
          {["标的", "买入时间", "买入价", "原数量 → 剩余", "估值", "分摊费用", "浮动盈亏"].map((label) => <th key={label}>{label}</th>)}
        </tr></thead><tbody>{fifo.positions.map(({ record, remaining, mark, fee, pnl }) => <tr key={record.id}>
          <td><StockLabel stock={record.instrument} /></td><td>{record.tradingTime.replace("T", " ")}</td><td><NumberCell value={record.price} /></td>
          <td>{record.quantity} → {remaining}</td><td><NumberCell value={mark} /></td><td><NumberCell value={fee} /></td><td><NumberCell value={pnl} sign /></td>
        </tr>)}</tbody></table></div> : <p>暂无剩余持仓批次。</p>}
        <strong>最近卖出 FIFO 扣减</strong>
        {fifo.settlements.length ? <ul>{fifo.settlements.map((row) => {
          const result = fifo.rows.get(row.id)!;
          return <li key={row.id}>{row.instrument.name} · {row.tradingTime.replace("T", " ")} · 扣减 {result.effective} 股 · 成本 {numeric.format(result.cost)} · 盈亏 <NumberCell value={result.pnl} sign /></li>;
        })}</ul> : <p>暂无有效卖出。</p>}
      </div> : null}
    </section>
    <section className="phase4e-card phase4e-records">
      <div className="phase4e-toolbar">
        <div className="phase4e-filters">
          {datePreset.map((label) => <button type="button" key={label} className={"phase4e-chip " + (preset === label ? "selected" : "")} onClick={() => setRange(label)}>{label}</button>)}
          <input type="date" aria-label="交易起始日期" value={start} onChange={(event) => { setStart(event.target.value); setPreset(""); resetPage(); }} />
          <span>至</span>
          <input type="date" aria-label="交易结束日期" value={end} onChange={(event) => { setEnd(event.target.value); setPreset(""); resetPage(); }} />
          <select aria-label="交易方向" value={direction} onChange={(event) => { setDirection(event.target.value as Direction | ""); resetPage(); }}>
            <option value="">全部方向</option><option value="buy">买入</option><option value="sell">卖出</option>
          </select>
          <input type="search" aria-label="筛选流水标的" placeholder="代码 / 名称" value={query} onChange={(event) => setQuery(event.target.value)} />
          <button type="button" className="phase4e-link" onClick={() => { setRange("全部"); setDirection(""); setQuery(""); setFilterQuery(""); }}>重置</button>
        </div>
        <div className="phase4e-actions">
          <button type="button" className="btn-primary" disabled={!enabled} onClick={add}>+ 添加交易记录</button>
          <button type="button" className="btn-secondary" disabled={!enabled} onClick={() => setImportOpen(true)}>↑ 导入 Excel / 券商成交</button>
          <button type="button" className="btn-secondary" disabled={!enabled || busy} onClick={() => void perform("trading_template")}>↓ 下载 .xlsx 模板</button>
          <button type="button" className="btn-secondary" onClick={() => setRefresh((i) => i + 1)} disabled={!enabled || loading}>刷新现价</button>
        </div>
      </div>
      {error || live.error || notice ? <p className={"phase4e-message " + (error || live.error ? "warn" : "")} role="status">{error || notice || live.error}</p> : null}
      {data?.receipt ? <details className="phase4e-message"><summary>共 {data.receipt.total} 条 · 成功导入 {data.receipt.imported} 条，跳过 {data.receipt.skipped} 条，失败 {data.receipt.failed} 条</summary>
        {data.receipt.errors.map((item) => <p key={item}>{item}</p>)}</details> : null}
      {filtered.length ? <>
        <div className="phase4e-table-wrap"><table className="phase4e-table journal">
          <thead><tr>{columns.map((column) => <th key={column}>{column}</th>)}</tr></thead>
          <tbody>{filtered.slice((activePage - 1) * pageSize, activePage * pageSize).map((row) => {
            const r = fifo.rows.get(row.id)!;
            const historical = row.tradingTime.slice(0, 10) < today;
            const decimals = instrumentPriceDecimals(row.instrument, live.quotes[row.instrumentKey]);
            return <tr key={row.id}>
              <td><StockLabel stock={row.instrument} /></td>
              <td><span className={"phase4e-tag " + row.direction}>{row.direction === "buy" ? "买入" : "卖出"}</span></td>
              <td><NumberCell value={row.price} decimals={decimals} /></td><td>{row.quantity.toLocaleString("zh-CN")}</td>
              <td><NumberCell value={row.price * row.quantity} /></td><td><NumberCell value={row.fee} /></td>
              <td><NumberCell value={r.close} decimals={decimals} /> <span className={"phase4e-tag " + (historical ? "" : "live")} title={historical ? "历史交易日不复权收盘" : "实时报价"}>
                {historical ? r.close === null ? "待补" : "快照" : live.stale.has(row.instrumentKey) ? "旧" : "实时"}
              </span></td>
              <td><NumberCell value={r.pnl} sign /> {row.direction === "buy" ? <small>{r.remaining ? "余 " + r.remaining + " 股" : "已清仓"}</small>
                : r.effective < row.quantity ? <span className="phase4e-tag warn">超仓按 {r.effective} 股算</span> : null}</td>
              <td><NumberCell value={r.returnPct} sign percent /></td><td>{row.tradingTime.replace("T", " ")}</td>
              <td><NumberCell value={row.stopLoss || null} decimals={decimals} /> / <NumberCell value={row.takeProfit || null} decimals={decimals} /></td>
              <td className="phase4e-truncate" title={[row.reason, row.notes].filter(Boolean).join("\n")}>{[row.reason, row.notes].filter(Boolean).join(" · ") || "—"}</td>
              <td className="phase4e-row-actions">
                <button className="phase4e-link" type="button" onClick={() => jump({ instrument: row.instrument, from: "journal",
                  lines: referenceLines("交易", { cost: row.price, stopLoss: row.stopLoss, takeProfit: row.takeProfit }) })}>看K线 ↗</button>
                <button className="phase4e-link" type="button" onClick={() => edit({ type: "trade", record: row })}>编辑</button>
                <button className="phase4e-link danger" type="button" onClick={() => setRemove(row)}>删除</button>
              </td>
            </tr>;
          })}</tbody>
        </table></div>
        <footer className="phase4e-pagination">
          <span>共 {filtered.length} 条 · 第 {activePage} / {pages} 页</span>
          <button type="button" className="btn-secondary" disabled={activePage <= 1} onClick={() => setPage(activePage - 1)}>上一页</button>
          <button type="button" className="btn-secondary" disabled={activePage >= pages} onClick={() => setPage(activePage + 1)}>下一页</button>
        </footer>
      </> : <div className="phase4e-empty">
        <strong>{loading ? "正在载入流水…" : records.length ? "没有匹配的交易记录" : "暂无交易记录"}</strong>
        {!records.length && !loading ? <div><button type="button" className="btn-primary" disabled={!enabled} onClick={add}>+ 添加第一笔交易</button>
          <button type="button" className="btn-secondary" disabled={!enabled} onClick={() => setImportOpen(true)}>导入券商成交</button></div> : null}
      </div>}
    </section>
    {importOpen ? <Dialog title="导入交易记录" close={() => setImportOpen(false)} busy={busy}>
      <div className="phase4e-dialog-body"><h3>券商历史成交 / 交割单</h3>
        <p>支持 .xlsx、Tab 分隔文本 .xls 和 UTF-8 / GBK .csv。将自动识别表头、汇总费用、跳过非交易和重复记录。</p>
        <p className="phase4e-message warn">同批交易请勿重复导入成交查询与交割单。</p>
        <h3>手工填写</h3><p>下载双表 .xlsx 模板，填写「交易记录」工作表后导入。</p>
        {error ? <p className="phase4e-message warn">{error}</p> : null}
      </div>
      <footer><button type="button" className="btn-secondary" disabled={busy} onClick={() => void perform("trading_template")}>下载模板</button>
        <button type="button" className="btn-primary" disabled={busy} onClick={() => void perform("trading_import")}>{busy ? "处理中…" : "选择导入文件"}</button></footer>
    </Dialog> : null}
    {remove ? <Dialog title="删除交易记录" close={() => setRemove(undefined)} busy={busy}>
      <div className="phase4e-dialog-body"><p>删除 {remove.instrument.name} 的这笔成交后，将重新核算后续 FIFO 盈亏。</p>{error ? <p role="alert">{error}</p> : null}</div>
      <footer><button type="button" className="btn-secondary" disabled={busy} onClick={() => setRemove(undefined)}>取消</button>
        <button type="button" className="btn-danger" disabled={busy} onClick={() => void perform("trading_delete", remove.id)}>删除记录</button></footer>
    </Dialog> : null}
  </section>;
}
