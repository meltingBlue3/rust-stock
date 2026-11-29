import type { Instrument } from "./types.ts";

export type BoardTab = "snapshot" | "industry" | "concept" | "stock";
export type BoardType = "industry" | "concept";
export type RefreshMode = "read" | "initial" | "manual";

export type BoardView<T> = {
  status: "live" | "history" | "closed" | "preopen" | "afterClose" | "unknown";
  data: T;
  dates: string[];
  isTradingDay: boolean | null;
  error: string | null;
};

type MarketCounts = { upNum: number; downNum: number; flatNum: number };

export type MarketSnapshot = {
  tradeDate: string | null;
  snapMinute: string;
  fetchedAt: number;
  source: string;
  riseNum: number;
  fallNum: number;
  flatNum: number;
  suspendNum: number;
  limitUp: number;
  limitDown: number;
  upRatio: number;
  upDownRatio: number;
  limitRatio: number;
  sentimentDesc: string;
  averageRise: number;
  shCounts: MarketCounts | null;
  szCounts: MarketCounts | null;
  distribution: number[];
  indices: { code: string; name: string; price: number; changePercent: number; change: number }[];
};

export type SectorFlow = { bkCode: string; bkName: string; netInflowYuan: number };
export type SectorRank = {
  tradeDate: string;
  snapMinute: string;
  fetchedAt: number;
  rows: SectorFlow[];
};
export type SectorPoint = { snapMinute: string; bkCode: string; netInflowYuan: number };

export type Constituent = {
  instrument: Instrument;
  price: number | null;
  changePercent: number | null;
  change: number | null;
  volume: number | null;
  amount: number | null;
  turnover: number | null;
  volumeRatio: number | null;
  marketCap: number | null;
  floatCap: number | null;
  pe: number | null;
  netInflowYuan: number | null;
  netInflowPercent: number | null;
};
export type Constituents = { source: "push2" | "push2delay" | "mixed"; fetchedAt: number; rows: Constituent[] };

export const STOCK_SORTS = [
  { id: "netamount", field: "totalNet", label: "总净流入", unit: "万元" },
  { id: "outamount", field: "totalOut", label: "总流出", unit: "万元" },
  { id: "ratioamount", field: "totalRatio", label: "总净占比", unit: "%" },
  { id: "r0_net", field: "mainNet", label: "主力净流入", unit: "万元" },
  { id: "r0_out", field: "mainOut", label: "主力流出", unit: "万元" },
  { id: "r0_ratio", field: "mainRatio", label: "主力净占比", unit: "%" },
  { id: "r3_net", field: "retailNet", label: "散户净流入", unit: "万元" },
  { id: "r3_out", field: "retailOut", label: "散户流出", unit: "万元" },
  { id: "r3_ratio", field: "retailRatio", label: "散户净占比", unit: "%" },
] as const;

export type StockSort = typeof STOCK_SORTS[number]["id"];
export type StockRankRow = {
  instrument: Instrument;
  price: number | null;
  changePercent: number | null;
  turnoverPercent: number | null;
} & Record<typeof STOCK_SORTS[number]["field"], number | null>;
export type StockRank = { fetchedAt: number; rows: StockRankRow[] };
export type StockTrendPoint = { date: string; totalNet: number | null; mainNet: number | null };

export type OpenInstrument = (instrument: Instrument, context: string) => void;

const marketDate = new Intl.DateTimeFormat("sv-SE", { timeZone: "Asia/Shanghai", dateStyle: "short" });
const marketTime = new Intl.DateTimeFormat("en-GB", { timeZone: "Asia/Shanghai", timeStyle: "medium" });
const amountFormat = new Intl.NumberFormat("zh-CN", { minimumFractionDigits: 2, maximumFractionDigits: 2 });
const countFormat = new Intl.NumberFormat("zh-CN");

export function todayShanghai() {
  return marketDate.format(new Date());
}

export function fetchedTime(timestamp: number) {
  return marketTime.format(timestamp * 1_000);
}

export function count(value: number) {
  return countFormat.format(value);
}

export function decimal(value: number | null, unit = "") {
  return value === null ? "—" : amountFormat.format(value) + unit;
}

export function signed(value: number | null, unit = "") {
  return (value !== null && value > 0 ? "+" : "") + decimal(value, unit);
}

export function direction(value: number | null) {
  return value === null || value === 0 ? "" : value > 0 ? "mb-up" : "mb-down";
}

export function yuanToYi(yuan: number | null) {
  return yuan === null ? null : yuan / 100_000_000;
}
