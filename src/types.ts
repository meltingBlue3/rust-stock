export type Instrument = {
  market: string;
  kind: string;
  symbol: string;
  name: string;
};

export type Workspace = {
  instrument: Instrument;
  watchlist: Instrument[];
};

export type BookLevel = {
  price: number | null;
  lots: number | null;
};

export type Quote = {
  code: string;
  name: string;
  source: string;
  tradingDate: string;
  time: string;
  price: number;
  previousClose: number | null;
  open: number | null;
  high: number | null;
  low: number | null;
  change: number | null;
  changePercent: number | null;
  volumeRatio: number | null;
  bids: BookLevel[];
  asks: BookLevel[];
};

export type Adjust = "qfq" | "hfq" | "none";

export type DailyBar = {
  tradingDate: string;
  open: number;
  high: number;
  low: number;
  close: number;
  volume: number;
  amount: number;
  turnoverRate: number | null;
  changeValue: number | null;
  changePercent: number | null;
  amplitude: number | null;
  volumeRatio: number | null;
};

export type DailyKLinePage = {
  code: string;
  name: string;
  source: string;
  sourceLabel: string;
  host: string | null;
  period: string;
  requestedAdjust: Adjust;
  actualAdjust: Adjust;
  latestTradingDate: string | null;
  oldestTradingDate: string | null;
  nextBeforeDate: string | null;
  hasMore: boolean;
  bars: DailyBar[];
};
