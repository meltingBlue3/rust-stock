import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  computeInitialLogicalRange,
  computeNextLogicalRangeAfterPrepend,
  directionClass,
  formatAdjustLabel,
  formatAmountYuan,
  formatPeriodLabel,
  formatPrice,
  formatSignedPercent,
  formatSignedPrice,
  formatVolumeAxis,
  formatVolumeShares,
  mergeDailyBars,
  previousCalendarDate,
  toChartSeriesData,
} from "../src/kline.ts";
import type { DailyBar } from "../src/types.ts";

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
  assert.ok(afterButton.from < 400, "button load should reveal newly prepended bars");
  assert.ok(afterButton.to > 400, "button load should keep the old boundary visible");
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
