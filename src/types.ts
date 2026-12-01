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
  tradingDate?: string | null;
  exchangeTime?: string | null;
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

export type ChartViewMode = "kline" | "timeshare" | "auction";

export type TimeshareMode = "today" | "history" | "multi3" | "multi5";

export type TimesharePoint = {
  date: string;
  time: string;
  price: number;
  avg: number;
  volume: number;
  amount: number;
  change: number | null;
  changePercent: number | null;
};

export type TimeshareDay = {
  date: string;
  preClose: number;
  points: TimesharePoint[];
};

export type TimeshareSummary = {
  preClose: number;
  open: number | null;
  high: number | null;
  low: number | null;
  close: number | null;
  totalVolume: number;
  totalAmount: number;
  avgPrice: number | null;
  change: number | null;
  changePercent: number | null;
};

export type TimeshareBundle = {
  code: string;
  instrumentKey: string;
  name: string;
  market: string;
  kind: string;
  mode: "today" | "history" | "multi" | string;
  requestedDate: string | null;
  requestedDays: number;
  tradeDates: string[];
  isMultiDay: boolean;
  source: string;
  sourceLabel: string;
  host: string | null;
  timezone: string;
  currency: string;
  volumeUnit: string;
  priceDecimals: number;
  sessionSlots: number;
  lunchBreakLabel: string | null;
  preClose: number;
  summary: TimeshareSummary;
  days: TimeshareDay[];
  points: TimesharePoint[];
};

export type TickTierFilter = 0 | 1 | 2 | 3 | 4;

export type TickRow = {
  seq: number;
  date: string;
  time: string;
  price: number;
  volume: number;
  amount: number;
  tradeNum: number;
  side: number;
  sideLabel: string;
  tier: number;
};

export type TickBucketStat = {
  tier: number;
  key: "super" | "large" | "medium" | "small" | string;
  label: string;
  minAmount: number;
  maxAmount: number | null;
  buyCount: number;
  sellCount: number;
  neutralCount: number;
  buyAmount: number;
  sellAmount: number;
  neutralAmount: number;
  totalAmount: number;
  netInflow: number;
  buyPercent: number;
  sellPercent: number;
  neutralPercent: number;
};

export type NetInflowPoint = {
  date: string;
  time: string;
  superNet: number;
  largeNet: number;
  mediumNet: number;
  smallNet: number;
  mainNet: number;
  totalNet: number;
};

export type TickCacheMeta = {
  hit: boolean;
  skipped: boolean;
  fetchedAt: number;
  ttlSeconds: number;
  expiresInSeconds: number;
  rowCount: number;
  source: string;
};

export type TickBundle = {
  code: string;
  instrumentKey: string;
  name: string;
  market: string;
  kind: string;
  supported: boolean;
  unsupportedReason: string | null;
  tradeDates: string[];
  isMultiDay: boolean;
  source: string;
  sourceLabel: string;
  host: string | null;
  currency: string;
  volumeUnit: string;
  priceDecimals: number;
  truncated: boolean;
  coverageWarning: string | null;
  totalTicks: number;
  totalAmount: number;
  totalNetInflow: number;
  mainNetInflow: number;
  bucketStats: TickBucketStat[];
  netInflowSeries: NetInflowPoint[];
  cacheMeta: TickCacheMeta;
  ticks: TickRow[];
};
