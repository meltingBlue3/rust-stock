import assert from "node:assert/strict";
import { test } from "node:test";
import { calculateFifo } from "../src/tradingFifo.ts";
import { fillThresholds, legacyThresholdOverrides, type Direction, type Scenario, type TradeRow } from "../src/trading.ts";
import type { Quote } from "../src/types.ts";

const key = "SZ:stock:000001";
const today = "2026-12-02";
const sample = (id: number, direction: Direction, price: number, quantity: number, fee: number, day: string): TradeRow => ({
  id, instrumentKey: key, instrument: { market: "SZ", kind: "stock", symbol: "000001", name: "平安银行" },
  direction, price, quantity, fee, tradingTime: day + "T10:00:00", closePrice: 13, stopLoss: 0, takeProfit: 0, reason: "", notes: "",
});

test("FIFO clips an oversell, applies effective fees and keeps daily and cumulative denominators", () => {
  const yesterday = "2026-12-01";
  const rows = [sample(1, "buy", 10, 100, 4, yesterday), sample(2, "buy", 12, 50, 2, today),
    sample(3, "sell", 16, 120, 6, today), sample(4, "sell", 20, 10, 3, yesterday),
    sample(5, "buy", 14, 20, 1, today)];
  const quotes = { [key]: { price: 15, previousClose: 14, tradingDate: today } as Quote };
  const result = calculateFifo(rows, quotes, today);
  const cny = result.currencies.get("CNY")!;
  assert.equal(result.rows.get(1)?.pnl, 0);
  assert.equal(result.rows.get(3)?.cost, 1_260);
  assert.equal(result.rows.get(3)?.pnl, 654);
  assert.equal(result.positions.reduce((sum, lot) => sum + lot.remaining, 0), 40);
  assert.equal(cny.cost, 520);
  assert.equal(cny.value, 600);
  assert.equal(cny.pnl, 824);
  assert.equal(cny.returnPct, 824 / 1_880 * 100);
  assert.equal(cny.dayFloating, 80);
  assert.equal(cny.dayPnl, 731);
  assert.equal(cny.dayReturnPct, 731 / 2_140 * 100);

  const oversold = calculateFifo([...rows, sample(6, "sell", 16, 100, 7, today), sample(7, "sell", 16, 10, 8, today)], quotes, today);
  assert.equal(oversold.rows.get(6)?.effective, 40);
  assert.equal(oversold.rows.get(6)?.pnl, 113);
  assert.equal(oversold.rows.get(7)?.fee, 0);
  assert.equal(oversold.currencies.get("CNY")?.pnl, 857);
});

test("text fills seven plan thresholds without overwriting a manually entered value", () => {
  const scenario: Scenario = {
    title: "", actionType: "buy", ideal: true, action: "", condition: "", position: "", buyRange: "460-470元",
    stopLossText: "跌破 450", firstTargetText: "485.5～490", secondTargetText: "1,005.5元", notes: "",
    triggerMin: 462, triggerMax: 0, stopLoss: 0, firstMin: 0, firstMax: 0, secondMin: 0, secondMax: 0,
  };
  const { triggerMin, triggerMax, stopLoss, firstMin, firstMax, secondMin, secondMax } = fillThresholds(scenario);
  assert.deepEqual([triggerMin, triggerMax, stopLoss, firstMin, firstMax, secondMin, secondMax], [462, 470, 450, 485.5, 490, 1005.5, 1005.5]);
  assert.equal(fillThresholds({ ...scenario, stopLossText: "跌幅 10%" }).stopLoss, 0);
});

test("recompute auto thresholds after text changes and preserve explicit overrides", () => {
  const scenario: Scenario = {
    title: "", actionType: "buy", ideal: true, action: "", condition: "", position: "", buyRange: "105-112",
    stopLossText: "100元", firstTargetText: "", secondTargetText: "", notes: "",
    triggerMin: 0, triggerMax: 0, stopLoss: 0, firstMin: 0, firstMax: 0, secondMin: 0, secondMax: 0,
    manualThresholds: [],
  };
  const auto = fillThresholds(scenario);
  assert.equal(auto.stopLoss, 100);
  const edited = fillThresholds({ ...auto, stopLossText: "80元", buyRange: "84–92元" });
  assert.deepEqual([edited.stopLoss, edited.triggerMin, edited.triggerMax], [80, 84, 92]);
  const manual = fillThresholds({ ...edited, stopLossText: "60元", stopLoss: 0, manualThresholds: ["stopLoss"] });
  assert.equal(manual.stopLoss, 0);
  assert.equal(fillThresholds({ ...edited, stopLossText: "" }).stopLoss, 0);
  assert.deepEqual(legacyThresholdOverrides({ ...auto, stopLoss: 102 }), ["stopLoss"]);
});

test("stale quotes value positions without replaying yesterday's price movement", () => {
  const records = [sample(1, "buy", 10, 100, 0, "2026-12-01"), sample(2, "buy", 10, 50, 0, today)];
  const quote = { price: 11, previousClose: 10, tradingDate: "2026-12-01" } as Quote;
  const stale = calculateFifo(records, { [key]: quote }, today).currencies.get("CNY")!;
  assert.equal(stale.value, 1650);
  assert.equal(stale.dayFloating, 0);
  const current = calculateFifo(records, { [key]: { ...quote, tradingDate: today } }, today).currencies.get("CNY")!;
  assert.equal(current.dayFloating, 150);
});

test("US quote time is translated to a Beijing journal day in winter and summer", () => {
  const us = "US:stock:AAPL";
  for (const [exchangeDay, journalDay, beforeMidnight, afterMidnight] of [
    ["2026-12-01", "2026-12-02", "10:59:59", "11:00:00"],
    ["2026-07-01", "2026-07-02", "11:59:59", "12:00:00"],
  ]) {
    const trade = { ...sample(1, "buy", 10, 100, 0, exchangeDay), instrumentKey: us,
      instrument: { market: "US", kind: "stock", symbol: "AAPL", name: "Apple" } };
    const quote = { market: "US", price: 11, previousClose: 10, tradingDate: exchangeDay } as Quote;
    assert.equal(calculateFifo([trade], { [us]: { ...quote, time: beforeMidnight } }, journalDay).currencies.get("USD")?.dayFloating, 0);
    assert.equal(calculateFifo([trade], { [us]: { ...quote, time: afterMidnight } }, journalDay).currencies.get("USD")?.dayFloating, 100);
  }
});
