export type Instrument = {
  market: string;
  kind: string;
  symbol: string;
  name: string;
  cnspell?: string;
  industry?: string;
  currency?: string;
  priceDecimals?: number;
  volumeUnit?: string;
  timezone?: string;
};

export type AlertRuleType =
  | "price_above"
  | "price_below"
  | "change_pct_up"
  | "change_pct_down";

export type PriceAlert = {
  id: number;
  market: string;
  kind: string;
  symbol: string;
  tsCode: string;
  name: string;
  ruleType: AlertRuleType;
  threshold: number;
  cooldownSeconds: number;
  oncePerDay: boolean;
  enabled: boolean;
  lastTriggeredAt: number | null;
  lastTriggeredDate: string | null;
  createdAt: string;
};

export type AlertEvent = {
  id: number;
  alertId: number;
  market: string;
  kind: string;
  symbol: string;
  tsCode: string;
  name: string;
  ruleType: AlertRuleType;
  threshold: number;
  triggerPrice: number;
  changePercent: number | null;
  quoteTime: string;
  source: string;
  triggeredAt: number;
  triggeredAtText: string;
  acknowledgedAt: string | null;
};

export type MarketSessionInfo = {
  market: "CN" | "HK" | "US";
  phase: "pre" | "open" | "lunch" | "post" | "closed";
  label: string;
  timezoneAbbr: string;
  isTrading: boolean;
  exchangeDate: string;
  localTime: string;
};

export type AllMarketSessions = {
  cn: MarketSessionInfo;
  hk: MarketSessionInfo;
  us: MarketSessionInfo;
};

export type Workspace = {
  instrument: Instrument;
  watchlist: Instrument[];
  alerts: PriceAlert[];
  recentEvents: AlertEvent[];
  allowAfterHoursAlerts: boolean;
};

export type BookLevel = {
  price: number | null;
  lots: number | null;
};

export type ExtendedQuote = {
  session: "pre" | "post" | "extended";
  label: string;
  price: number;
  change: number | null;
  changePercent: number | null;
  time: string;
};

export type Quote = {
  code: string;
  tsCode: string;
  market: string;
  kind: string;
  symbol: string;
  name: string;
  source: string;
  tradingDate: string | null;
  time: string | null;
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
  currency?: string;
  priceDecimals?: number;
  volumeUnit?: string;
  timezone?: string;
  hasOrderbook?: boolean;
  extendedQuote?: ExtendedQuote | null;
};

export type QuotesUpdatedPayload = {
  quotes: Quote[];
  requestedKeys: string[];
  missingKeys?: string[];
  partialError?: string | null;
  fetchedAt: string;
  startedAt: number;
  tradingSession: boolean;
};

export type QuotesRefreshErrorPayload = {
  error: string;
  requestedKeys: string[];
  startedAt: number;
};

export type FocusAlertPayload = {
  tsCode: string;
  instrumentKey?: string | null;
  eventId: number | null;
};

export type Adjust = "qfq" | "hfq" | "none";

export type PeriodCode =
  | "1"
  | "5"
  | "10"
  | "15"
  | "30"
  | "60"
  | "120"
  | "101"
  | "102"
  | "103"
  | "104"
  | "105"
  | "106";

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
  instrumentKey?: string;
  name: string;
  source: string;
  sourceLabel: string;
  host: string | null;
  period: string;
  barTimeFormat?: "date" | "datetime";
  volumeUnit?: string;
  priceDecimals?: number;
  timezone?: string;
  synthetic?: boolean;
  requestedAdjust: Adjust;
  actualAdjust: Adjust;
  latestTradingDate: string | null;
  oldestTradingDate: string | null;
  nextBeforeDate: string | null;
  nextBeforeCursor?: string | null;
  hasMore: boolean;
  bars: DailyBar[];
};

export type KLinePage = DailyKLinePage;
