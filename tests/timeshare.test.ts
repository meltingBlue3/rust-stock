import assert from "node:assert/strict";
import test from "node:test";

import {
  alignNetInflowToTimeshare,
  applyTimeshareFailure,
  applyTimeshareSuccess,
  beginTimeshareRequest,
  computeTimesharePriceBounds,
  createEmptyTimeshareState,
  filterAndPaginateTicks,
  findTimeshareDividers,
  formatCacheStatusBadge,
  formatSignedCompactMoney,
  mergeIntradayTimesharePoints,
} from "../src/timeshare.ts";
import type {
  NetInflowPoint,
  TickRow,
  TimeshareBundle,
  TimesharePoint,
} from "../src/types.ts";

function samplePoint(
  date: string,
  time: string,
  price: number,
  avg = price,
  volume = 1000,
): TimesharePoint {
  return {
    date,
    time,
    price,
    avg,
    volume,
    amount: price * volume * 100,
    change: null,
    changePercent: null,
  };
}

test("mergeIntradayTimesharePoints updates latest slot and appends new minutes without duplicates", () => {
  const existing = [
    samplePoint("2026-11-27", "09:30", 21.8, 21.8, 1200),
    samplePoint("2026-11-27", "09:31", 21.5, 21.65, 2000),
  ];
  const incoming = [
    samplePoint("2026-11-27", "09:31", 21.48, 21.64, 2400),
    samplePoint("2026-11-27", "09:32", 21.4, 21.55, 1800),
  ];
  const merged = mergeIntradayTimesharePoints(existing, incoming, 21.61, 2);
  assert.equal(merged.length, 3);
  assert.equal(merged[1].price, 21.48);
  assert.equal(merged[1].change, -0.13);
  assert.equal(merged[1].changePercent, -0.6);
  assert.equal(merged[2].time, "09:32");
  assert.equal(merged[2].price, 21.4);

  const bundle1: TimeshareBundle = {
    code: "002241.SZ",
    instrumentKey: "SZ:stock:002241",
    name: "歌尔股份",
    market: "SZ",
    kind: "stock",
    mode: "today",
    requestedDate: null,
    requestedDays: 1,
    tradeDates: ["2026-11-27"],
    isMultiDay: false,
    source: "tdx",
    sourceLabel: "通达信标准",
    host: null,
    timezone: "Asia/Shanghai",
    currency: "CNY",
    volumeUnit: "手",
    priceDecimals: 2,
    sessionSlots: 240,
    lunchBreakLabel: "11:30/13:00",
    preClose: 21.61,
    summary: {
      preClose: 21.61,
      open: 21.8,
      high: 21.8,
      low: 21.5,
      close: 21.5,
      totalVolume: 3200,
      totalAmount: 6_916_000,
      avgPrice: 21.65,
      change: -0.11,
      changePercent: -0.51,
    },
    days: [{ date: "2026-11-27", preClose: 21.61, points: existing }],
    points: existing,
  };
  let state = createEmptyTimeshareState();
  state = applyTimeshareSuccess(state, bundle1, "09:31:05", false);
  const bundle2: TimeshareBundle = {
    ...bundle1,
    points: incoming,
    days: [{ date: "2026-11-27", preClose: 21.61, points: incoming }],
  };
  state = applyTimeshareSuccess(state, bundle2, "09:32:05", true);
  assert.equal(state.bundle?.points.length, 3);
  assert.equal(state.bundle?.summary.close, 21.4);
  assert.equal(state.lastUpdatedAt, "09:32:05");

  const replacement = { ...bundle2, source: "tencent-minute" };
  state = applyTimeshareSuccess(state, replacement, "09:33:05", true);
  assert.equal(state.bundle, replacement, "source changes must replace the series");

  const incompatibleVolume = { ...replacement, volumeUnit: "股" };
  state = applyTimeshareSuccess(state, incompatibleVolume, "09:34:05", true);
  assert.equal(state.bundle, incompatibleVolume, "volume units must match to merge");

  state = applyTimeshareFailure(state, "上游超时");
  state = beginTimeshareRequest(state, "today", "", true);
  assert.equal(state.timeshareError, "上游超时");
  assert.equal(state.bundle, incompatibleVolume);
  assert.equal(state.lastUpdatedAt, "09:34:05");
  state = applyTimeshareSuccess(state, replacement, "09:35:05", true);
  assert.equal(state.timeshareError, "");
  assert.equal(state.lastUpdatedAt, "09:35:05");
});

test("filterAndPaginateTicks reverses ascending ticks into newest-first pages and filters by tier", () => {
  const canonicalAscending: TickRow[] = [
    {
      seq: 1,
      date: "2026-11-27",
      time: "09:30",
      price: 21.8,
      volume: 600,
      amount: 1_308_000,
      tradeNum: 12,
      side: 0,
      sideLabel: "买",
      tier: 1,
    },
    {
      seq: 2,
      date: "2026-11-27",
      time: "09:31",
      price: 21.5,
      volume: 15,
      amount: 32_250,
      tradeNum: 3,
      side: 1,
      sideLabel: "卖",
      tier: 4,
    },
    {
      seq: 3,
      date: "2026-11-27",
      time: "14:59",
      price: 23.16,
      volume: 500,
      amount: 1_158_000,
      tradeNum: 18,
      side: 0,
      sideLabel: "买",
      tier: 1,
    },
  ];

  const allP1 = filterAndPaginateTicks(canonicalAscending, 0, 1, 2);
  assert.equal(allP1.totalFiltered, 3);
  assert.equal(allP1.totalPages, 2);
  assert.deepEqual(
    allP1.rows.map((r) => r.seq),
    [3, 2],
  );
  const allP2 = filterAndPaginateTicks(canonicalAscending, 0, 2, 2);
  assert.deepEqual(
    allP2.rows.map((r) => r.seq),
    [1],
  );

  // Filter tier 1 (超大单) only, still newest-first
  const superOnly = filterAndPaginateTicks(canonicalAscending, 1, 1, 50);
  assert.equal(superOnly.totalFiltered, 2);
  assert.deepEqual(
    superOnly.rows.map((r) => r.seq),
    [3, 1],
  );
  // Canonical input was not mutated
  assert.equal(canonicalAscending[0].seq, 1);
});

test("findTimeshareDividers detects CN/HK lunch breaks and multi-day boundaries", () => {
  const cnMulti: TimeshareBundle = {
    code: "002241.SZ",
    instrumentKey: "SZ:stock:002241",
    name: "歌尔股份",
    market: "SZ",
    kind: "stock",
    mode: "multi",
    requestedDate: null,
    requestedDays: 3,
    tradeDates: ["2026-11-26", "2026-11-27"],
    isMultiDay: true,
    source: "tdx-mac",
    sourceLabel: "通达信 MAC",
    host: null,
    timezone: "Asia/Shanghai",
    currency: "CNY",
    volumeUnit: "手",
    priceDecimals: 2,
    sessionSlots: 240,
    lunchBreakLabel: "11:30/13:00",
    preClose: 21.82,
    summary: {
      preClose: 21.82,
      open: 22.0,
      high: 23.2,
      low: 21.4,
      close: 23.18,
      totalVolume: 10000,
      totalAmount: 22000000,
      avgPrice: 22.3,
      change: 1.36,
      changePercent: 6.23,
    },
    days: [],
    points: [
      samplePoint("2026-11-26", "11:29", 21.7),
      samplePoint("2026-11-26", "13:00", 21.68),
      samplePoint("2026-11-27", "09:30", 21.8),
      samplePoint("2026-11-27", "11:30", 22.4),
      samplePoint("2026-11-27", "13:01", 22.45),
    ],
  };

  const dividers = findTimeshareDividers(cnMulti);
  assert.deepEqual(dividers, [
    { slotIndex: 1, kind: "lunch", label: "11:30/13:00" },
    { slotIndex: 2, kind: "day", label: "11-27" },
    { slotIndex: 4, kind: "lunch", label: "11:30/13:00" },
  ]);

  const hkBundle: TimeshareBundle = {
    ...cnMulti,
    market: "HK",
    timezone: "Asia/Hong_Kong",
    isMultiDay: false,
    points: [
      samplePoint("2026-11-27", "12:00", 348.0),
      samplePoint("2026-11-27", "13:00", 349.0),
    ],
  };
  assert.deepEqual(findTimeshareDividers(hkBundle), [
    { slotIndex: 1, kind: "lunch", label: "12:00/13:00" },
  ]);
});

test("computeTimesharePriceBounds, alignNetInflowToTimeshare, and formatting badges", () => {
  const pts = [
    samplePoint("2026-11-27", "09:30", 21.8),
    samplePoint("2026-11-27", "09:31", 21.48),
    samplePoint("2026-11-27", "09:32", 22.1),
  ];
  const bounds = computeTimesharePriceBounds(pts, 21.61);
  assert.ok(bounds.maxPrice > 22.1);
  assert.ok(
    Math.abs(bounds.maxPrice - 21.61 - (21.61 - bounds.minPrice)) < 1e-9,
    "bounds must be symmetric around preClose",
  );

  const inflow: NetInflowPoint[] = [
    {
      date: "2026-11-27",
      time: "09:30",
      superNet: 1_000_000,
      largeNet: -200_000,
      mediumNet: 50_000,
      smallNet: -10_000,
      mainNet: 800_000,
      totalNet: 840_000,
    },
    {
      date: "2026-11-27",
      time: "09:32",
      superNet: 1_500_000,
      largeNet: 100_000,
      mediumNet: 80_000,
      smallNet: -20_000,
      mainNet: 1_600_000,
      totalNet: 1_660_000,
    },
  ];
  const aligned = alignNetInflowToTimeshare(pts, inflow);
  assert.equal(aligned.length, 3);
  assert.equal(aligned[0]?.mainNet, 800_000);
  // 09:31 forward-fills from 09:30
  assert.equal(aligned[1]?.mainNet, 800_000);
  assert.equal(aligned[2]?.mainNet, 1_600_000);

  assert.equal(formatSignedCompactMoney(125_000_000, "CNY"), "+¥1.25亿");
  assert.equal(formatSignedCompactMoney(-450_000, "USD"), "-$45.0万");

  assert.equal(
    formatCacheStatusBadge({
      hit: true,
      skipped: false,
      fetchedAt: 1000,
      ttlSeconds: 300,
      expiresInSeconds: 180,
      rowCount: 4200,
      source: "tdx",
    }).text,
    "缓存命中 · 5m TTL (3m)",
  );
  assert.equal(
    formatCacheStatusBadge({
      hit: false,
      skipped: true,
      fetchedAt: 1000,
      ttlSeconds: 300,
      expiresInSeconds: 300,
      rowCount: 4200,
      source: "tdx",
    }).text,
    "强刷直取",
  );
});

test("net inflow starts at the first observed minute and does not fill across missing trading dates", () => {
  const firstDate = "2026-11-25";
  const laterDate = "2026-11-30";
  const mark = (date: string, time: string, totalNet: number): NetInflowPoint => ({
    date, time, superNet: totalNet, largeNet: 0, mediumNet: 0, smallNet: 0,
    mainNet: totalNet, totalNet,
  });
  const minutes = [
    samplePoint(firstDate, "09:31", 351),
    samplePoint(firstDate, "13:26", 355),
    samplePoint(firstDate, "16:00", 356),
    samplePoint("2026-11-27", "09:31", 357),
    samplePoint(laterDate, "09:31", 358),
    samplePoint(laterDate, "09:32", 359),
  ];
  const net = [
    mark(firstDate, "13:26", 100),
    mark(firstDate, "16:00", 200),
    mark(laterDate, "09:32", 300),
  ];
  assert.deepEqual(
    alignNetInflowToTimeshare(minutes, net).map((point) => point?.mainNet ?? null),
    [null, 100, 200, null, null, 300],
  );
});
