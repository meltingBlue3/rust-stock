import type { Instrument, Quote } from "./types.ts";

export type Tab = "journal" | "plans";
export const tradeTabs: Record<Tab, string> = { journal: "手工交易日志", plans: "操作计划与盘中提醒" };
export type Direction = "buy" | "sell";
export type TradeInput = {
  id: number | null; instrumentKey: string; direction: Direction; price: number; quantity: number; fee: number;
  tradingTime: string; stopLoss: number; takeProfit: number; reason: string; notes: string; executionId?: string;
};
export type TradeRow = TradeInput & { id: number; instrument: Instrument; closePrice: number | null };
export type Receipt = { total: number; imported: number; skipped: number; failed: number; errors: string[] };
export type Journal = { records: TradeRow[]; receipt: Receipt | null; today: string };

export type PlanState = "pending" | "executing" | "completed" | "expired";
export const planStates: Record<PlanState, string> = { pending: "待执行", executing: "执行中", completed: "已完成", expired: "已过期" };
export type PlanChannel = "app" | "feishu" | "dingtalk";
export const planChannels: Record<PlanChannel, string> = { app: "软件内提醒", feishu: "飞书", dingtalk: "钉钉" };
export type PlanAction = "buy" | "wait" | "observe" | "stop_loss";
export const planActions: Record<PlanAction, string> = { buy: "买入", wait: "观望", observe: "观察", stop_loss: "止损" };
export type Rule = "stop_loss" | "trigger" | "first" | "second";
export const ruleLabels: Record<Rule, string> = { stop_loss: "止损预警", trigger: "情景触发", first: "第一目标", second: "第二目标" };
const thresholdKeys = ["triggerMin", "triggerMax", "stopLoss", "firstMin", "firstMax", "secondMin", "secondMax"] as const;
type ThresholdKey = typeof thresholdKeys[number];

export type Scenario = {
  title: string; actionType: PlanAction; ideal: boolean; condition: string; action: string; position: string;
  buyRange: string; stopLossText: string; firstTargetText: string; secondTargetText: string; notes: string;
  triggerMin: number; triggerMax: number; stopLoss: number; firstMin: number; firstMax: number; secondMin: number; secondMax: number;
  manualThresholds?: ThresholdKey[];
};
export type PlanDetails = {
  assessment: string; channels: PlanChannel[]; scenarios: Scenario[]; disciplines: { principle: string; description: string }[];
  summary: string; risk: string; notes: string;
};
export type PlanInput = { id: number | null; instrumentKey: string; startDate: string; endDate: string | null;
  status: PlanState; enableAlert: boolean; details: PlanDetails; revision?: number };
export type Plan = Omit<PlanInput, "id" | "instrumentKey"> & {
  id: number; instrument: Instrument; softDeleted: boolean; revision: number;
  rules?: Record<number, { insideTrigger: boolean; stopAt: number | null; firstDate: string | null; secondDate: string | null }>;
};
export type PlanEvent = { id: number; planId: number; scenario: number; title: string; rule: Rule; price: number; triggeredAt: number };
export type PlanStatus = { active: number; triggered: number; unread: PlanEvent[]; today: string; feishu: boolean; dingtalk: boolean };
export type PlanSnapshot = { plans: Plan[]; status: PlanStatus };

export type ReferenceLine = { title: string; price: number; color: string };
export type Jump = { instrument: Instrument; from: Tab; lines: ReferenceLine[]; timeshare?: boolean };
export type TradeSeed = { instrument: Instrument; price?: number; stopLoss?: number; takeProfit?: number; reason?: string; direction?: Direction };
export type Editor = { type: "trade"; seed?: TradeSeed; record?: TradeRow } | { type: "plan"; instrument?: Instrument; plan?: Plan };

export const numeric = new Intl.NumberFormat("zh-CN", { minimumFractionDigits: 2, maximumFractionDigits: 2 });
export const signed = (v: number) => (v > 0 ? "+" : "") + numeric.format(v);
export const tone = (v: number) => v > 0 ? "up" : v < 0 ? "down" : "";
export function beijingDateTime() {
  const parts = new Intl.DateTimeFormat("sv-SE", { timeZone: "Asia/Shanghai", dateStyle: "short", timeStyle: "medium" }).format(new Date());
  return parts.replace(" ", "T");
}
export function effectivePrice(quote?: Quote) {
  const value = [quote?.price, quote?.asks?.[0]?.price, quote?.bids?.[0]?.price].find((price) => price != null && price > 0);
  return value ?? null;
}
export function referenceLines(title: string, values: { cost?: number; entry?: number; stopLoss?: number; takeProfit?: number; scenario?: Scenario }): ReferenceLine[] {
  const { cost, entry, stopLoss, takeProfit, scenario } = values;
  const result: ReferenceLine[] = [];
  const add = (label: string, color: string, price?: number) => {
    if (price && price > 0) result.push({ title: title + label, color, price });
  };
  add("成本", "#1756a5", cost);
  add("建仓", "#6d54a0", entry);
  add("止损", "#c82534", stopLoss || scenario?.stopLoss);
  add("止盈", "#077b52", takeProfit);
  if (scenario) {
    add("触发下限", "#1756a5", scenario.triggerMin);
    if (scenario.triggerMax !== scenario.triggerMin) add("触发上限", "#1756a5", scenario.triggerMax);
    add("目标1", "#a96910", scenario.firstMin);
    add("目标2", "#077b52", scenario.secondMin);
  }
  return result;
}

export function bestScenario(plan: Plan, price: number | null) {
  const scenarios = plan.details.scenarios;
  const ideal = scenarios.find((scenario) => scenario.ideal);
  return ideal ?? scenarios.find((s) => price !== null && s.triggerMin > 0 && price >= s.triggerMin && price <= s.triggerMax) ?? scenarios[0];
}

const priceMatch = /(?<![\d.,])(?:\d{1,3}(?:,\d{3})+|\d+)(?:\.\d+)?(?![\d.,])\s*(?![ \t]*%)/g;
function derivedThresholds(s: Scenario): Record<ThresholdKey, number> {
  const prices = (text: string) => [...text.matchAll(priceMatch)].map((m) => Number(m[0].replace(/,/g, ""))).filter((value) => value > 0);
  const range = (text: string) => {
    const [first = 0, second = 0] = prices(text);
    return second ? [Math.min(first, second), Math.max(first, second)] : [first, first];
  };
  const [triggerMin, triggerMax] = range(s.buyRange.trim() || s.condition);
  const [firstMin, firstMax] = range(s.firstTargetText);
  const [secondMin, secondMax] = range(s.secondTargetText);
  return { triggerMin, triggerMax, stopLoss: prices(s.stopLossText)[0] ?? 0, firstMin, firstMax, secondMin, secondMax };
}

export function legacyThresholdOverrides(s: Scenario): ThresholdKey[] {
  const inferred = derivedThresholds(s);
  return thresholdKeys.filter((key) => s[key] !== 0 && s[key] !== inferred[key]);
}

export function fillThresholds(s: Scenario): Scenario {
  const derived = derivedThresholds(s);
  const manual = s.manualThresholds ?? thresholdKeys.filter((key) => s[key] !== 0);
  for (const key of manual) derived[key] = s[key];
  return { ...s, ...derived };
}
