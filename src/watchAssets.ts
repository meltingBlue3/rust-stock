import type { Instrument, PriceAlert, Quote } from "./types.ts";
import { instrumentCurrency, instrumentKey, type QuotesStore } from "./quotes.ts";
import { effectivePrice } from "./trading.ts";

export type LabelKind = "group" | "concept";
export type Label = { id: number; kind: LabelKind; name: string; sortOrder: number };
export type Holding = {
  costPrice: number; shares: number; entryPrice: number; takeProfit: number; stopLoss: number; sortOrder: number;
  changeAlert: number; priceAlert: number; priceBelow: boolean;
};
export type Asset = Holding & { key: string; labels: number[] };
export type WatchAssets = { labels: Label[]; assets: Asset[]; alerts: PriceAlert[] };
export type WatchChange =
  | { type: "holding"; key: string; holding: Holding; updateChangeAlert: boolean; updatePriceAlert: boolean }
  | { type: "reorder"; keys: string[] }
  | { type: "save_label"; id?: number; kind: LabelKind; name: string; sortOrder: number; attach?: string }
  | { type: "delete_label"; id: number }
  | { type: "move_label"; id: number; offset: -1 | 1 }
  | { type: "assign_label"; keys: string[]; id: number; checked: boolean };
export type WatchDialog =
  | { type: "holding"; stock: Instrument }
  | { type: "management"; kind: LabelKind }
  | { type: "membership"; stock: Instrument; kind: LabelKind }
  | { type: "overview" };
export type ChangeWatch = (change: WatchChange) => Promise<void>;

export function calculateHolding(asset?: Holding, quote?: Quote | null) {
  const mark = effectivePrice(quote ?? undefined);
  const cost = asset && asset.costPrice > 0 && asset.shares > 0 ? asset.costPrice * asset.shares : null;
  const value = mark != null && asset && asset.shares > 0 ? mark * asset.shares : null;
  const pnl = cost !== null && value !== null ? value - cost : null;
  return { mark, cost, value, pnl, rate: pnl !== null && cost ? pnl / cost * 100 : null };
}

export function holdingsSummary(stocks: Instrument[], assets: Map<string, Asset>, quotes: QuotesStore) {
  const result = new Map<string, { count: number; cost: number; markedCost: number; pnl: number; marked: number }>();
  for (const stock of stocks) {
    const key = instrumentKey(stock);
    const { cost, pnl } = calculateHolding(assets.get(key), quotes.byKey[key]?.quote);
    if (cost === null) continue;
    const currency = instrumentCurrency(stock) || "CNY";
    const summary = result.get(currency) ?? { count: 0, cost: 0, markedCost: 0, pnl: 0, marked: 0 };
    summary.count++;
    summary.cost += cost;
    if (pnl !== null) { summary.marked++; summary.pnl += pnl; summary.markedCost += cost; }
    result.set(currency, summary);
  }
  return result;
}
