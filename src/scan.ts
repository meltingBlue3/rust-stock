
import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import type { ChartSignal } from "./chartStudies.ts";
import type { PeriodCode } from "./types.ts";

export type ScanKind = "signal" | "mass" | "backtest";
export type JobKind = ScanKind | "sync";
export type ScanTab = ScanKind | "screen";
export type Stock = { market: string; code: string; name: string };
export type ChartTarget = { period: PeriodCode; time: string; signal?: ChartSignal; massEnd?: string };
export type ScanActions = {
  open: (stock: Stock, context: string, target?: ChartTarget) => void;
  follow: (stock: Stock) => Promise<void>;
  monitor: (stock: Stock, period: PeriodCode) => Promise<void>;
  followed: ReadonlySet<string>;
  monitored: ReadonlySet<string>;
};
export const stockKey = (stock: Stock) => stock.market + ":stock:" + stock.code;
export const scanTabs: [ScanTab, string][] = [
  ["screen", "行情条件筛选"], ["signal", "全市场买卖点扫描"], ["mass", "MASS 反转预警扫描"], ["backtest", "MASS 规则回测"],
];

export type StockRow = Omit<Stock, "market"> & {
  exchange: string; market: string; industry: string; concepts: string[]; tradeDate: string | null;
  price: number | null; change: number | null; volumeRatio: number | null; high: number | null; low: number | null;
  previousClose: number | null; volume: number | null; amount: number | null; turnover: number | null;
};
export const rowStock = (row: StockRow): Stock => ({ market: row.exchange, code: row.code, name: row.name });
export type ScreenQuery = {
  page: number; keyword: string; patterns?: string[]; popularity?: number; concern?: number; rising?: number; falling?: number;
  market?: string; industry?: string; concept?: string; minPrice?: number; maxPrice?: number; minChange?: number; maxChange?: number;
};
export type ScreenPage = { rows: StockRow[]; total: number; hasNext: boolean };
export type Snapshot = { total: number; tradeDate: string | null; syncedAt: number | null; complete: boolean; industries: string[]; concepts: string[] };

export type ScanRequest = {
  markets: string[]; boards: string[]; period: PeriodCode; sensitivity: number; recentDays: number;
  trend: string[]; minTrend: number; minZone: number; maxZone: number; lookback: number; sample: number;
};
export const defaultRequest: ScanRequest = {
  markets: [], boards: [], period: "101", sensitivity: 6, recentDays: 3, trend: [], minTrend: 3, minZone: 0, maxZone: 0, lookback: 500, sample: 500,
};
export type Progress = {
  kind: JobKind; id: number; running: boolean; stopped: boolean; total: number; scanned: number; valid: number; skippedErrors: number;
  hits: number; buys: number; sells: number; current: string; startedAt: number; finishedAt: number | null; error: string | null;
};
export const progressPercent = (job: Progress) => job.total ? Math.floor(Math.min(1, job.scanned / job.total) * 100) : 0;

export const trends = {
  ma_align: "多头排列", ma20_up: "MA20上行", supertrend: "Supertrend翻多", adx: "ADX强多头", donchian: "通道上半区",
};
export type Evidence = { key: keyof typeof trends; hit: boolean };
export type SignalHit = {
  stock: Stock; period: PeriodCode; signal: ChartSignal; lag: number; bars: number;
  latestClose: number; latestChange: number | null; relativeChange: number | null;
};
export type MassHit = {
  stock: Stock; period: PeriodCode; day: string; zoneStart: string; zoneBars: number; mi: number; enter: number; exit: number;
  adaptive: boolean; trendScore: number; evidence: Evidence[]; close: number; change: number | null; ma20: number; ma60: number; bars: number;
};
export const strategies = {
  hold3: "固定持有3日", hold5: "固定持有5日", hold10: "固定持有10日", hold20: "固定持有20日",
  massExit: "MI跌破离开线", ma10Break: "跌破MA10", ma20Break: "跌破MA20", tp10sl8: "止盈10%/止损8%", combo: "MI离开线或破MA20",
};
export type Strategy = keyof typeof strategies;
export const buckets = { all: "全部", gte3: "趋势≥3", gte4: "趋势≥4", eq5: "趋势=5", lte2: "趋势≤2" };
export type Bucket = keyof typeof buckets;
export const strategyKeys = Object.keys(strategies) as Strategy[];
export const bucketKeys = Object.keys(buckets) as Bucket[];

export type Fill = {
  strategy: Strategy; sellDate: string | null; sellPrice: number | null; markDate: string | null; markPrice: number | null;
  hold: number; state: "triggered" | "expired" | "open"; reason: string; returnPct: number | null; estimatedReturnPct: number | null;
};
export type Entry = {
  stock: Stock; signalDate: string; buyPrice: number; trendScore: number; evidence: Evidence[];
  mi: number; enter: number; adaptive: boolean; fills: Fill[];
};
export type Row = { kind: "signal"; data: SignalHit } | { kind: "mass"; data: MassHit } | { kind: "backtest"; data: Entry };
export type Stat = {
  strategy: Strategy; bucket: Bucket; trades: number; wins: number; winRate: number | null; avgRet: number | null; medRet: number | null;
  avgWin: number | null; avgLoss: number | null; profitFactor: number | null; maxLoss: number | null; avgHold: number | null;
};
export type Statistics = { cells: Stat[]; triggered: number; expired: number; open: number };
type Update = { jobs: Progress[]; resultId: number; resultProgress: Progress | null; revision: number; rows: Row[]; statistics: Statistics | null };
type Result = Omit<Update, "jobs">;
export const entryKey = (row: Entry) => row.signalDate + "|" + row.stock.market + "|" + row.stock.code;

export function useScanJobs(tab: ScanTab, visible: boolean, enabled: boolean) {
  const [jobs, setJobs] = useState<Progress[]>([]);
  const [cache, setCache] = useState<Partial<Record<JobKind, Result>>>({});
  const [error, setError] = useState("");
  const [wake, setWake] = useState(0);
  const cursor = useRef<Partial<Record<JobKind, { resultId: number; after: number }>>>({});
  const kind = visible && tab !== "screen" ? tab : "sync";
  useEffect(() => {
    if (!enabled) return;
    let current = true;
    let timeout: number | undefined;
    async function read() {
      let interval = visible ? 1500 : 2500;
      try {
        const { jobs: latest, ...result } = await invoke<Update>("scan_update", { kind, ...(cursor.current[kind] ?? { resultId: 0, after: 0 }) });
        if (!current) return;
        if (latest.some((j) => j.running)) interval = 300;
        setJobs((previous) => JSON.stringify(previous) === JSON.stringify(latest) ? previous : latest);
        setError("");
        if (kind !== "sync") {
          cursor.current[kind] = { resultId: result.resultId, after: result.revision };
          setCache((previous) => {
            const last = previous[kind];
            if (last?.resultId === result.resultId && last.revision === result.revision &&
              last.resultProgress?.finishedAt === result.resultProgress?.finishedAt) return previous;
            const oldRows = last?.resultId === result.resultId ? last.rows : [];
            let rows = [...oldRows, ...result.rows];
            if (kind === "backtest" && rows.length > 1000) {
              rows = rows.filter((r) => r.kind === "backtest").sort((a, b) =>
                entryKey(b.data).localeCompare(entryKey(a.data), "en")).slice(0, 1000);
            }
            return { ...previous, [kind]: { ...result, rows } };
          });
        }
      } catch (reason) { if (current) setError(String(reason)); }
      if (current) timeout = window.setTimeout(() => void read(), interval);
    }
    void read();
    return () => { current = false; window.clearTimeout(timeout); };
  }, [kind, visible, enabled, wake]);

  return {
    jobs, results: cache, error,
    run: async (kind: JobKind, request = defaultRequest, stop = false) => {
      await invoke(stop ? "scan_stop" : "scan_start", stop ? { kind } : { kind, request });
      setWake((n) => n + 1);
    },
  };
}

export type Sheet = { name: string; headers: string[]; rows: (string | number | boolean | null)[][] };
export const exportSheets = (filename: string, sheets: Sheet[]) => invoke<string | null>("scan_export", { filename, sheets });
export const scanNumber = (n?: number | null, digits = 2) => n == null ? "—" : n.toFixed(digits);
export const scanPercent = (n?: number | null) => n == null ? "—" : (n > 0 ? "+" : "") + n.toFixed(2) + "%";
export const scanTone = (n?: number | null) => n == null || n === 0 ? "" : n > 0 ? "scan-up" : "scan-down";
export const includesStock = (stock: Stock, text: string) => (stock.code + "." + stock.market + " " + stock.name).toLowerCase().includes(text.trim().toLowerCase());
