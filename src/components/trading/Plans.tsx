import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import { instrumentDisplayCode, instrumentKey, selectMarketSessionForInstrument } from "../../quotes.ts";
import { beijingDateTime, bestScenario, effectivePrice, numeric, planActions, planChannels, planStates, referenceLines, ruleLabels,
  type Editor, type Jump, type Plan, type PlanSnapshot, type PlanState, type Rule, type Scenario } from "../../trading.ts";
import type { AllMarketSessions, Quote, TimeshareBundle } from "../../types.ts";
import { Dialog, NumberCell, StockLabel } from "./shared.tsx";
import { useLiveQuotes } from "./useLiveQuotes.ts";

const emptyPlans: Plan[] = [];
const planColumns = ["有效日期", "标的", "最新价 / 涨跌", "迷你分时", "状态", "盘中预警", "情景与价位", "策略说明", "操作"];
const pageSize = 10;
type SparkData = { values: number[]; previous: number; date: string };

function Sparkline({ data, stale }: { data?: SparkData; stale: boolean }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const ctx = canvas.current?.getContext("2d");
    if (!ctx || !data?.values.length) return;
    const width = ctx.canvas.width, height = ctx.canvas.height;
    const prices = data.previous ? [...data.values, data.previous] : data.values;
    const lower = Math.min(...prices), upper = Math.max(...prices);
    const y = (price: number) => height - 5 - (height - 10) * (upper === lower ? 0.5 : (price - lower) / (upper - lower));
    ctx.clearRect(0, 0, width, height);
    if (data.previous > 0) {
      ctx.setLineDash([4, 4]); ctx.strokeStyle = "#8797ac"; ctx.lineWidth = 1;
      ctx.beginPath(); ctx.moveTo(0, y(data.previous)); ctx.lineTo(width, y(data.previous)); ctx.stroke(); ctx.setLineDash([]);
    }
    ctx.strokeStyle = "#1756a5"; ctx.lineWidth = 2; ctx.beginPath();
    for (let index = 0; index < data.values.length; index++) {
      const x = index * (width - 4) / Math.max(1, data.values.length - 1) + 2;
      if (index === 0) ctx.moveTo(x, y(data.values[index]));
      else ctx.lineTo(x, y(data.values[index]));
    }
    ctx.stroke();
  }, [data]);
  return data?.values.length ? <canvas ref={canvas} width={140} height={44} className={"phase4e-spark " + (stale ? "stale" : "")}
    role="img" aria-label={data.date + " 分时走势，虚线为昨收" + (stale ? "，旧数据" : "")} /> : <small>{stale ? "分时暂不可用" : "—"}</small>;
}

function useSparklines(plans: Plan[], sessions: AllMarketSessions | null, enabled: boolean, refresh: number) {
  const fingerprint = [...new Set(plans.map((plan) => instrumentKey(plan.instrument)))].sort().join("|");
  const tradingKeys = [...new Set(plans.filter((p) => selectMarketSessionForInstrument(sessions, p.instrument)?.phase === "open")
    .map((p) => instrumentKey(p.instrument)))].sort().join("|");
  const [state, setState] = useState({ data: {} as Record<string, SparkData>, stale: new Set<string>() });
  useEffect(() => {
    if (!enabled || !fingerprint) return;
    let disposed = false;
    let busy = false;
    async function run(keys: string[]) {
      if (busy || !keys.length) return;
      busy = true;
      const results = await Promise.allSettled(keys.map((input) => invoke<TimeshareBundle>("timeshare_series", { input, days: 1 })));
      busy = false;
      if (disposed) return;
      setState((previous) => {
        const data = { ...previous.data }, stale = new Set(previous.stale);
        for (const [index, result] of results.entries()) {
          const key = keys[index];
          const day = result.status === "fulfilled" ? result.value.days[0] : undefined;
          const values = day?.points.map((p) => p.price).filter((price) => Number.isFinite(price) && price > 0);
          if (day && values?.length) { data[key] = { values, previous: day.preClose, date: day.date }; stale.delete(key); }
          else stale.add(key);
        }
        return { data, stale };
      });
    }
    void run(fingerprint.split("|"));
    const timer = tradingKeys ? window.setInterval(() => void run(tradingKeys.split("|")), 10_000) : undefined;
    return () => { disposed = true; window.clearInterval(timer); };
  }, [fingerprint, tradingKeys, enabled, refresh]);
  return state;
}

const levels = (s: Scenario) => [
  { label: "止损", rule: "stop_loss", value: s.stopLoss }, { label: "触发下限", rule: "trigger", value: s.triggerMin },
  { label: "触发上限", rule: "trigger", value: s.triggerMax }, { label: "目标1", rule: "first", value: s.firstMin },
  { label: "目标2", rule: "second", value: s.secondMin },
] as const;

function hits(s: Scenario, price: number | null): Rule[] {
  if (price === null) return [];
  if (s.stopLoss > 0 && price <= s.stopLoss) return ["stop_loss"];
  const result: Rule[] = [];
  if (s.triggerMin > 0 && price >= s.triggerMin && price <= s.triggerMax) result.push("trigger");
  if (s.firstMin > 0 && price >= s.firstMin) result.push("first");
  if (s.secondMin > 0 && price >= s.secondMin) result.push("second");
  return result;
}

function LevelScale({ scenario, price }: { scenario: Scenario; price: number | null }) {
  const marks = levels(scenario).filter((level, index) => level.value > 0 && (index !== 2 || level.value !== scenario.triggerMin));
  if (!marks.length) return <small className="phase4e-muted">尚未设置量化价位</small>;
  const values = [...marks.map(({ value }) => value), ...(price === null ? [] : [price])];
  const low = Math.min(...values), high = Math.max(...values);
  const loc = (value: number) => high === low ? 50 : 5 + (value - low) / (high - low) * 90;
  const active = hits(scenario, price);
  return <div className="phase4e-levels">
    <div className="phase4e-ruler" aria-label="现价相对计划阈值">
      {scenario.triggerMin > 0 && scenario.triggerMax > scenario.triggerMin ? <i className="phase4e-trigger-range"
        style={{ left: loc(scenario.triggerMin) + "%", width: (loc(scenario.triggerMax) - loc(scenario.triggerMin)) + "%" }} /> : null}
      {marks.map(({ label, rule, value }) => <i className={"phase4e-mark " + rule} key={label} style={{ left: loc(value) + "%" }} title={label + " " + numeric.format(value)} />)}
      {price !== null ? <i className="phase4e-current" style={{ left: loc(price) + "%" }} title={"现价 " + numeric.format(price)} /> : null}
    </div>
    <div className="phase4e-level-labels">
      {marks.map(({ label, rule, value }) => <span key={label} className={active.includes(rule) ? "hit " + rule : ""}>{label} {numeric.format(value)}</span>)}
    </div>
  </div>;
}

function planQuote(quote: Quote | undefined, sessions: AllMarketSessions | null) {
  const us = sessions?.us;
  if (quote?.market !== "US" || (us?.phase !== "pre" && us?.phase !== "post")) return quote;
  const extended = quote.extendedQuote;
  if (!extended || extended.session !== us.phase || extended.tradingDate !== us.exchangeDate || !extended.exchangeTime) return undefined;
  return { ...quote, price: extended.price, changePercent: extended.changePercent, tradingDate: extended.tradingDate, time: extended.exchangeTime };
}

function PlanDetail({ plan, exchangeDate, quote, close, edit, jump, updating }: {
  plan: Plan; exchangeDate: string; quote?: Quote; close: () => void; updating: boolean; edit: (draft: Editor) => void; jump: (target: Jump) => void;
}) {
  const price = effectivePrice(quote);
  const scenario = bestScenario(plan, price);
  const details = plan.details;
  const dateRange = plan.startDate + (plan.endDate && plan.endDate !== plan.startDate ? " 至 " + plan.endDate : "");
  return <Dialog title="操作计划详情" close={close} wide drawer>
    <div className="phase4e-dialog-body plan-detail">
      <div className="phase4e-detail-metadata">
        <div><small>标的</small><StockLabel stock={plan.instrument} /></div>
        <div><small>有效日期</small><strong>{dateRange}</strong></div>
        <div><small>状态 / 盘中预警</small><strong>{planStates[plan.status]} · {plan.enableAlert ? "开启" : "关闭"}</strong></div>
        <div><small>现价 / 涨跌</small><strong><NumberCell value={price} /> <NumberCell value={quote?.changePercent} percent sign /></strong></div>
      </div>
      {plan.softDeleted ? <p className="phase4e-message warn">该标的已移出自选，暂停盘中提醒。</p> : null}
      {details.assessment ? <section><h3>总体判断</h3><p>{details.assessment}</p></section> : null}
      <section><h3>多情景操作方案</h3>
        {details.scenarios.map((s, index) => {
          const state = plan.rules?.[index];
          return <article key={index} className="phase4e-form-group">
            <div className="phase4e-section-head"><strong>{s.title || "情景 " + (index + 1)}</strong>
              <span className="phase4e-tag">{planActions[s.actionType]}{s.ideal ? " · ★ 最理想" : ""}</span></div>
            <dl className="phase4e-detail-grid">
              {([["触发条件", s.condition], ["动作", s.action], ["仓位", s.position], ["买入区间", s.buyRange], ["止损", s.stopLossText],
                ["第一目标", s.firstTargetText], ["第二目标", s.secondTargetText], ["策略说明", s.notes]] as const)
                .filter(([, value]) => value).map(([label, value]) => <div key={label}><dt>{label}</dt><dd>{value}</dd></div>)}
            </dl>
            <LevelScale scenario={s} price={price} />
            <div className="phase4e-level-labels">
              {[["触发下限", s.triggerMin], ["触发上限", s.triggerMax], ["止损", s.stopLoss], ["目标1下限", s.firstMin], ["目标1上限", s.firstMax],
                ["目标2下限", s.secondMin], ["目标2上限", s.secondMax]].map(([label, value]) => <span key={label}>{label} {value || "—"}</span>)}
            </div>
            <div className="phase4e-rule-state">
              <span>止损 · {state?.stopAt ? "上次 " + new Date(state.stopAt * 1000).toLocaleTimeString("zh-CN", { timeZone: "Asia/Shanghai" }) : "未触发"} / 30 分钟冷却</span>
              <span>情景 · {state?.insideTrigger ? "区间内已触发" : "等待进入区间"}</span>
              <span>第一目标 · {state?.firstDate === exchangeDate ? "今日已触发" : "今日未触发"}</span>
              <span>第二目标 · {state?.secondDate === exchangeDate ? "今日已触发" : "今日未触发"}</span>
            </div>
          </article>;
        })}
      </section>
      <section><h3>操作纪律</h3><ol>{details.disciplines.map((d, index) => <li key={index}><strong>{d.principle || "纪律 " + (index + 1)}</strong> {d.description}</li>)}</ol></section>
      {([["一句话总结", details.summary], ["风险提示", details.risk], ["备注", details.notes]] as const).filter(([, value]) => value)
        .map(([label, value]) => <section key={label} className={label === "风险提示" ? "phase4e-message warn" : ""}><h3>{label}</h3><p>{value}</p></section>)}
    </div>
    <footer>
      <button type="button" className="btn-primary" onClick={() => edit({ type: "trade", seed: { instrument: plan.instrument, price: price ?? undefined,
        stopLoss: scenario.stopLoss, takeProfit: scenario.secondMin || scenario.firstMin, direction: scenario.actionType === "stop_loss" ? "sell" : "buy",
        reason: [scenario.title, scenario.action, scenario.position].filter(Boolean).join(" · ") } })}>按此计划记一笔交易</button>
      <button type="button" className="btn-secondary" disabled={updating} onClick={() => edit({ type: "plan", plan })}>编辑计划</button>
      <button type="button" className="btn-secondary" onClick={() => jump({ instrument: plan.instrument, from: "plans", lines: referenceLines("计划", { scenario }) })}>看K线 ↗</button>
    </footer>
  </Dialog>;
}

export function Plans({ enabled, visible, data, loadError, sessions, detailId, onDetail, reload, settings, edit, jump }: {
  enabled: boolean; visible: boolean; data?: PlanSnapshot; loadError: string; sessions: AllMarketSessions | null;
  detailId: number | null; onDetail: (id: number | null) => void; reload: () => Promise<void>; settings: () => void;
  edit: (draft: Editor) => void; jump: (target: Jump) => void;
}) {
  const [refresh, setRefresh] = useState(0);
  const [query, setQuery] = useState("");
  const [date, setDate] = useState("");
  const [status, setStatus] = useState<PlanState | "">("");
  const [alertOnly, setAlertOnly] = useState(false);
  const [page, setPage] = useState(1);
  const [busy, setBusy] = useState<number>();
  const [deleteId, setDeleteId] = useState<number>();
  const [error, setError] = useState("");
  const plans = data?.plans ?? emptyPlans;
  const current = data?.status;
  const today = current?.today ?? beijingDateTime().slice(0, 10);
  const trading = [sessions?.cn, sessions?.hk, sessions?.us].some((session) => session?.isTrading);
  const normalized = query.trim().toLowerCase();
  const filtered = plans.filter((p) => (!status || p.status === status) && (!alertOnly || p.enableAlert) &&
    (!date || (p.startDate <= date && date <= (p.endDate ?? p.startDate))) &&
    (!normalized || (p.instrument.name + " " + instrumentDisplayCode(p.instrument)).toLowerCase().includes(normalized)));
  const pages = Math.max(1, Math.ceil(filtered.length / pageSize)), currentPage = Math.min(page, pages);
  const slice = filtered.slice((currentPage - 1) * pageSize, currentPage * pageSize);
  const target = plans.find((plan) => plan.id === detailId);
  const live = useLiveQuotes([...slice, ...(target ? [target] : [])].map((p) => instrumentKey(p.instrument)), visible && enabled, refresh, trading);
  const spark = useSparklines(slice, sessions, visible && enabled, refresh);
  async function mutate(id: number, kind: "update" | "delete", patch: { status?: PlanState; enabled?: boolean } = {}) {
    if (busy !== undefined) return;
    setError(""); setBusy(id);
    try {
      await invoke("operation_plan_" + kind, { id, ...patch });
      if (kind === "delete") { if (id === detailId) onDetail(null); setDeleteId(undefined); }
      await reload();
    } catch (error) { setError(String(error)); }
    finally { setBusy(undefined); }
  }
  const add = () => edit({ type: "plan" });
  function openChart(p: Plan, timeshare = false) {
    const scenario = bestScenario(p, effectivePrice(planQuote(live.quotes[instrumentKey(p.instrument)], sessions)));
    jump({ instrument: p.instrument, from: "plans", lines: referenceLines("计划", { scenario }), timeshare });
  }
  return <section className="phase4e-scroll" aria-label="操作计划与盘中提醒">
    <section className="phase4e-card phase4e-monitor">
      <div><h2>盘中计划监控</h2><span className={"phase4e-tag " + (trading ? "live" : "warn")}>{trading ? "盘中轮询 · 60s" : "休市待机"}</span></div>
      <div><span>今日生效 <strong>{current?.active ?? 0}</strong> 份</span><span>今日触发 <strong>{current?.triggered ?? 0}</strong> 次</span></div>
      <div><span>软件内提醒{current?.feishu ? " / 飞书" : ""}{current?.dingtalk ? " / 钉钉" : ""}</span>
        <button type="button" className="phase4e-link" disabled={!enabled} onClick={settings}>通知配置 ↗</button>
        <button type="button" className="btn-secondary" disabled={!enabled} onClick={() => { void reload(); setRefresh((i) => i + 1); }}>刷新行情</button></div>
    </section>
    <section className="phase4e-card phase4e-records">
      <div className="phase4e-toolbar">
        <div className="phase4e-filters">
          <input type="search" aria-label="筛选计划标的" placeholder="代码 / 名称" value={query} onChange={(event) => { setQuery(event.target.value); setPage(1); }} />
          <input type="date" aria-label="计划有效日期" value={date} onChange={(event) => { setDate(event.target.value); setPage(1); }} />
          <select aria-label="计划状态" value={status} onChange={(event) => { setStatus(event.target.value as PlanState | ""); setPage(1); }}>
            <option value="">全部状态</option>{Object.entries(planStates).map(([key, label]) => <option key={key} value={key}>{label}</option>)}
          </select>
          <label className="inline"><input type="checkbox" checked={alertOnly} onChange={(event) => { setAlertOnly(event.target.checked); setPage(1); }} /> 仅看已开预警</label>
          <button className="phase4e-link" type="button" onClick={() => { setQuery(""); setDate(""); setStatus(""); setAlertOnly(false); setPage(1); }}>重置</button>
        </div>
        <button type="button" className="btn-primary" disabled={!enabled} onClick={add}>+ 新增操作计划</button>
      </div>
      {error || loadError || live.error ? <p role="status" className="phase4e-message warn">{error || loadError || live.error}</p> : null}
      {slice.length ? <>
        <div className="phase4e-table-wrap"><table className="phase4e-table plans"><thead><tr>{planColumns.map((label) => <th key={label}>{label}</th>)}</tr></thead>
          <tbody>{slice.map((p) => {
            const key = instrumentKey(p.instrument);
            const quote = planQuote(live.quotes[key], sessions), price = effectivePrice(quote);
            const scenario = bestScenario(p, price);
            const dateEnd = p.endDate ?? p.startDate;
            const valid = p.startDate <= today && dateEnd >= today;
            const active = valid && (p.status === "pending" || p.status === "executing");
            const channels = p.details.channels.length ? p.details.channels.map((channel) => planChannels[channel]).join(" / ") : "全部已配置渠道";
            return <tr key={p.id}>
              <td>{p.startDate}{dateEnd !== p.startDate ? <small>至 {dateEnd}</small> : null}
                <span className={"phase4e-tag " + (active ? "live" : dateEnd < today ? "warn" : "")}>
                  {active ? "今日生效" : valid ? "日期有效" : dateEnd < today ? "日期已过" : "尚未开始"}</span></td>
              <td><button type="button" className="phase4e-link" onClick={() => onDetail(p.id)}><StockLabel stock={p.instrument} /></button></td>
              <td><NumberCell value={price} /><small><NumberCell value={quote?.changePercent} percent sign /> {live.stale.has(key) ? <span className="phase4e-tag warn">旧</span> : null}</small></td>
              <td><Sparkline data={spark.data[key]} stale={spark.stale.has(key)} /></td>
              <td><select aria-label={p.instrument.name + " 计划状态"} value={p.status} disabled={busy !== undefined}
                onChange={(event) => void mutate(p.id, "update", { status: event.target.value as PlanState })}>
                {Object.entries(planStates).map(([key, name]) => <option key={key} value={key}>{name}</option>)}
              </select></td>
              <td><label className="inline"><input type="checkbox" role="switch" aria-label={p.instrument.name + " 盘中预警"} checked={p.enableAlert} disabled={busy !== undefined}
                onChange={(event) => void mutate(p.id, "update", { enabled: event.target.checked })} /> {p.enableAlert ? "开启" : "关闭"}</label>
                <small>{channels}</small>{p.softDeleted ? <span className="phase4e-tag warn">已移出自选 · 暂停监控</span> : null}</td>
              <td><div className="phase4e-scenario-title"><span className="phase4e-tag">{planActions[scenario.actionType]}</span>
                <strong>{scenario.title || "情景方案"}</strong>{scenario.ideal ? <span className="phase4e-tag warn">★ 最理想</span> : null}</div>
                {scenario.condition ? <small>{scenario.condition}</small> : null}
                <LevelScale scenario={scenario} price={price} />
                {hits(scenario, price).map((rule) => <span key={rule} className={"phase4e-tag " + rule}>{ruleLabels[rule]}</span>)}
              </td>
              <td className="phase4e-truncate" title={scenario.notes || p.details.assessment}>{scenario.notes || p.details.assessment || "—"}</td>
              <td className="phase4e-row-actions">
                <button type="button" className="phase4e-link" onClick={() => onDetail(p.id)}>查看</button>
                <button type="button" className="phase4e-link" disabled={busy === p.id} onClick={() => edit({ type: "plan", plan: p })}>编辑</button>
                <button type="button" className="phase4e-link" onClick={() => openChart(p)}>看K线 ↗</button>
                <button type="button" className="phase4e-link" onClick={() => openChart(p, true)}>分时明细 ↗</button>
                <button type="button" className="phase4e-link danger" onClick={() => { setDeleteId(p.id); setError(""); }}>删除</button>
              </td>
            </tr>;
          })}</tbody></table></div>
        <footer className="phase4e-pagination"><span>共 {filtered.length} 份 · 第 {currentPage} / {pages} 页</span>
          <button type="button" className="btn-secondary" disabled={currentPage <= 1} onClick={() => setPage(currentPage - 1)}>上一页</button>
          <button type="button" className="btn-secondary" disabled={currentPage >= pages} onClick={() => setPage(currentPage + 1)}>下一页</button></footer>
      </> : <div className="phase4e-empty"><strong>{plans.length ? "没有匹配的操作计划" : "暂无操作计划"}</strong>
        {!plans.length ? <><p>为不同价位设置操作情景，在交易时段接收触发、止损和目标提醒。</p>
          <button type="button" className="btn-primary" disabled={!enabled} onClick={add}>+ 新增操作计划</button></> : null}</div>}
    </section>
    {visible && target ? <PlanDetail plan={target} exchangeDate={selectMarketSessionForInstrument(sessions, target.instrument)?.exchangeDate ?? today} quote={planQuote(live.quotes[instrumentKey(target.instrument)], sessions)} close={() => onDetail(null)} edit={edit} jump={jump} updating={busy === target.id} /> : null}
    {visible && deleteId !== undefined ? <Dialog title="删除操作计划" close={() => setDeleteId(undefined)} busy={busy !== undefined}>
      <div className="phase4e-dialog-body"><p>删除计划后将停止该计划的盘中提醒。</p>{error ? <p role="alert">{error}</p> : null}</div>
      <footer><button className="btn-secondary" type="button" disabled={busy !== undefined} onClick={() => setDeleteId(undefined)}>取消</button>
        <button className="btn-danger" type="button" disabled={busy !== undefined} onClick={() => void mutate(deleteId, "delete")}>删除计划</button></footer>
    </Dialog> : null}
  </section>;
}
