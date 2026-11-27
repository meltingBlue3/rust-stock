import assert from "node:assert/strict";
import test from "node:test";

import { beginStockSwitchKlineRequest, createEmptyKlineState } from "../src/kline.ts";
import {
  createEmptyQuotesStore,
  formatAlertRuleThreshold,
  instrumentDisplayCode,
  instrumentKey,
  isQuoteNotOlder,
  markQuotesRefreshError,
  mergeQuoteBatch,
  mergeQuoteSingle,
} from "../src/quotes.ts";
import type { Quote } from "../src/types.ts";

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

  store = mergeQuoteBatch(store, [q1, q2], "10:15:06", true);
  assert.equal(store.batchSeq, 1);
  assert.equal(store.tradingSession, true);
  assert.equal(store.byKey["SZ:stock:002241"]?.quote.price, 21.75);
  assert.equal(store.byKey["SH:stock:600519"]?.quote.price, 1548.6);

  // Delayed response with older time must NOT overwrite newer quote
  const olderTick = makeQuote({ tradingDate: "2026-11-27", time: "10:14:58", price: 21.5 });
  const afterOlder = mergeQuoteSingle(store, olderTick, "10:15:07");
  assert.equal(afterOlder.byKey["SZ:stock:002241"]?.quote.price, 21.75);
  assert.equal(afterOlder.byKey["SZ:stock:002241"]?.quote.time, "10:15:05");

  // Older trading date is rejected even if wall clock time looks later
  assert.equal(
    isQuoteNotOlder(
      { tradingDate: "2026-11-26", time: "15:00:00" },
      { tradingDate: "2026-11-27", time: "09:25:00" },
    ),
    false,
  );

  // Same or newer timestamp updates cleanly
  const newerTick = makeQuote({ tradingDate: "2026-11-27", time: "10:15:10", price: 22.08 });
  store = mergeQuoteBatch(store, [newerTick], "10:15:11", true);
  assert.equal(store.byKey["SZ:stock:002241"]?.quote.price, 22.08);
  assert.equal(store.byKey["SH:stock:600519"]?.quote.price, 1548.6);
});

test("preserves last valid quotes on network refresh failure and clears stale mark on recovery", () => {
  let store = createEmptyQuotesStore();
  const valid = makeQuote({ price: 21.92, time: "10:20:00" });
  store = mergeQuoteBatch(store, [valid], "10:20:01", true);

  const failed = markQuotesRefreshError(store, "腾讯行情请求超时", "10:20:06");
  const key = instrumentKey(valid);
  assert.equal(failed.byKey[key]?.quote.price, 21.92);
  assert.equal(failed.byKey[key]?.staleError, "腾讯行情请求超时");
  assert.equal(failed.lastRefreshError, "腾讯行情请求超时");

  const recovered = mergeQuoteBatch(
    failed,
    [makeQuote({ price: 22.01, time: "10:20:11" })],
    "10:20:12",
    true,
    [key],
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

  store = mergeQuoteBatch(store, [goertek, moutai], "10:15:01", true, [k1, k2]);
  assert.equal(store.byKey[k1]?.staleError, null);
  assert.equal(store.byKey[k2]?.staleError, null);
  assert.equal(store.lastRefreshError, null);

  // Next tick requests both [k1, k2], but only k1 returns (k2 omitted due to partial chunk failure)
  const partial = mergeQuoteBatch(
    store,
    [makeQuote({ price: 22.12, time: "10:15:05" })],
    "10:15:06",
    true,
    [k1, k2],
    "本轮批量刷新有 1 只标的未返回报价。",
  );
  assert.equal(partial.byKey[k1]?.quote.price, 22.12);
  assert.equal(partial.byKey[k1]?.staleError, null);
  assert.equal(partial.byKey[k2]?.quote.price, 1471.27); // preserved!
  assert.equal(
    partial.byKey[k2]?.staleError,
    "本轮批量刷新有 1 只标的未返回报价。",
  );
  assert.equal(
    partial.lastRefreshError,
    "本轮批量刷新有 1 只标的未返回报价。",
  );
});

test("clears loaded K-line metadata cleanly on stock switch and formats alert rules", () => {
  const switched = beginStockSwitchKlineRequest(createEmptyKlineState("hfq"), "hfq");
  assert.equal(switched.loadingInitial, true);
  assert.equal(switched.bars.length, 0);
  assert.equal(switched.loaded, null);
  assert.equal(switched.requestedAdjust, "hfq");

  assert.equal(instrumentDisplayCode({ market: "sz", symbol: "002241" }), "002241.SZ");
  assert.equal(formatAlertRuleThreshold("price_above", 22), "≥ 22.00 元");
  assert.equal(formatAlertRuleThreshold("price_below", 19.5), "≤ 19.50 元");
  assert.equal(formatAlertRuleThreshold("change_pct_up", 3), "涨幅 ≥ 3.00%");
  assert.equal(formatAlertRuleThreshold("change_pct_down", 2.5), "跌幅 ≥ 2.50%");
});
