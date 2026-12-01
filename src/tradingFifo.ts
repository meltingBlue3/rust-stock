import { effectivePrice, type TradeRow } from "./trading.ts";
import type { Quote } from "./types.ts";
import { instrumentCurrency } from "./quotes.ts";

type Stats = {
  symbols: Set<string>; cost: number; value: number; buy: number; sell: number; soldCost: number; fees: number;
  dayBuy: number; daySell: number; dayRealized: number; dayFloating: number; dayBuyFee: number; daySoldCost: number;
  pnl: number; returnPct: number; dayPnl: number; dayReturnPct: number; unpriced: number;
};
type Lot = { record: TradeRow; remaining: number };
export type RowResult = { close: number | null; remaining: number; effective: number; fee: number; cost: number; pnl: number | null; returnPct: number | null };
type Book = { lots: Lot[]; next: number };
const rate = (value: number | null, cost: number) => value === null ? null : cost > 0 ? value / cost * 100 : 0;
const empty = (): Stats => ({
  symbols: new Set(), cost: 0, value: 0, buy: 0, sell: 0, soldCost: 0, fees: 0, dayBuy: 0, daySell: 0,
  dayRealized: 0, dayFloating: 0, dayBuyFee: 0, daySoldCost: 0, pnl: 0, returnPct: 0, dayPnl: 0, dayReturnPct: 0, unpriced: 0,
});

const easternOffset = new Intl.DateTimeFormat("en", {
  timeZone: "America/New_York", timeZoneName: "shortOffset", hour: "numeric",
});
const hourMs = 60 * 60 * 1000;

function quoteMatchesBeijingDay(quote: Quote | undefined, today: string) {
  if (!quote?.tradingDate) return false;
  if (quote.market !== "US") return quote.tradingDate === today;
  if (!quote.time) return false;

  // US quotes are stamped in New York. The journal rolls over at midnight in Beijing.
  const wallClock = new Date(quote.tradingDate + "T" + quote.time + "Z");
  if (!Number.isFinite(wallClock.getTime())) return false;
  const offset = easternOffset.formatToParts(wallClock).find((part) => part.type === "timeZoneName");
  if (!offset) return false;
  const beijing = new Date(wallClock.getTime() + (8 - Number(offset.value.slice(3))) * hourMs);
  return beijing.toISOString().slice(0, 10) === today;
}

export function calculateFifo(records: TradeRow[], quotes: Record<string, Quote>, today: string) {
  const currencies = new Map<string, Stats>();
  const books = new Map<string, Book>();
  const rows = new Map<number, RowResult>();
  const settlements: TradeRow[] = [];
  const positions: (Lot & { mark: number | null; fee: number; pnl: number | null })[] = [];
  const ledger = [...records].sort((a, b) => a.tradingTime.localeCompare(b.tradingTime) || a.id - b.id);
  for (const record of ledger) {
    const { instrumentKey: key, price, fee, quantity } = record;
    const currency = instrumentCurrency(record.instrument) || "CNY";
    let stats = currencies.get(currency);
    if (!stats) { stats = empty(); currencies.set(currency, stats); }
    let book = books.get(key);
    if (!book) { book = { lots: [], next: 0 }; books.set(key, book); }
    const day = record.tradingTime.slice(0, 10);
    const mark = effectivePrice(quotes[key]);
    const close = day < today ? record.closePrice : mark;
    if (record.direction === "buy") {
      book.lots.push({ record, remaining: quantity });
      stats.buy += price * quantity;
      stats.fees += fee;
      if (day === today) {
        stats.dayBuy += price * quantity;
        stats.dayBuyFee += fee;
      }
      continue;
    }
    let pending = quantity;
    let cost = 0;
    while (pending > 0 && book.next < book.lots.length) {
      const lot = book.lots[book.next];
      const used = Math.min(pending, lot.remaining);
      cost += used * lot.record.price;
      pending -= used;
      lot.remaining -= used;
      if (lot.remaining === 0) book.next++;
    }
    const effective = quantity - pending;
    const effectiveFee = effective > 0 ? fee : 0;
    const revenue = effective * price;
    const pnl = revenue - cost - effectiveFee;
    rows.set(record.id, { close, remaining: 0, effective, fee: effectiveFee, cost, pnl, returnPct: rate(pnl, cost) });
    if (effective > 0) settlements.push(record);
    stats.sell += revenue;
    stats.soldCost += cost;
    stats.fees += effectiveFee;
    if (day === today) {
      stats.daySell += revenue;
      stats.daySoldCost += cost;
      stats.dayRealized += pnl;
    }
  }

  for (const [key, book] of books) {
    const quote = quotes[key];
    const mark = effectivePrice(quote);
    const dayMark = quoteMatchesBeijingDay(quote, today) ? mark : null;
    for (const lot of book.lots) {
      const { record, remaining } = lot;
      const day = record.tradingTime.slice(0, 10);
      const close = day < today ? record.closePrice : mark;
      const fee = record.fee * remaining / record.quantity;
      const cost = record.price * remaining;
      const pnl = remaining === 0 ? 0 : close === null ? null : (close - record.price) * remaining - fee;
      rows.set(record.id, { close, remaining, effective: record.quantity, fee, cost, pnl, returnPct: rate(pnl, cost) });
      if (!remaining) continue;
      const currency = instrumentCurrency(record.instrument) || "CNY";
      const stats = currencies.get(currency)!;
      stats.symbols.add(key);
      stats.cost += cost;
      // Use the last quote, then the recorded close, then lot cost for an unpriced holding.
      const valuation = mark ?? record.closePrice;
      if (valuation === null) stats.unpriced++;
      stats.value += (valuation ?? record.price) * remaining;
      if (dayMark !== null) {
        if (day === today) stats.dayFloating += (dayMark - record.price) * remaining;
        else if (day < today && quote.previousClose && quote.previousClose > 0) stats.dayFloating += (dayMark - quote.previousClose) * remaining;
      }
      positions.push({ ...lot, mark: valuation, fee, pnl: valuation === null ? null : (valuation - record.price) * remaining - fee });
    }
  }

  if (!currencies.size) currencies.set("CNY", empty());
  for (const stats of currencies.values()) {
    stats.pnl = stats.sell - stats.soldCost + stats.value - stats.cost - stats.fees;
    stats.returnPct = rate(stats.pnl, stats.cost + stats.soldCost || stats.buy) ?? 0;
    stats.dayPnl = stats.dayRealized + stats.dayFloating - stats.dayBuyFee;
    stats.dayReturnPct = rate(stats.dayPnl, stats.dayBuy + stats.daySoldCost) ?? 0;
  }
  return { currencies, rows, positions, settlements: settlements.slice(-12).reverse() };
}
