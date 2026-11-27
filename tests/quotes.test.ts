import assert from "node:assert/strict";
import test from "node:test";

import { beginStockSwitchKlineRequest, createEmptyKlineState } from "../src/kline.ts";
import {
  QUICK_INDEXES,
  alertPriceDecimals,
  createEmptyQuotesStore,
  formatAlertRuleThreshold,
  formatExtendedHoursSummary,
  formatMoneyPrice,
  instrumentCurrency,
  instrumentDefaultAdjust,
  instrumentDisplayCode,
  instrumentHasOrderbook,
  instrumentHidesAdjust,
  instrumentKey,
  instrumentPriceDecimals,
  isQuoteNotOlder,
  markQuotesRefreshError,
  marketBadgeInfo,
  matchesWatchlistFilter,
  mergeQuoteBatch,
  mergeQuoteSingle,
  selectMarketSessionForInstrument,
} from "../src/quotes.ts";
import type { AllMarketSessions, Instrument, Quote } from "../src/types.ts";

function makeQuote(overrides: Partial<Quote> = {}): Quote {
  return {
    code: "sz002241",
    tsCode: "002241.SZ",
    market: "SZ",
    kind: "stock",
    symbol: "002241",
    name: "歌尔股份",
    source: "腾讯行情",
    tradingDate: "2026-11-27",
    time: "10:15:02",
    price: 21.61,
    previousClose: 21.82,
    open: 21.8,
    high: 21.9,
    low: 21.38,
    change: -0.21,
    changePercent: -0.962,
    volumeRatio: 1.15,
    bids: [{ price: 21.6, lots: 120 }],
    asks: [{ price: 21.61, lots: 95 }],
    currency: "CNY",
    priceDecimals: 2,
    volumeUnit: "手",
    timezone: "Asia/Shanghai",
    hasOrderbook: true,
    extendedQuote: null,
    ...overrides,
  };
}

test("enforces (tradingDate, time) non-regression when merging single and batch quotes", () => {
  let store = createEmptyQuotesStore();
  const q1 = makeQuote({ tradingDate: "2026-11-27", time: "10:15:05", price: 21.75 });
  const q2 = makeQuote({
    code: "sh600519",
    tsCode: "600519.SH",
    market: "SH",
    symbol: "600519",
    name: "贵州茅台",
    tradingDate: "2026-11-27",
    time: "10:15:05",
    price: 1548.6,
  });

  const keys = [instrumentKey(q1), instrumentKey(q2)];
  store = mergeQuoteBatch(store, [q1, q2], "10:15:06", true, keys, 1);
  assert.equal(store.batchSeq, 1);
  assert.equal(store.tradingSession, true);
  assert.equal(store.byKey["SZ:stock:002241"]?.quote.price, 21.75);
  assert.equal(store.byKey["SH:stock:600519"]?.quote.price, 1548.6);

  const olderTick = makeQuote({ tradingDate: "2026-11-27", time: "10:14:58", price: 21.5 });
  const afterOlder = mergeQuoteSingle(store, olderTick, "10:15:07", 2);
  assert.equal(afterOlder.byKey["SZ:stock:002241"]?.quote.price, 21.75);
  assert.equal(afterOlder.byKey["SZ:stock:002241"]?.quote.time, "10:15:05");

  assert.equal(
    isQuoteNotOlder(
      { tradingDate: "2026-11-26", time: "15:00:00" },
      { tradingDate: "2026-11-27", time: "09:25:00" },
    ),
    false,
  );

  const newerTick = makeQuote({ tradingDate: "2026-11-27", time: "10:15:10", price: 22.08 });
  store = mergeQuoteBatch(store, [newerTick], "10:15:11", true, [keys[0]], 3);
  assert.equal(store.byKey["SZ:stock:002241"]?.quote.price, 22.08);
  assert.equal(store.byKey["SH:stock:600519"]?.quote.price, 1548.6);
});

test("preserves last valid quotes on network refresh failure and clears stale mark on recovery", () => {
  let store = createEmptyQuotesStore();
  const valid = makeQuote({ price: 21.92, time: "10:20:00" });
  const key = instrumentKey(valid);
  store = mergeQuoteBatch(store, [valid], "10:20:01", true, [key], 1);

  const failed = markQuotesRefreshError(store, "腾讯行情请求超时", [key], 2);
  assert.equal(failed.byKey[key]?.quote.price, 21.92);
  assert.equal(failed.byKey[key]?.staleError, "腾讯行情请求超时");
  assert.equal(failed.lastRefreshError, "腾讯行情请求超时");

  const recovered = mergeQuoteBatch(
    failed,
    [makeQuote({ price: 22.01, time: "10:20:11" })],
    "10:20:12",
    true,
    [key],
    3,
    null,
  );
  assert.equal(recovered.byKey[key]?.quote.price, 22.01);
  assert.equal(recovered.byKey[key]?.staleError, null);
  assert.equal(recovered.lastRefreshError, null);
});

test("marks omitted instruments stale on partial batch failure while updating returned ones", () => {
  let store = createEmptyQuotesStore();
  const goertek = makeQuote({ price: 22.0, time: "10:15:00" });
  const moutai = makeQuote({
    code: "sh600519",
    tsCode: "600519.SH",
    market: "SH",
    symbol: "600519",
    name: "贵州茅台",
    price: 1471.27,
    time: "10:15:00",
  });
  const k1 = instrumentKey(goertek);
  const k2 = instrumentKey(moutai);

  store = mergeQuoteBatch(store, [goertek, moutai], "10:15:01", true, [k1, k2], 1);
  assert.equal(store.byKey[k1]?.staleError, null);
  assert.equal(store.byKey[k2]?.staleError, null);
  assert.equal(store.lastRefreshError, null);

  const partial = mergeQuoteBatch(
    store,
    [makeQuote({ price: 22.12, time: "10:15:05" })],
    "10:15:06",
    true,
    [k1, k2],
    2,
    "本轮批量刷新有 1 只标的未返回报价。",
  );
  assert.equal(partial.byKey[k1]?.quote.price, 22.12);
  assert.equal(partial.byKey[k1]?.staleError, null);
  assert.equal(partial.byKey[k2]?.quote.price, 1471.27);
  assert.equal(
    partial.byKey[k2]?.staleError,
    "本轮批量刷新有 1 只标的未返回报价。",
  );
  assert.equal(
    partial.lastRefreshError,
    "本轮批量刷新有 1 只标的未返回报价。",
  );
});

test("batch failure stays scoped and only a current, non-regressing quote clears staleness", () => {
  const watched = makeQuote({ time: "10:20:05" });
  const active = makeQuote({
    code: "sh600519",
    tsCode: "600519.SH",
    market: "SH",
    symbol: "600519",
    name: "贵州茅台",
  });
  const watchedKey = instrumentKey(watched);
  const activeKey = instrumentKey(active);
  let store = mergeQuoteSingle(createEmptyQuotesStore(), active, "10:20:01", 1);
  store = mergeQuoteBatch(store, [watched], "10:20:06", true, [watchedKey], 2);
  store = markQuotesRefreshError(store, "腾讯行情请求超时", [watchedKey], 3);
  assert.equal(store.byKey[activeKey].staleError, null);
  assert.equal(store.byKey[watchedKey].staleError, "腾讯行情请求超时");
  assert.equal(store.lastRefreshAt, "10:20:06");

  const delayed = { ...watched, time: "10:20:03" };
  store = mergeQuoteBatch(store, [delayed], "10:20:15", true, [watchedKey], 4);
  assert.equal(store.byKey[watchedKey].quote.time, "10:20:05");
  assert.equal(store.byKey[watchedKey].staleError, "腾讯行情请求超时");
  assert.equal(store.lastRefreshError, "腾讯行情请求超时");

  store = mergeQuoteBatch(store, [watched], "10:20:20", true, [watchedKey], 5);
  store = markQuotesRefreshError(store, "较早的请求超时", [watchedKey], 4);
  assert.equal(store.byKey[watchedKey].staleError, null);
  assert.equal(store.lastRefreshError, null);
  assert.equal(store.lastRefreshAt, "10:20:20");
});

test("clears loaded K-line metadata cleanly on stock switch and formats alert rules", () => {
  const switched = beginStockSwitchKlineRequest(createEmptyKlineState("hfq"), "hfq");
  assert.equal(switched.loadingInitial, true);
  assert.equal(switched.bars.length, 0);
  assert.equal(switched.loaded, null);
  assert.equal(switched.requestedAdjust, "hfq");

  assert.equal(instrumentDisplayCode({ market: "sz", symbol: "002241" }), "002241.SZ");
  assert.equal(instrumentDisplayCode({ market: "GLOBAL", symbol: "100.NDX" }), "100.NDX");
  assert.equal(formatAlertRuleThreshold("price_above", 22), "≥ 22.00 元");
  assert.equal(formatAlertRuleThreshold("price_below", 19.5), "≤ 19.50 元");
  assert.equal(formatAlertRuleThreshold("change_pct_up", 3), "涨幅 ≥ 3.00%");
  assert.equal(formatAlertRuleThreshold("change_pct_down", 2.5), "跌幅 ≥ 2.50%");
  assert.equal(formatAlertRuleThreshold("price_above", 4.162, "CNY", 3), "≥ 4.162 元");
  assert.equal(formatAlertRuleThreshold("price_above", 360, "HKD", 2), "≥ HK$360.00");
  assert.equal(formatAlertRuleThreshold("price_below", 350, "USD", 2), "≤ $350.00");
  assert.equal(formatAlertRuleThreshold("price_above", 3600, "", 2), "≥ 3600.00 点");
});

test("filters multi-market watchlist, formats currencies/decimals/US extended hours, and maps sessions", () => {
  const items: Instrument[] = [
    { market: "SZ", kind: "stock", symbol: "000001", name: "平安银行" },
    { market: "BJ", kind: "stock", symbol: "920799", name: "艾融软件" },
    { market: "HK", kind: "stock", symbol: "00700", name: "腾讯控股" },
    { market: "US", kind: "stock", symbol: "AAPL", name: "苹果公司" },
    { market: "SH", kind: "index", symbol: "000001", name: "上证指数" },
    { market: "GLOBAL", kind: "index", symbol: "100.NDX", name: "纳斯达克100" },
    { market: "SH", kind: "etf", symbol: "510300", name: "沪深300ETF" },
  ];

  // Composite keys keep 000001.SZ and 000001.SH completely distinct
  assert.notEqual(instrumentKey(items[0]), instrumentKey(items[4]));
  assert.equal(instrumentKey(items[0]), "SZ:stock:000001");
  assert.equal(instrumentKey(items[4]), "SH:index:000001");

  // Watchlist market filters
  assert.equal(items.filter((i) => matchesWatchlistFilter(i, "ALL")).length, 7);
  assert.deepEqual(
    items.filter((i) => matchesWatchlistFilter(i, "CN")).map((i) => i.symbol),
    ["000001", "920799"],
  );
  assert.deepEqual(
    items.filter((i) => matchesWatchlistFilter(i, "HK")).map((i) => i.symbol),
    ["00700"],
  );
  assert.deepEqual(
    items.filter((i) => matchesWatchlistFilter(i, "US")).map((i) => i.symbol),
    ["AAPL"],
  );
  assert.deepEqual(
    items.filter((i) => matchesWatchlistFilter(i, "IDX")).map((i) => i.symbol),
    ["000001", "100.NDX"],
  );
  assert.deepEqual(
    items.filter((i) => matchesWatchlistFilter(i, "ETF")).map((i) => i.symbol),
    ["510300"],
  );

  // Precision, currency, orderbook, adjust & badge rules
  assert.equal(formatMoneyPrice(4.162, "CNY", 3), "¥4.162");
  assert.equal(formatMoneyPrice(352, "HKD", 2), "HK$352.00");
  assert.equal(formatMoneyPrice(355.58, "USD", 2), "$355.58");
  assert.equal(formatMoneyPrice(3606.49, "", 2), "3,606.49");

  assert.equal(instrumentCurrency(items[2]), "HKD");
  assert.equal(instrumentCurrency(items[3]), "USD");
  assert.equal(instrumentCurrency(items[4]), "");
  assert.equal(instrumentPriceDecimals(items[6]), 3);
  assert.equal(alertPriceDecimals({ market: "HK", kind: "stock" }, 1.813), 3);
  assert.equal(alertPriceDecimals({ market: "HK", kind: "stock" }, 1.81), 2);
  assert.equal(instrumentHasOrderbook(items[0]), true);
  assert.equal(instrumentHasOrderbook(items[1]), true);
  assert.equal(instrumentHasOrderbook(items[6]), true);
  assert.equal(instrumentHasOrderbook(items[2]), false);
  assert.equal(instrumentHasOrderbook(items[3]), false);
  assert.equal(instrumentHasOrderbook(items[4]), false);
  assert.equal(instrumentDefaultAdjust(items[0]), "qfq");
  assert.equal(instrumentDefaultAdjust(items[2]), "none");
  assert.equal(instrumentDefaultAdjust(items[6]), "none");
  assert.equal(instrumentHidesAdjust(items[6]), true);
  assert.equal(instrumentHidesAdjust(items[4]), true);
  assert.equal(instrumentHidesAdjust(items[0]), false);
  // Minute periods always hide adjust even for A-shares; CSI keeps adjust on daily+
  assert.equal(instrumentHidesAdjust(items[0], "5"), true);
  assert.equal(instrumentHidesAdjust(items[2], "101"), false);
  assert.equal(instrumentHidesAdjust(items[2], "60"), true);
  assert.equal(instrumentHidesAdjust({ market: "CSI", kind: "index" }, "101"), false);
  assert.equal(instrumentHidesAdjust({ market: "CSI", kind: "index" }, "15"), true);
  assert.equal(instrumentHidesAdjust({ market: "GLOBAL", kind: "index" }, "101"), true);

  // Quick index strip includes all 4 headline CN indices
  assert.deepEqual(
    QUICK_INDEXES.map((i) => instrumentDisplayCode(i)),
    ["000001.SH", "399006.SZ", "000688.SH", "899050.BJ"],
  );

  assert.equal(marketBadgeInfo(items[1]).short, "北");
  assert.equal(marketBadgeInfo(items[2]).short, "港");
  assert.equal(marketBadgeInfo(items[3]).short, "美");
  assert.equal(marketBadgeInfo(items[5]).short, "海外");
  assert.equal(marketBadgeInfo(items[6]).short, "ETF");

  // US extended-hours chip summary
  assert.equal(
    formatExtendedHoursSummary({
      session: "pre",
      label: "盘前",
      price: 359.2,
      change: 3.62,
      changePercent: 1.02,
      time: "Nov 27 05:02AM EST",
    }),
    "盘前 $359.20 (+1.02%) · Nov 27 05:02AM EST",
  );

  // Session selection per active instrument
  const sessions: AllMarketSessions = {
    cn: {
      market: "CN",
      phase: "closed",
      label: "A股 休市 · CST",
      timezoneAbbr: "CST",
      isTrading: false,
      exchangeDate: "2026-11-27",
      localTime: "18:02:00",
    },
    hk: {
      market: "HK",
      phase: "lunch",
      label: "港股 午休 12:00-13:00",
      timezoneAbbr: "HKT",
      isTrading: false,
      exchangeDate: "2026-11-27",
      localTime: "12:15:00",
    },
    us: {
      market: "US",
      phase: "pre",
      label: "美股 盘前 · EST",
      timezoneAbbr: "EST",
      isTrading: true,
      exchangeDate: "2026-11-27",
      localTime: "05:02:00",
    },
  };
  assert.equal(selectMarketSessionForInstrument(sessions, items[0])?.market, "CN");
  assert.equal(selectMarketSessionForInstrument(sessions, items[2])?.market, "HK");
  assert.equal(selectMarketSessionForInstrument(sessions, items[3])?.market, "US");
  assert.equal(selectMarketSessionForInstrument(sessions, items[5])?.market, "US");
  assert.equal(selectMarketSessionForInstrument(sessions, { market: "GLOBAL", symbol: "100.N225" }), null);
});

test("keeps timestamped quotes ahead of undated snapshots", () => {
  const timed = makeQuote();
  const untimed = makeQuote({ tradingDate: null, time: null, price: 12 });
  let store = mergeQuoteSingle(createEmptyQuotesStore(), untimed, "13:00:00", 10);
  assert.equal(store.byKey[instrumentKey(untimed)]?.quote.tradingDate, null);
  store = mergeQuoteSingle(store, timed, "13:00:01", 11);
  store = mergeQuoteSingle(store, untimed, "13:00:02", 12);
  assert.deepEqual(store.byKey[instrumentKey(timed)]?.quote, timed);
});
