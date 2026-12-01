import { invoke } from "@tauri-apps/api/core";
import { useEffect, useEffectEvent, useState } from "react";
import { formatPeriodLabel, formatSignedPercent } from "../kline.ts";
import { instrumentDisplayCode, instrumentKey } from "../quotes.ts";
import { dayEpoch, formatCst, monitorPeriods, routeGroups, signalColors, signalLabels, signalPrice, todayCst, type SignalChannels, type SignalEvent, type SignalSettings } from "../chartStudies.ts";
import type { Instrument, PeriodCode } from "../types.ts";
import type { useSignalMonitor } from "./useSignalMonitor.ts";

export type SignalTab = "pool" | "feed" | "stats" | "channels";
type Monitor = ReturnType<typeof useSignalMonitor>;
type Props = { monitor: Monitor; tab: SignalTab; onTab: (tab: SignalTab) => void; onClose: () => void; onOpen: (key: string, period: PeriodCode, event?: SignalEvent) => void; onOpenScan: () => void };
const tabs: [SignalTab, string][] = [["pool", "监控池与参数"], ["feed", "信号流水"], ["stats", "信号收益统计"], ["channels", "通知渠道与托盘"]];
const statusLabels = { scanning: "正在扫描", running: "运行中", idle: "休市待机", empty: "监控池为空", disabled: "已关闭", error: "读取失败" };

function useQuery<T>(key: string, fetch: () => Promise<T>, active: boolean) {
  const [result, setResult] = useState<{ key: string; data?: T; error?: string }>({ key: "" });
  const latest = useEffectEvent(fetch);
  useEffect(() => {
    if (!active) return;
    let valid = true;
    void latest().then((data) => { if (valid) setResult({ key, data }); })
      .catch((reason: unknown) => { if (valid) setResult({ key, error: String(reason) }); });
    return () => { valid = false; };
  }, [active, key]);
  return { ...result, busy: active && result.key !== key };
}

function PeriodButtons({ periods, disabled, onChange }: { periods: PeriodCode[]; disabled?: boolean; onChange: (value: PeriodCode[]) => void }) {
  return <div className="phase4c-toolgroup">{monitorPeriods.map((period) =>
    <button type="button" key={period} disabled={disabled} aria-pressed={periods.includes(period)}
      onClick={() => onChange(periods.includes(period) ? periods.filter((p) => p !== period) : [...periods, period])}>{formatPeriodLabel(period)}</button>
  )}</div>;
}

function Pool({ monitor, onOpen }: Pick<Props, "monitor" | "onOpen">) {
  const [query, setQuery] = useState("");
  const [search, setSearch] = useState("");
  const [interval, setInterval] = useState<string | null>(null);
  useEffect(() => {
    const timer = window.setTimeout(() => setSearch(query.trim()), 180);
    return () => window.clearTimeout(timer);
  }, [query]);
  const result = useQuery(search, () => invoke<Instrument[]>("search_instruments", { query: search, limit: 12 }), Boolean(search));
  const { settings, pool, status, busy } = monitor;
  if (!settings) return <p role="status">正在读取信号监控配置…</p>;
  const update = (patch: Partial<SignalSettings>) => void monitor.saveSettings({ ...settings, ...patch });
  const rules = settings.rules;
  return <>
    <section className="signal-card signal-config-row">
      <label><input type="checkbox" checked={settings.enabled} disabled={busy} onChange={(e) => update({ enabled: e.target.checked })} /> 后台信号监控</label>
      <span className={`signal-status ${status?.state ?? ""}`}>{status ? statusLabels[status.state] : "加载中"} {status?.total ? `· ${status.done} / ${status.total} 任务` : ""}</span>
      <button type="button" disabled={!settings.enabled || !pool.length || status?.state === "scanning" || busy} onClick={() => void monitor.scan()}>⚡ 立即扫描</button>
      <form onSubmit={(e) => { e.preventDefault(); update({ interval: Number(interval ?? settings.interval) }); setInterval(null); }}>
        <label>间隔 <input type="number" min={15} max={600} value={interval ?? settings.interval} onChange={(e) => setInterval(e.target.value)} /> 秒</label>
        <button type="submit" disabled={interval === null || busy}>保存</button>
      </form>
      <label><input type="checkbox" checked={settings.sound} disabled={busy} onChange={(e) => update({ sound: e.target.checked })} /> 提示音</label>
      <label><input type="checkbox" checked={settings.voice} disabled={busy || !settings.sound} onChange={(e) => update({ voice: e.target.checked })} /> 语音念股名</label>
      <label><input type="checkbox" checked={settings.tema} disabled={busy} onChange={(e) => update({ tema: e.target.checked })} /> TEMA 转折</label>
    </section>
    <section className="signal-card">
      <header><strong>独立监控池（{pool.length}/50）</strong><span>从全市场搜索添加</span></header>
      <input className="signal-search" aria-label="搜索监控标的" placeholder="输入代码或名称" value={query} onChange={(e) => setQuery(e.target.value)} />
      {search ? <div className="signal-pool-results">
        {result.error ? <p role="alert">{result.error}</p> : result.busy ? <p>搜索中…</p> :
          result.data?.length ? result.data.map((item) => {
            const key = instrumentKey(item);
            const exists = pool.some((entry) => instrumentKey(entry.instrument) === key);
            return <button type="button" disabled={busy || exists || pool.length >= 50} key={key} onClick={() => {
              void monitor.changePool(key, []).then((added) => { if (added) setQuery(""); });
            }}>{item.name} {instrumentDisplayCode(item)} {exists ? "已监控" : "＋"}</button>;
          }) : <p>没有匹配的标的</p>}
      </div> : null}
      <div className="signal-default-periods"><span>默认周期</span><PeriodButtons periods={settings.defaultPeriods} disabled={busy} onChange={(value) => update({ defaultPeriods: value })} /></div>
      {pool.length ? <div className="phase4c-table-scroll"><table className="phase4c-table signal-pool-table">
        <thead><tr><th>标的</th><th>监控周期</th><th>操作</th></tr></thead>
        <tbody>{pool.map(({ instrument, periods, watched }) => {
          const key = instrumentKey(instrument);
          const warnings = Object.entries(status?.warnings ?? {}).filter(([id]) => id.startsWith(`${key}|`));
          return <tr key={key}><td><button type="button" className="signal-link" onClick={() => onOpen(key, (periods.length ? periods : settings.defaultPeriods)[0])}>{instrument.name} <small>{instrumentDisplayCode(instrument)}</small></button>{watched ? null : <small className="signal-chip">非自选</small>}
            {warnings.map(([id, reason]) => <small className="signal-warning" title={reason} key={id}>{formatPeriodLabel(id.split("|")[1])} · {reason}</small>)}</td>
            <td><PeriodButtons periods={periods} disabled={busy} onChange={(value) => void monitor.changePool(key, value)} />
              {periods.length ? null : <small>继承默认周期</small>}</td>
            <td><button type="button" disabled={busy} onClick={() => void monitor.changePool(key, null)}>移除</button></td></tr>;
        })}</tbody>
      </table></div> : <p className="signal-empty">关注自选之外的标的，或添加自选中的标的专门监控技术信号。</p>}
    </section>
    <section className="signal-card"><header><strong>15 路指标组合</strong>
      <label>模式 <select value={rules.mode} disabled={busy} onChange={(e) => update({ rules: { ...rules, mode: e.target.value as typeof rules.mode } })}>
        <option value="score">score · 共振分</option><option value="any">any · 任一命中</option><option value="all">all · 窗口全齐备</option>
      </select></label>
      <label>灵敏度 <select value={rules.sensitivity} disabled={busy} onChange={(e) => update({ rules: { ...rules, sensitivity: Number(e.target.value) as typeof rules.sensitivity } })}>
        <option value={4}>灵敏</option><option value={6}>标准</option><option value={7}>严格</option></select></label>
    </header>
      <div className="signal-matrix">{routeGroups.map(({ label, routes }) => <div key={label}>
        <strong>{label}（{routes.length}）</strong>
        {routes.map(([id, name]) => <label key={id}><input type="checkbox" disabled={busy} checked={rules.routes.includes(id)} onChange={() =>
          update({ rules: { ...rules, routes: rules.routes.includes(id) ? rules.routes.filter((r) => r !== id) : [...rules.routes, id] } })
        } />{name}</label>)}
      </div>)}</div>
      <p className="signal-note">留空时全部基础路由参与。日 K 与周 K 的共振满分为 19，分钟周期为 15。保存规则后将重新建立监控基线。首轮扫描仅记录基线。</p>
    </section>
  </>;
}

function Feed({ monitor, active, onOpen }: Pick<Props, "monitor" | "onOpen"> & { active: boolean }) {
  const [date, setDate] = useState(todayCst);
  const [range, setRange] = useState<{ start: string; end: string } | null>(null);
  const [search, setSearch] = useState("");
  const [sector, setSector] = useState("");
  const [kind, setKind] = useState("");
  const [page, setPage] = useState(0);
  useEffect(() => {
    if (!active || range) return;
    setDate(todayCst());
    const timer = window.setInterval(() => setDate(todayCst()), 10_000);
    return () => window.clearInterval(timer);
  }, [active, range]);
  const start = range?.start ?? `${date}T00:00`;
  const end = range?.end ?? `${date}T23:59`;
  const toEpoch = (value: string, last = false) => Math.floor(Date.parse(`${value}:${last ? "59" : "00"}+08:00`) / 1000);
  const valid = Number.isFinite(toEpoch(start)) && Number.isFinite(toEpoch(end)) && toEpoch(start) <= toEpoch(end, true);
  const query = { search, sector, kind, start: toEpoch(start), end: toEpoch(end, true), page };
  const result = useQuery(JSON.stringify([query, monitor.version]), () => invoke<SignalEvent[]>("signal_events", { filter: query }), active && valid);
  const changeRange = (patch: Partial<{ start: string; end: string }>) => { setRange({ start, end, ...patch }); setPage(0); };
  const reset = () => { setRange(null); setSearch(""); setSector(""); setKind(""); setPage(0); setDate(todayCst()); };
  return <>
    <section className="signal-card signal-filter">
      <input aria-label="代码或名称" placeholder="代码 / 名称" value={search} onChange={(e) => { setSearch(e.target.value); setPage(0); }} />
      <input aria-label="行业或概念" placeholder="行业 / 概念" value={sector} onChange={(e) => { setSector(e.target.value); setPage(0); }} />
      <select aria-label="信号类型" value={kind} onChange={(e) => { setKind(e.target.value); setPage(0); }}>
        <option value="">全部方向</option>{Object.entries(signalLabels).map(([kind, label]) => <option key={kind} value={kind}>{label}</option>)}
      </select>
      <label>从 <input type="datetime-local" value={start} onChange={(e) => changeRange({ start: e.target.value })} /></label>
      <label>至 <input type="datetime-local" value={end} onChange={(e) => changeRange({ end: e.target.value })} /></label>
      <span>CST</span><button type="button" onClick={reset}>重置</button>
    </section>
    {!valid ? <p role="alert">请选择有效的触发时间区间。</p> : null}
    {result.error ? <p role="alert">{result.error}</p> : null}
    {valid ? <div className="phase4c-table-scroll"><table className="phase4c-table signal-history">
      <thead><tr><th>类型</th><th>标的</th><th>板块 / 概念</th><th>周期</th><th>触发时间 (CST)</th><th>收盘价</th><th>强度 / 模式</th><th>去重与推送</th><th>定位</th></tr></thead>
      <tbody>{result.data?.slice(0, 50).map((row) => <tr key={row.id}>
        <td><span className="signal-kind" style={{ background: signalColors[row.signal.kind] }}>{signalLabels[row.signal.kind]}</span></td>
        <td>{row.name}<small>{row.instrumentKey.split(":")[2]}</small></td><td title={row.concepts}>{row.industry || row.concepts || "—"}</td><td>{row.periodLabel}</td>
        <td>{formatCst(row.triggeredAt)}</td><td>{signalPrice(row.signal.price)}</td>
        <td title={row.signal.reasons.join(" · ")}>{row.signal.maximum ? `${row.signal.score}/${row.signal.maximum} · ${row.mode}` : "TEMA"}</td>
        <td title={`${row.source} · ${row.delivery}`}>{row.origin === "chart" ? "图表" : "后台"}已登记<small>{row.delivery}</small></td>
        <td><button type="button" className="signal-link" onClick={() => onOpen(row.instrumentKey, row.period, row)}>看 K 线 ↗</button></td>
      </tr>)}</tbody>
    </table>
      {result.busy ? <p className="signal-empty" role="status">正在读取信号流水…</p> : !result.data?.length && !result.error ? <p className="signal-empty">该区间暂无信号</p> : null}
      <footer className="signal-pagination">
        <button type="button" disabled={page === 0 || result.busy} onClick={() => setPage((n) => n - 1)}>上一页</button>
        <span>第 {page + 1} 页</span><button type="button" disabled={(result.data?.length ?? 0) <= 50 || result.busy} onClick={() => setPage((n) => n + 1)}>下一页</button>
      </footer>
    </div> : null}
  </>;
}

type StatsRow = { instrumentKey: string; name: string; wins: number; closed: number; open: number; returnPercent: number; latest?: SignalEvent };
function Stats({ monitor, active, onOpen }: Pick<Props, "monitor" | "onOpen"> & { active: boolean }) {
  const [preset, setPreset] = useState(0);
  const [custom, setCustom] = useState({ start: todayCst(), end: todayCst() });
  const [today, setToday] = useState(todayCst);
  useEffect(() => {
    if (!active) return;
    setToday(todayCst());
    const timer = window.setInterval(() => setToday(todayCst()), 10_000);
    return () => window.clearInterval(timer);
  }, [active]);
  const start = preset < 0 ? custom.start : new Date((dayEpoch(today) + 8 * 3600 - Math.max(0, preset - 1) * 86400) * 1000).toISOString().slice(0, 10);
  const end = preset < 0 ? custom.end : today;
  const valid = start !== "" && end !== "" && start <= end;
  const result = useQuery(`${start}|${end}|${monitor.version}`, () => invoke<{ total: StatsRow; rows: StatsRow[] }>("signal_stats", { start, end }), active && valid);
  const stats = result.data;
  return <>
    <div className="signal-card signal-config-row">
      {[[0, "今日"], [5, "近5日"], [10, "近10日"], [20, "近20日"], [-1, "自定义"]].map(([count, label]) =>
        <button key={count} type="button" aria-pressed={preset === count} onClick={() => setPreset(Number(count))}>{label}</button>
      )}
      <label>起始 <input type="date" value={start} readOnly={preset >= 0} onChange={(e) => setCustom({ ...custom, start: e.target.value })} /></label>
      <label>结束 <input type="date" value={end} readOnly={preset >= 0} onChange={(e) => setCustom({ ...custom, end: e.target.value })} /></label>
    </div>
    <p className="signal-note">买点收盘开仓、卖点收盘按同标的同周期先进先出平仓，累计收益为各笔收益率之和。手续费、滑点及 TEMA 信号不计入。平仓最多回看区间前 120 天。</p>
    {result.error || !valid ? <p role="alert">{result.error || "请选择有效日期。"}</p> : null}
    {result.busy ? <p role="status">正在计算信号收益…</p> : null}
    {valid && stats ? <>
      <div className="auction-kpis signal-stats-kpis">
        <div><span>累计信号收益</span><strong>{formatSignedPercent(stats.total.returnPercent, 2)}</strong></div>
        <div><span>配对胜率</span><strong>{stats.total.closed ? `${(100 * stats.total.wins / stats.total.closed).toFixed(1)}% · ${stats.total.wins}/${stats.total.closed}` : "—"}</strong></div>
        <div><span>已平仓</span><strong>{stats.total.closed} 笔</strong></div><div><span>持仓中</span><strong>{stats.total.open} 笔</strong></div>
      </div>
      <table className="phase4c-table"><thead><tr><th>标的</th><th>累计收益</th><th>胜 / 平仓</th><th>持仓中</th><th>定位</th></tr></thead>
        <tbody>{stats.rows.map((row) => <tr key={row.instrumentKey}><td>{row.name}</td><td>{formatSignedPercent(row.returnPercent, 2)}</td><td>{row.wins} / {row.closed}</td><td>{row.open}</td>
          <td><button type="button" className="signal-link" onClick={() => onOpen(row.instrumentKey, row.latest?.period ?? "101", row.latest)}>看 K 线 ↗</button></td></tr>)}</tbody></table>
      {!stats.rows.length ? <p className="signal-empty">该区间暂无收益记录</p> : null}
    </> : null}
  </>;
}

function Channels({ monitor, settings }: { monitor: Monitor; settings: SignalSettings }) {
  const [draft, setDraft] = useState<SignalChannels>(settings.channels);
  const [testBusy, setTestBusy] = useState(false);
  const [feedback, setFeedback] = useState<{ text: string; error: boolean }>();
  const patch = (value: Partial<SignalChannels>) => setDraft({ ...draft, ...value });
  async function test(channel: "local" | "feishu" | "dingtalk") {
    setTestBusy(true); setFeedback(undefined);
    try { await invoke("signal_test_channel", { channel, settings: draft }); setFeedback({ text: "测试通知已发送。", error: false }); }
    catch (reason: unknown) { setFeedback({ text: String(reason), error: true }); }
    finally { setTestBusy(false); }
  }
  return <div className="signal-channel-grid">
    <section className="signal-card"><header><strong>本地通知</strong></header>
      <label><input type="checkbox" checked={draft.local} onChange={(e) => patch({ local: e.target.checked })} /> 系统通知与应用内合并提醒</label>
      <button type="button" disabled={testBusy} onClick={() => void test("local")}>测试通知</button>
    </section>
    <section className="signal-card"><header><strong>飞书</strong></header>
      <label>Webhook <input type="password" autoComplete="off" value={draft.feishu} onChange={(e) => patch({ feishu: e.target.value })} /></label>
      <label>签名密钥 <input type="password" autoComplete="off" value={draft.feishuSecret} onChange={(e) => patch({ feishuSecret: e.target.value })} /></label>
      <button type="button" disabled={testBusy || !draft.feishu.trim()} onClick={() => void test("feishu")}>使用当前输入立即测试</button>
    </section>
    <section className="signal-card"><header><strong>钉钉</strong></header>
      <label>Webhook <input type="password" autoComplete="off" value={draft.dingtalk} onChange={(e) => patch({ dingtalk: e.target.value })} /></label>
      <button type="button" disabled={testBusy || !draft.dingtalk.trim()} onClick={() => void test("dingtalk")}>使用当前输入立即测试</button>
    </section>
    <section className="signal-card"><header><strong>托盘与群通知</strong></header>
      <p>隐藏至托盘后继续扫描。点击最近信号或系统通知可回到目标 K 线。</p>
      <label><input type="checkbox" checked={draft.mentionAll} onChange={(e) => patch({ mentionAll: e.target.checked })} /> @所有人</label>
      <p className="signal-note">机器人缺少 @所有人 权限时，去掉提及并重试一次。</p>
    </section>
    <footer><button type="button" disabled={monitor.busy} onClick={() => {
      void monitor.saveSettings({ ...settings, channels: draft }).then((saved) => {
        if (saved) setFeedback({ text: "通知配置已保存。", error: false });
      });
    }}>保存通知设置</button> {feedback ? <span role={feedback.error ? "alert" : "status"}>{feedback.text}</span> : null}</footer>
  </div>;
}

export function SignalMonitorDrawer({ monitor, tab, onTab, onClose, onOpen, onOpenScan }: Props) {
  const close = useEffectEvent(onClose);
  useEffect(() => {
    if (!monitor.open) return;
    const handler = (event: KeyboardEvent) => { if (event.key === "Escape") close(); };
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, [monitor.open]);
  return <div className="signal-scrim" hidden={!monitor.open} onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}>
    <aside className="signal-drawer" role="dialog" aria-modal="true" aria-labelledby="signal-drawer-title">
      <header><div><h2 id="signal-drawer-title">信号监控</h2><small>独立监控池 · {monitor.pool.length} 只标的</small></div>
        <div className="signal-drawer-actions"><button type="button" onClick={onOpenScan}>全市场扫描与回测 ↗</button>
          <button type="button" aria-label="关闭信号监控" onClick={onClose}>×</button></div></header>
      <div className="signal-tabs" role="tablist" aria-label="信号监控页签">{tabs.map(([key, label]) =>
        <button type="button" key={key} role="tab" aria-selected={tab === key} onClick={() => onTab(key)}>{label}</button>
      )}</div>
      <div className="signal-drawer-content" role="tabpanel">
        {monitor.error ? <p className="signal-warning" role="alert">{monitor.error}</p> : null}
        {monitor.open && tab === "pool" ? <Pool monitor={monitor} onOpen={onOpen} /> : null}
        <div hidden={tab !== "feed"}><Feed monitor={monitor} active={monitor.open && tab === "feed"} onOpen={onOpen} /></div>
        <div hidden={tab !== "stats"}><Stats monitor={monitor} active={monitor.open && tab === "stats"} onOpen={onOpen} /></div>
        {tab === "channels" && monitor.settings ? <Channels monitor={monitor} settings={monitor.settings} /> : null}
      </div>
    </aside>
  </div>;
}
