import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { currentPriceLimits } from "../src/chartStudies.ts";
import {
  PRIMARY_PERIOD_OPTIONS,
  aggregateKlineBars,
  aggregatePeriodBars,
  applyEarlierKlineSuccess,
  applyInitialKlineFailure,
  applyInitialKlineSuccess,
  applyLiveKlineSuccess,
  barKeyToChartTime,
  beginInitialKlineRequest,
  beginStockSwitchKlineRequest,
  chartTimeToBarKey,
  checkPageAppendCompatibility,
  computeInitialLogicalRange,
  computeNextBeforeCursor,
  computeNextLogicalRangeAfterPrepend,
  computeSourceSwitchReloadLimit,
  createEmptyKlineState,
  defaultLimitForPeriod,
  directionClass,
  formatAdjustLabel,
  formatAmountWithCurrency,
  formatAmountYuan,
  formatPeriodLabel,
  formatPrice,
  formatSignedPercent,
  formatSignedPrice,
  formatUtcChartTimestamp,
  formatVolumeAxis,
  formatVolumeShares,
  formatVolumeWithUnit,
  hasLoadedAdjustMismatch,
  isMinutePeriod,
  mergeDailyBars,
  previousCalendarDate,
  previousMinuteCursor,
  toChartSeriesData,
} from "../src/kline.ts";
import type { DailyBar, DailyKLinePage } from "../src/types.ts";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const fixturePath = path.resolve(
  __dirname,
  "../src-tauri/tests/fixtures/mac-sz002241-daily-qfq-expected.json",
);

test("price limits use the previous trading day across minute bars and honor stock regimes", () => {
  const bars = [
    { tradingDate: "2026-11-27 14:55", open: 9.9, high: 10, low: 9.8, close: 9.9 },
    { tradingDate: "2026-11-27 15:00", open: 9.9, high: 10, low: 9.9, close: 10 },
    { tradingDate: "2026-11-30 09:35", open: 10.1, high: 10.5, low: 10, close: 10.3 },
    { tradingDate: "2026-11-30 09:40", open: 10.3, high: 10.4, low: 10.2, close: 10.2 },
  ].map((bar): DailyBar => ({
    ...bar, volume: 1, amount: 1, turnoverRate: null, changeValue: null,
    changePercent: null, amplitude: null, volumeRatio: null,
  }));
  const st = { previousClose: 10, rate: 0.05, up: 10.5, down: 9.5 };
  assert.deepEqual(currentPriceLimits(bars, "5", "SH:stock:600519", "S * ST 样本"), st);
  assert.deepEqual(currentPriceLimits(bars, "5", "SH:stock:600519"), st);
  const daily = [
    { ...bars[1], tradingDate: "2026-11-27" },
    { ...bars[2], tradingDate: "2026-11-30", high: 10.7 },
  ];
  assert.deepEqual(currentPriceLimits(daily, "101", "SH:stock:600519", "*ST 样本"),
    { previousClose: 10, rate: 0.1, up: 11, down: 9 });
  assert.deepEqual(currentPriceLimits(daily, "101", "SZ:stock:300001", "ST 样本"),
    { previousClose: 10, rate: 0.2, up: 12, down: 8 });
  assert.deepEqual(currentPriceLimits(daily, "101", "BJ:stock:920001"),
    { previousClose: 10, rate: 0.3, up: 13, down: 7 });
  assert.equal(currentPriceLimits(daily, "102", "SZ:stock:002241"), null);
  assert.equal(currentPriceLimits(daily, "101", "SH:index:000001"), null);
  assert.equal(currentPriceLimits(daily, "101", "HK:stock:00700"), null);
  assert.equal(currentPriceLimits(bars.slice(2), "5", "SZ:stock:002241"), null);
});

type FixtureRow = {
  day: string;
  open: string;
  close: string;
  high: string;
  low: string;
  volume: string;
  amount: string;
  changePercent: string;
  changeValue: string;
  amplitude: string;
  turnoverRate: string;
};

function toDailyBar(row: FixtureRow): DailyBar {
  const parseOpt = (raw: string): number | null =>
    raw.trim() === "" ? null : Number(raw);
  return {
    tradingDate: row.day,
    open: Number(row.open),
    high: Number(row.high),
    low: Number(row.low),
    close: Number(row.close),
    volume: Number(row.volume),
    amount: Number(row.amount),
    turnoverRate: parseOpt(row.turnoverRate),
    changeValue: parseOpt(row.changeValue),
    changePercent: parseOpt(row.changePercent),
    amplitude: parseOpt(row.amplitude),
    volumeRatio: null,
  };
}

function makePage(
  bars: DailyBar[],
  overrides: Partial<DailyKLinePage> = {},
): DailyKLinePage {
  return {
    code: "002241.SZ",
    name: "歌尔股份",
    source: "tdx-mac",
    sourceLabel: "通达信 MAC",
    host: "121.36.248.138:7709",
    period: "101",
    requestedAdjust: "qfq",
    actualAdjust: "qfq",
    oldestTradingDate: bars[0]?.tradingDate ?? null,
    latestTradingDate: bars[bars.length - 1]?.tradingDate ?? null,
    nextBeforeDate: bars[0] ? previousCalendarDate(bars[0].tradingDate) : null,
    hasMore: true,
    bars,
    ...overrides,
  };
}

test("live K-line refresh replaces the current candle and keeps paged history", () => {
  const bar = (tradingDate: string, close: number): DailyBar => ({
    tradingDate, open: 10, high: 15, low: 9, close, volume: 100,
    amount: 1000, turnoverRate: null, changeValue: null, changePercent: null,
    amplitude: null, volumeRatio: null,
  });
  const timezone = "Asia/Shanghai";
  const state = applyInitialKlineSuccess(createEmptyKlineState("qfq"), makePage([
    bar("2026-11-25", 11), bar("2026-11-26", 12),
  ], { timezone }));
  const page = makePage([bar("2026-11-26", 13), bar("2026-11-27", 14)], { timezone });
  const refreshed = applyLiveKlineSuccess(state, page);
  assert.deepEqual(refreshed.bars.map((row) => row.close), [11, 13, 14]);
  assert.equal(refreshed.updateMeta.kind, "refresh");
  assert.equal(refreshed.loaded?.oldestTradingDate, "2026-11-25");
  assert.equal(applyLiveKlineSuccess(refreshed, page), refreshed);
  assert.equal(applyLiveKlineSuccess(refreshed, makePage([bar("2026-11-26", 12)], { timezone })), refreshed);
});

test("an explicit source pin survives pagination and empty fallback pages keep the displayed provenance", () => {
  const fixture = JSON.parse(fs.readFileSync(fixturePath, "utf8")) as {
    page1: FixtureRow[];
    page2: FixtureRow[];
  };
  const recent = fixture.page1.slice(-2).map(toDailyBar);
  const earlier = fixture.page2.slice(-2).map(toDailyBar);
  const eastmoney = { source: "eastmoney", sourceLabel: "东方财富", host: null };
  let state = applyInitialKlineSuccess(
    createEmptyKlineState(),
    makePage(recent, eastmoney),
    "eastmoney",
  );
  state = applyEarlierKlineSuccess(state, makePage(earlier, eastmoney), "button");
  assert.equal(state.loaded?.pinnedSource, "eastmoney");
  assert.equal(state.bars.length, 4);

  const emptyOtherSource = makePage([], { hasMore: false });
  state = applyEarlierKlineSuccess(state, emptyOtherSource, "button");
  assert.equal(state.pageErrorRequiresReload, false);
  assert.equal(state.loaded?.source, "eastmoney");
  assert.equal(state.loaded?.host, null);
  assert.equal(state.loaded?.hasMore, false);
  assert.equal(state.loaded?.pinnedSource, "eastmoney");
  assert.equal(state.bars.length, 4);
  assert.equal(beginStockSwitchKlineRequest(state, "qfq").loaded, null);
});

test("retains the highest price precision across compatible historical pages", () => {
  const fixture = JSON.parse(fs.readFileSync(fixturePath, "utf8")) as {
    page1: FixtureRow[];
    page2: FixtureRow[];
  };
  const hk = {
    code: "02202.HK",
    instrumentKey: "HK:stock:02202",
    source: "tdx-mac-ex",
    requestedAdjust: "none",
    actualAdjust: "none",
  } as const;
  const initial = applyInitialKlineSuccess(
    createEmptyKlineState(),
    makePage(fixture.page1.slice(-1).map(toDailyBar), { ...hk, priceDecimals: 2 }),
  );
  const earlier = fixture.page2.slice(-2);
  const merged = applyEarlierKlineSuccess(
    initial,
    makePage([{ ...toDailyBar(earlier[1]), close: 1.813 }], { ...hk, priceDecimals: 3 }),
    "button",
  );
  assert.equal(merged.loaded?.priceDecimals, 3);
  assert.equal(merged.bars[0].close, 1.813);
  const oldest = applyEarlierKlineSuccess(
    merged,
    makePage([toDailyBar(earlier[0])], { ...hk, priceDecimals: 2, hasMore: false }),
    "button",
  );
  assert.equal(oldest.loaded?.priceDecimals, 3);
});

test("merges captured Phase 1A page1 (800) and page2 (400) strictly ascending without duplicates", () => {
  const fixture = JSON.parse(fs.readFileSync(fixturePath, "utf8")) as {
    page1: FixtureRow[];
    page2: FixtureRow[];
  };
  const page1 = fixture.page1.map(toDailyBar);
  const page2 = fixture.page2.map(toDailyBar);

  const merged = mergeDailyBars(page1, page2);
  assert.equal(merged.bars.length, 1200);
  assert.equal(merged.addedCount, 400);
  assert.equal(merged.prependedCount, 400);
  assert.equal(merged.oldestTradingDate, "2021-12-14");
  assert.equal(merged.latestTradingDate, "2026-11-26");

  for (let i = 1; i < merged.bars.length; i += 1) {
    assert.ok(
      merged.bars[i - 1].tradingDate < merged.bars[i].tradingDate,
      `expected strict ascending order at index ${i}`,
    );
  }

  // Re-merging overlapping page produces zero additions and zero duplicates.
  const repeated = mergeDailyBars(merged.bars, [page2[399], page1[0]]);
  assert.equal(repeated.bars.length, 1200);
  assert.equal(repeated.addedCount, 0);
  assert.equal(repeated.prependedCount, 0);

  const series = toChartSeriesData(merged.bars);
  assert.equal(series.candles.length, 1200);
  assert.equal(series.volumes.length, 1200);
  assert.equal(series.barByDate.get("2026-11-26")?.close, 21.61);
  assert.equal(series.barByDate.get("2023-08-08")?.close, 16.99);
});

test("separates pending/failed adjust requests from loaded series metadata without false mismatch", () => {
  const fixture = JSON.parse(fs.readFileSync(fixturePath, "utf8")) as {
    page1: FixtureRow[];
  };
  const qfqBars = fixture.page1.slice(-10).map(toDailyBar);

  // 1. Initial QFQ success
  let state = createEmptyKlineState("qfq");
  state = beginInitialKlineRequest(state, "qfq");
  assert.equal(state.loaded, null);
  assert.equal(hasLoadedAdjustMismatch(state.loaded), false);

  state = applyInitialKlineSuccess(state, makePage(qfqBars));
  assert.equal(state.bars.length, 10);
  assert.equal(state.loaded?.actualAdjust, "qfq");
  assert.equal(state.loaded?.latestTradingDate, "2026-11-26");
  assert.equal(hasLoadedAdjustMismatch(state.loaded), false);

  // 2. Switching to HFQ while in-flight must NOT falsely claim a server adjust mismatch
  const pendingHfq = beginInitialKlineRequest(state, "hfq");
  assert.equal(pendingHfq.requestedAdjust, "hfq");
  assert.equal(pendingHfq.loadingInitial, true);
  assert.equal(pendingHfq.loaded?.requestedAdjust, "qfq");
  assert.equal(pendingHfq.loaded?.actualAdjust, "qfq");
  assert.equal(hasLoadedAdjustMismatch(pendingHfq.loaded), false);

  // 3. Failed HFQ switch clears BOTH bars and loaded metadata (no stale QFQ/as-of date)
  const failedHfq = applyInitialKlineFailure(
    pendingHfq,
    "hfq",
    "通达信 MAC 请求超时。",
  );
  assert.equal(failedHfq.requestedAdjust, "hfq");
  assert.equal(failedHfq.bars.length, 0);
  assert.equal(failedHfq.loaded, null);
  assert.equal(failedHfq.initialError, "通达信 MAC 请求超时。");
  assert.equal(hasLoadedAdjustMismatch(failedHfq.loaded), false);

  // 4. Failed same-adjust refresh on the SAME stock preserves matching loaded bars & metadata
  const pendingRefresh = beginInitialKlineRequest(state, "qfq");
  const failedRefresh = applyInitialKlineFailure(
    pendingRefresh,
    "qfq",
    "连接失败",
    "002241.SZ",
  );
  assert.equal(failedRefresh.bars.length, 10);
  assert.equal(failedRefresh.loaded?.actualAdjust, "qfq");
  assert.equal(failedRefresh.initialError, "连接失败");
  assert.equal(hasLoadedAdjustMismatch(failedRefresh.loaded), false);

  // 4b. Failed load for a DIFFERENT stock with the same adjust MUST NOT preserve the previous stock's bars
  const failedOtherStock = applyInitialKlineFailure(
    pendingRefresh,
    "qfq",
    "全部日 K 数据源均不可用",
    "600519.SH",
  );
  assert.equal(failedOtherStock.bars.length, 0);
  assert.equal(failedOtherStock.loaded, null);
  assert.equal(failedOtherStock.initialError, "全部日 K 数据源均不可用");

  // 4c. Mid-pagination source-switch reload preserves all already-browsed bars + next page
  assert.equal(computeSourceSwitchReloadLimit(0), 800);
  assert.equal(computeSourceSwitchReloadLimit(800), 1200);
  assert.equal(computeSourceSwitchReloadLimit(1200), 1600);
  assert.equal(computeSourceSwitchReloadLimit(7900), 8000);

  // 5. True server mismatch (requested hfq, server actually returned qfq) IS reported
  const trueMismatch = applyInitialKlineSuccess(
    pendingHfq,
    makePage(qfqBars, { requestedAdjust: "hfq", actualAdjust: "qfq" }),
  );
  assert.equal(hasLoadedAdjustMismatch(trueMismatch.loaded), true);
});

test("rejects pagination merge whenever code, period, source, or actualAdjust differ", () => {
  const fixture = JSON.parse(fs.readFileSync(fixturePath, "utf8")) as {
    page1: FixtureRow[];
    page2: FixtureRow[];
  };
  const page1Bars = fixture.page1.slice(-10).map(toDailyBar);
  const page2Bars = fixture.page2.slice(-10).map(toDailyBar);

  let state = applyInitialKlineSuccess(
    createEmptyKlineState("qfq"),
    makePage(page1Bars),
  );
  assert.ok(state.loaded !== null);

  // Matching identity appends cleanly
  const compatible = checkPageAppendCompatibility(
    state.loaded,
    makePage(page2Bars),
  );
  assert.equal(compatible.compatible, true);

  // Mismatched source (e.g. fallback to eastmoney during paging) is rejected without mutating loaded state
  const switchedSource = applyEarlierKlineSuccess(
    state,
    makePage(page2Bars, { source: "eastmoney", sourceLabel: "东方财富" }),
    "button",
  );
  assert.equal(switchedSource.bars.length, 10);
  assert.equal(switchedSource.loaded?.source, "tdx-mac");
  assert.equal(switchedSource.loaded?.actualAdjust, "qfq");
  assert.equal(switchedSource.pageErrorRequiresReload, true);
  assert.equal(switchedSource.pageErrorReloadSource, "eastmoney");
  assert.equal(switchedSource.pageErrorReloadSourceLabel, "东方财富");
  assert.match(switchedSource.pageError, /东方财富/);

  // Mismatched actualAdjust is rejected
  const switchedAdjust = checkPageAppendCompatibility(
    state.loaded,
    makePage(page2Bars, { actualAdjust: "none" }),
  );
  assert.equal(switchedAdjust.compatible, false);
  assert.equal(switchedAdjust.reason, "actualAdjust");

  // Mismatched code and period are rejected
  const wrongCode = checkPageAppendCompatibility(
    state.loaded,
    makePage(page2Bars, { code: "600519.SH" }),
  );
  assert.equal(wrongCode.compatible, false);
  assert.equal(wrongCode.reason, "code");

  const wrongPeriod = checkPageAppendCompatibility(
    state.loaded,
    makePage(page2Bars, { period: "102" }),
  );
  assert.equal(wrongPeriod.compatible, false);
  assert.equal(wrongPeriod.reason, "period");

  // Valid compatible page merges cleanly
  const appended = applyEarlierKlineSuccess(
    state,
    makePage(page2Bars),
    "button",
  );
  assert.equal(appended.bars.length, 20);
  assert.equal(appended.loaded?.source, "tdx-mac");
  assert.equal(appended.loaded?.oldestTradingDate, page2Bars[0].tradingDate);
  assert.equal(appended.pageError, "");
  assert.equal(appended.pageErrorRequiresReload, false);
});

test("preserves visible logical anchor on drag prepend and reveals boundary on button prepend", () => {
  const initial = computeInitialLogicalRange(800, 90);
  assert.deepEqual(initial, { from: 710, to: 802 });

  const afterDrag = computeNextLogicalRangeAfterPrepend(
    { from: 5, to: 95 },
    400,
    1200,
    "drag",
  );
  assert.deepEqual(afterDrag, { from: 405, to: 495 });

  const afterButton = computeNextLogicalRangeAfterPrepend(
    { from: 710, to: 802 },
    400,
    1200,
    "button",
  );
  assert.ok(afterButton !== null);
  assert.ok(
    afterButton.from < 400,
    "button load should reveal newly prepended bars",
  );
  assert.ok(
    afterButton.to > 400,
    "button load should keep the old boundary visible",
  );
});

test("formats labels, zero values, nulls, shares, amounts, and calendar dates distinctly", () => {
  assert.equal(formatPeriodLabel("101"), "日 K");
  assert.equal(formatAdjustLabel("qfq"), "前复权");
  assert.equal(formatAdjustLabel("hfq"), "后复权");
  assert.equal(formatAdjustLabel("none"), "不复权");

  assert.equal(formatPrice(0), "0.00");
  assert.equal(formatPrice(null), "—");
  assert.equal(formatSignedPrice(0), "0.00");
  assert.equal(formatSignedPrice(-0.21), "-0.21");
  assert.equal(formatSignedPrice(1.12), "+1.12");
  assert.equal(formatSignedPercent(0, 2), "0.00%");
  assert.equal(formatSignedPercent(-0.96, 2), "-0.96%");
  assert.equal(formatSignedPercent(null, 2), "—");
  assert.equal(directionClass(0), "flat");
  assert.equal(directionClass(0.01), "up");
  assert.equal(directionClass(-0.01), "down");

  assert.equal(formatVolumeShares(55013560), "5501.36万股");
  assert.equal(formatVolumeShares(119557920), "1.20亿股");
  assert.equal(formatVolumeShares(0), "0股");
  assert.equal(formatVolumeAxis(55013560), "5501万");
  assert.equal(formatAmountYuan(1194571392), "11.95亿");
  assert.equal(formatAmountYuan(0), "0.00元");

  assert.equal(previousCalendarDate("2023-08-08"), "2023-08-07");
  assert.equal(previousCalendarDate("2024-03-01"), "2024-02-29");
  assert.equal(previousCalendarDate("2023-02-29"), null);
});

test("supports 10 primary periods, client-side 10m/120m/105 aggregation, minute cursors, and UTC chart times", () => {
  assert.equal(PRIMARY_PERIOD_OPTIONS.length, 10);
  assert.deepEqual(
    PRIMARY_PERIOD_OPTIONS.map((p) => p.code),
    ["1", "5", "15", "30", "60", "101", "102", "103", "104", "106"],
  );
  assert.equal(isMinutePeriod("5"), true);
  assert.equal(isMinutePeriod("120"), true);
  assert.equal(isMinutePeriod("101"), false);
  assert.equal(isMinutePeriod("105"), false);
  assert.equal(defaultLimitForPeriod("1"), 1000);
  assert.equal(defaultLimitForPeriod("5"), 600);
  assert.equal(defaultLimitForPeriod("106"), 40);
  assert.equal(formatPeriodLabel("1"), "1分");
  assert.equal(formatPeriodLabel("104"), "季 K");
  assert.equal(formatPeriodLabel("105"), "半年 K");
  assert.equal(formatPeriodLabel("106"), "年 K");

  // Minute timestamp cursor subtracts 1 minute and formats YYYYMMDDHHmmss
  assert.equal(previousMinuteCursor("2026-11-27 13:35"), "20261127133400");
  assert.equal(previousMinuteCursor("2026-11-27 00:00"), "20261126235900");
  assert.equal(computeNextBeforeCursor("2026-11-27 13:35", "5"), "20261127133400");
  assert.equal(computeNextBeforeCursor("2026-11-27", "101"), "2026-11-26");

  // UTC wall-clock roundtrip for Lightweight Charts v5 minute bars (OS timezone independent)
  const ts = barKeyToChartTime("2026-11-27 15:55");
  assert.equal(typeof ts, "number");
  assert.equal(chartTimeToBarKey(ts, true), "2026-11-27 15:55");
  assert.equal(formatUtcChartTimestamp(ts as number, "time"), "11-27 15:55");
  assert.equal(formatUtcChartTimestamp(ts as number, "full"), "2026-11-27 15:55");
  assert.equal(barKeyToChartTime("2026-11-27"), "2026-11-27");

  // Minute bar merging & deduplication
  const mkMinBar = (t: string, close: number, vol = 100): DailyBar => ({
    tradingDate: t,
    open: close - 0.1,
    high: close + 0.2,
    low: close - 0.3,
    close,
    volume: vol,
    amount: close * vol,
    turnoverRate: null,
    changeValue: null,
    changePercent: null,
    amplitude: null,
    volumeRatio: null,
  });
  const m1 = [mkMinBar("2026-11-27 14:55", 23.1), mkMinBar("2026-11-27 15:00", 23.18)];
  const m0 = [mkMinBar("2026-11-27 14:50", 23.0), mkMinBar("2026-11-27 14:55", 23.1)];
  const mergedMin = mergeDailyBars(m1, m0);
  assert.equal(mergedMin.bars.length, 3);
  assert.equal(mergedMin.addedCount, 1);
  assert.equal(mergedMin.prependedCount, 1);
  assert.equal(mergedMin.oldestTradingDate, "2026-11-27 14:50");
  const minSeries = toChartSeriesData(mergedMin.bars);
  assert.equal(typeof minSeries.candles[0].time, "number");
  assert.equal(minSeries.barByDate.get("2026-11-27 15:00")?.close, 23.18);

  // Client-side aggregation (10m = 1m×10, 120m = 60m×2, 105 = 102×26)
  const ten1m = Array.from({ length: 12 }, (_, idx) =>
    mkMinBar(`2026-11-27 09:${String(31 + idx).padStart(2, "0")}`, 10 + idx * 0.1, 100),
  );
  const agg10 = aggregatePeriodBars(ten1m, "10", 2);
  assert.equal(agg10.length, 2);
  assert.equal(agg10[0].tradingDate, "2026-11-27 09:40");
  assert.equal(agg10[0].open, ten1m[0].open);
  assert.equal(agg10[0].close, ten1m[9].close);
  assert.equal(agg10[0].volume, 1000);
  assert.equal(agg10[1].tradingDate, "2026-11-27 09:42");
  assert.equal(agg10[1].volume, 200);

  const agg2 = aggregateKlineBars(mergedMin.bars, 2, 2);
  assert.equal(agg2.length, 2);
  assert.equal(formatVolumeWithUnit(355930, "手"), "35.59万手");
  assert.equal(formatAmountWithCurrency(12_400_000_000, "HKD"), "124.00亿 HK$");
});

test("enforces 5-dimension pagination guard including instrumentKey and synthetic mismatch", () => {
  const bar: DailyBar = {
    tradingDate: "2026-11-27",
    open: 10,
    high: 11,
    low: 9,
    close: 10.5,
    volume: 1000,
    amount: 10500,
    turnoverRate: null,
    changeValue: null,
    changePercent: null,
    amplitude: null,
    volumeRatio: null,
  };
  const loaded = {
    code: "000001.SH",
    instrumentKey: "SH:index:000001",
    period: "101",
    source: "tdx-mac",
    sourceLabel: "通达信 MAC",
    actualAdjust: "none" as const,
    synthetic: false,
  };

  // Dimension 1b: same code edge or distinct instrumentKey rejected
  const wrongKey = checkPageAppendCompatibility(loaded, {
    ...loaded,
    instrumentKey: "SZ:stock:000001",
  });
  assert.equal(wrongKey.compatible, false);
  assert.equal(wrongKey.reason, "instrumentKey");

  // Dimension 5: synthetic flag mismatch rejected (NAV-synthesized vs real trade bars)
  const wrongSynthetic = checkPageAppendCompatibility(loaded, {
    ...loaded,
    synthetic: true,
  });
  assert.equal(wrongSynthetic.compatible, false);
  assert.equal(wrongSynthetic.reason, "synthetic");

  // Switching to a different period fails cleanly without keeping stale previous period bars
  const s1 = applyInitialKlineSuccess(
    createEmptyKlineState("qfq", "101"),
    makePage([bar], { instrumentKey: "SZ:stock:002241", period: "101" }),
  );
  const failed5m = applyInitialKlineFailure(
    beginInitialKlineRequest(s1, "none", "5"),
    "none",
    "5分超时",
    "002241.SZ",
    "5",
  );
  assert.equal(failed5m.bars.length, 0);
  assert.equal(failed5m.loaded, null);
});
