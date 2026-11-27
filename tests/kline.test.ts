import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  applyEarlierKlineSuccess,
  applyInitialKlineFailure,
  applyInitialKlineSuccess,
  beginInitialKlineRequest,
  beginStockSwitchKlineRequest,
  checkPageAppendCompatibility,
  computeInitialLogicalRange,
  computeNextLogicalRangeAfterPrepend,
  computeSourceSwitchReloadLimit,
  createEmptyKlineState,
  directionClass,
  formatAdjustLabel,
  formatAmountYuan,
  formatPeriodLabel,
  formatPrice,
  formatSignedPercent,
  formatSignedPrice,
  formatVolumeAxis,
  formatVolumeShares,
  hasLoadedAdjustMismatch,
  mergeDailyBars,
  previousCalendarDate,
  toChartSeriesData,
} from "../src/kline.ts";
import type { DailyBar, DailyKLinePage } from "../src/types.ts";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const fixturePath = path.resolve(
  __dirname,
  "../src-tauri/tests/fixtures/mac-sz002241-daily-qfq-expected.json",
);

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
