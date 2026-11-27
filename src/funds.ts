import type { DailyKLinePage } from "./types.ts";

export type Fund = {
  code: string;
  name: string;
  fundType: string;
  isOnExchange: boolean;
};

export type FundNav = {
  date: string;
  unitNav: number;
  accumulatedNav: number | null;
  dailyGrowth: number | null;
};

type Valuation = {
  value: number;
  changePercent: number | null;
  asOf: string;
  source: string;
};

export type FundSnapshot = {
  code: string;
  officialNav: FundNav | null;
  officialSource: string | null;
  officialError: string | null;
  estimatedNav: Valuation | null;
  exchangeQuote: Valuation | null;
  exchangeError: string | null;
};

export type FundPeriod = "101" | "102" | "103";

export type FundSeries = {
  code: string;
  period: FundPeriod;
  source: string;
  sourceLabel: string;
  synthetic: boolean;
  exchange: DailyKLinePage | null;
  nav: {
    date: string;
    open: number;
    high: number;
    low: number;
    close: number;
    accumulatedNav: number | null;
  }[];
};

export type FundHistoryPage = {
  rows: FundNav[];
  nextBefore: string | null;
  sourceLabel: string;
};

export type FundRankingItem = Fund & {
  navDate: string | null;
  unitNav: number | null;
  dailyGrowth: number | null;
  weeklyGrowth: number | null;
  threeMonthGrowth: number | null;
  yearGrowth: number | null;
  ytdGrowth: number | null;
};

export type FundRankingPage = {
  items: FundRankingItem[];
  pageIndex: number;
  totalPages: number;
  totalCount: number;
  source: string;
};
