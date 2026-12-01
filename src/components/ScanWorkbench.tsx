
import { invoke } from "@tauri-apps/api/core";
import { useEffect, useMemo, useState } from "react";
import { formatCst, resonanceScore } from "../chartStudies.ts";
import { formatPeriodLabel } from "../kline.ts";
import {
  defaultRequest, progressPercent, resultParameters, resultStatus, rowStock, scanTabs, stockKey, trends, useScanJobs,
  type JobKind, type Progress, type ScanActions, type ScanKind, type ScanRequest, type ScanTab, type Snapshot, type StockRow,
} from "../scan.ts";
import type { PeriodCode } from "../types.ts";
import { Backtest } from "./scan/Backtest.tsx";
import { MassResults, SignalResults } from "./scan/Results.tsx";
import { Screener } from "./scan/Screener.tsx";
import { Chips, ProgressBar } from "./scan/controls.tsx";
import "./ScanWorkbench.css";

const markets = [["SH", "沪市 SH"], ["SZ", "深市 SZ"], ["BJ", "北交所 BJ"]] as const;
const boards = [["main", "主板"], ["gem", "创业板"], ["star", "科创板"], ["bj", "北交所"]] as const;
const periods: PeriodCode[] = ["101", "60", "30", "15", "5", "1", "102"];
const signalLimits: Partial<Record<PeriodCode, number>> = { "1": 1000, "5": 600, "15": 500, "30": 500, "60": 500 };
const signalDays = [1, 2, 3, 5, 10, 20];
const availableSignalDays = (period: PeriodCode) => signalDays.filter((days) =>
  days * (240 / Number(period)) <= (signalLimits[period] ?? 300));
const trendOptions = Object.entries(trends);
const scanKinds = ["signal", "mass", "backtest"] as const;

const config = {
  signal: { title: "全市场买卖点扫描", button: "扫描" },
  mass: { title: "MASS 反转预警扫描", button: "扫描" },
  backtest: { title: "MASS 规则回测", button: "回测" },
};

function Parameters({ kind, request, job, blocked, pending, stopping, enabled, run, change }: {
  kind: ScanKind; request: ScanRequest; job?: Progress; blocked: boolean; pending: boolean; stopping: boolean; enabled: boolean;
  run: (stop: boolean) => void; change: (request: ScanRequest) => void;
}) {
  const { title, button } = config[kind];
  const unit = request.period === "101" ? "天" : request.period === "102" ? "周" : "根";
  const source = kind === "signal" ? "股票前复权 / ETF 不复权 · 回看 " + (signalLimits[request.period] ?? 300) + " 根 · 最少 300 根"
    : kind === "mass" ? "股票前复权 · 固定 300 根 · 最少 150 根"
      : "日 K · 前复权 · 回看 " + request.lookback + " 根 · 最少 250 根";
  const zoneValues = [[0, 0], [1, 3], [4, 7], [8, 15], [16, 0]];
  const zone = Math.max(0, zoneValues.findIndex(([min, max]) => min === request.minZone && max === request.maxZone));
  const maxTrend = request.trend.length || 5;
  const isStopping = job?.running && stopping;
  const availableDays = availableSignalDays(request.period);
  return <section className="scan-card">
    <header className="scan-card-header">
      <h2>{title}</h2><span className={"scan-source " + (job?.stopped ? "warning" : "tdx")}>通达信标准 GetKLineData · {source}</span>
      <button type="button" className={job?.running ? "scan-stop" : "scan-primary"} disabled={!enabled || pending || Boolean(isStopping) || (!job?.running && blocked)}
        onClick={() => run(Boolean(job?.running))}>{job?.running ? isStopping ? "正在停止…" : "■ 停止" + button : "▶ 开始" + button}</button>
    </header>
    <fieldset className="scan-params" disabled={job?.running || pending || !enabled}>
      <div className="scan-fields">
        <div className="scan-labelled"><span>市场范围</span><Chips label="市场范围" options={markets} value={request.markets} onChange={(v) => change({ ...request, markets: v })} /></div>
        <div className="scan-labelled"><span>板块细分</span><Chips label="板块细分" options={boards} value={request.boards} onChange={(v) => change({ ...request, boards: v })} /></div>
        {kind !== "backtest" ? <label>K 线周期<select value={request.period} onChange={(e) => {
          const period = e.target.value as PeriodCode;
          const days = availableSignalDays(period).filter((value) => value <= request.recentDays);
          change({ ...request, period, recentDays: kind === "signal" ? days[days.length - 1] : request.recentDays });
        }}>
          {periods.map((p) => <option key={p} value={p}>{formatPeriodLabel(p)}</option>)}
        </select></label> : null}
        {kind === "signal" ? <>
          <label>灵敏度<select value={request.sensitivity} onChange={(e) => change({ ...request, sensitivity: Number(e.target.value) as ScanRequest["sensitivity"] })}>
            <option value={4}>灵敏 {resonanceScore(request.period, 4)}</option><option value={6}>标准 {resonanceScore(request.period, 6)}</option><option value={7}>严格 {resonanceScore(request.period, 7)}</option>
          </select></label>
          <label>{request.period === "102" ? "回看周数" : "回看交易日"}<select value={request.recentDays} onChange={(e) => change({ ...request, recentDays: Number(e.target.value) })}>
            {availableDays.map((d) => <option key={d} value={d}>近 {d} {request.period === "102" ? "周" : "个交易日"}</option>)}
          </select></label>
        </> : kind === "mass" ? <>
          <label>趋势门槛<select value={Math.min(request.minTrend, maxTrend)} onChange={(e) => change({ ...request, minTrend: Number(e.target.value) })}>
            {Array.from({ length: maxTrend }, (_, i) => i + 1).map((n) => <option key={n} value={n}>≥{n}{n === maxTrend ? " · 全部满足" : n === 1 ? " · 宽松" : n === 3 ? " · 标准" : ""}</option>)}
          </select></label>
          <label>预警持续（{unit}）<select value={zone} onChange={(e) => {
            const [minZone, maxZone] = zoneValues[Number(e.target.value)];
            change({ ...request, minZone, maxZone });
          }}>
            {["不限", "1–3 · 刚进入", "4–7", "8–15 · 持续预警", "16 以上 · 长期预警"].map((label, i) => <option key={label} value={i}>{label}</option>)}
          </select></label>
        </> : <>
          <label>日 K 回看根数<select value={request.lookback} onChange={(e) => change({ ...request, lookback: Number(e.target.value) })}>
            <option value={300}>300 根 · 约 1.2 年</option><option value={500}>500 根 · 约 2 年</option><option value={800}>800 根 · 约 3.2 年</option>
          </select></label>
          <label>抽样只数<select value={request.sample} onChange={(e) => change({ ...request, sample: Number(e.target.value) })}>
            <option value={500}>500 只（快）</option><option value={1000}>1,000 只</option><option value={2000}>2,000 只</option><option value={0}>全部股票</option>
          </select></label>
        </>}
      </div>
      {kind === "mass" ? <div className="scan-fields">
        <div className="scan-labelled"><span>自选趋势证据</span><Chips label="自选趋势证据" options={trendOptions} value={request.trend} onChange={(trend) => change({ ...request, trend })} /></div>
        <span>全不选时使用全部 5 路</span>
      </div> : null}
    </fieldset>
    {kind === "mass" ? <p className="scan-rule">MI 提示波动扩张与反转风险，上升趋势中的预警可用于关注止盈或减仓时机。</p> : null}
    {kind === "backtest" ? <p className="scan-rule">Point-in-Time · 以任务启动时已收盘的日 K 回测。凸起首日收盘入场，P90 只用截至当日的样本。9 种策略按收盘价成交，不计滑点税费。事件策略最迟第 40 根强平，未平仓以末根收盘标记。</p> : null}
    {job ? <ProgressBar job={job} stop={() => run(true)} stopping={stopping} /> : null}
  </section>;
}

type Props = ScanActions & {
  visible: boolean;
  enabled: boolean;
  navigationError: string;
  onNavigationChange: () => void;
  onProgress: (percent: number | null) => void;
};

export default function ScanWorkbench({ visible, enabled, navigationError, onNavigationChange, onProgress, ...actions }: Props) {
  const [tab, setTab] = useState<ScanTab>("screen");
  const [visited, setVisited] = useState<ScanTab[]>(["screen"]);
  const [requests, setRequests] = useState<Record<ScanKind, ScanRequest>>({ signal: defaultRequest, mass: defaultRequest, backtest: defaultRequest });
  const [snapshot, setSnapshot] = useState<Snapshot>();
  const [mappingRows, setMappingRows] = useState<StockRow[]>([]);
  const [mappingError, setMappingError] = useState("");
  const [mappingRetry, setMappingRetry] = useState(0);
  const [commandError, setCommandError] = useState("");
  const [pending, setPending] = useState<JobKind>();
  const [stopping, setStopping] = useState<JobKind>();
  const { jobs, results, error, run } = useScanJobs(tab, visible, enabled);
  const marketJob = jobs.find((j) => j.running && j.kind !== "sync");
  const syncJob = jobs.find((j) => j.kind === "sync");
  const syncVersion = syncJob?.finishedAt;
  const activeJob = marketJob ?? (syncJob?.running ? syncJob : undefined);
  const percent = activeJob ? progressPercent(activeJob) : null;

  useEffect(() => { onProgress(percent); }, [onProgress, percent]);
  useEffect(() => {
    if (!stopping || jobs.some((j) => j.kind === stopping && j.running)) return;
    setStopping(undefined);
  }, [stopping, jobs]);
  useEffect(() => {
    if (!enabled) return;
    let current = true;
    void Promise.all([invoke<Snapshot>("scan_snapshot"), invoke<StockRow[]>("scan_mappings")]).then(([health, rows]) => {
      if (current) { setSnapshot(health); setMappingRows(rows); setMappingError(""); }
    }).catch((reason: unknown) => { if (current) setMappingError(String(reason)); });
    return () => { current = false; };
  }, [enabled, syncVersion, mappingRetry]);

  const mappings = useMemo(() => ({
    byKey: new Map(mappingRows.map((row) => [stockKey(rowStock(row)), row])),
    industries: snapshot?.industries ?? [], concepts: snapshot?.concepts ?? [],
  }), [mappingRows, snapshot]);

  const signal = results.signal?.rows;
  const mass = results.mass?.rows;
  const backtest = results.backtest;
  const signalRows = useMemo(() => signal?.flatMap((row) => row.kind === "signal" ? [row.data] : []) ?? [], [signal]);
  const massRows = useMemo(() => mass?.flatMap((row) => row.kind === "mass" ? [row.data] : []) ?? [], [mass]);
  const entries = useMemo(() => backtest?.rows.flatMap((row) => row.kind === "backtest" ? [row.data] : []) ?? [], [backtest?.rows]);

  async function task(kind: JobKind, stop: boolean) {
    setPending(kind); setCommandError("");
    if (stop) setStopping(kind);
    try { await run(kind, kind === "sync" ? undefined : requests[kind], stop); }
    catch (reason) { setCommandError(String(reason)); setStopping(undefined); }
    finally { setPending(undefined); }
  }

  function select(next: ScanTab) {
    if (next === tab) return;
    onNavigationChange();
    setTab(next);
    setCommandError("");
    setVisited((previous) => previous.includes(next) ? previous : [...previous, next]);
  }

  return <main className="scan-workbench" hidden={!visible}>
    <div className="scan-tabs" role="tablist" aria-label="扫描与回测页签">
      {scanTabs.map(([key, name]) => {
        const job = jobs.find((j) => j.kind === (key === "screen" ? "sync" : key) && j.running);
        return <button type="button" role="tab" key={key} aria-selected={tab === key} onClick={() => select(key)}>
          {name}{job ? <span className="scan-job-indicator">{progressPercent(job)}%</span> : null}
        </button>;
      })}
    </div>
    <div className="scan-content">
      {navigationError || commandError || error ? <p className="scan-warning" role="alert">{navigationError || commandError || error}</p> : null}
      {mappingError ? <div className="scan-warning" role="alert">{mappingError}<button type="button" onClick={() => setMappingRetry((n) => n + 1)}>重试</button></div> : null}
      <div role="tabpanel" aria-label="行情条件筛选" hidden={tab !== "screen"}>
        <Screener active={visible && tab === "screen"} enabled={enabled} actions={actions} onNavigationChange={onNavigationChange} snapshot={snapshot} job={syncJob}
          sync={(stop) => void task("sync", stop)} syncBusy={pending === "sync"} stopping={stopping === "sync"} />
      </div>
      {scanKinds.filter((kind) => visited.includes(kind)).map((kind) => {
        const job = jobs.find((value) => value.kind === kind);
        const result = results[kind];
        const resultJob = result?.resultProgress ?? (job?.id === result?.resultId ? job : undefined);
        const previous = resultJob && resultJob.id !== job?.id;
        const running = Boolean(job?.running);
        const started = Boolean(job);
        return <div key={kind} role="tabpanel" aria-label={config[kind].title} hidden={tab !== kind}>
          <Parameters kind={kind} request={requests[kind]} change={(v) => setRequests({ ...requests, [kind]: v })}
            job={job} blocked={Boolean(marketJob)} pending={pending === kind} stopping={stopping === kind} enabled={enabled} run={(stop) => void task(kind, stop)} />
          {resultJob ? <p className={previous ? "scan-warning" : "scan-feedback"}>
            {previous ? "上次任务" : "结果任务"} #{resultJob.id} · {formatCst(resultJob.startedAt / 1000)} · {resultStatus(resultJob)} · {resultParameters(resultJob)}
          </p> : null}
          {kind === "backtest" ? <Backtest rows={entries} statistics={backtest?.statistics}
            progress={resultJob} previous={Boolean(previous)} running={running} actions={actions} /> : <section className="scan-card">
            {kind === "signal" ? <SignalResults rows={signalRows} progress={resultJob} actions={actions} mappings={mappings} running={running} started={started} />
              : <MassResults rows={massRows} progress={resultJob} actions={actions} mappings={mappings} running={running} started={started} />}
          </section>}
        </div>;
      })}
    </div>
  </main>;
}
