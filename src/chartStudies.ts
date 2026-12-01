import type { DailyBar, Instrument, PeriodCode } from "./types.ts";
import { formatPrice, isMinutePeriod } from "./kline.ts";

export type SignalKind = "buy" | "sell" | "tema-buy" | "tema-sell";
export type SignalRules = { sensitivity: 4 | 6 | 7; mode: "score" | "any" | "all"; routes: string[] };
export type SignalChannels = { local: boolean; feishu: string; feishuSecret: string; dingtalk: string; mentionAll: boolean };
export type SignalSettings = { enabled: boolean; interval: number; sound: boolean; voice: boolean; chartSound: boolean; tema: boolean; defaultPeriods: PeriodCode[]; rules: SignalRules; channels: SignalChannels };
export type SignalStatus = { state: "scanning" | "running" | "idle" | "empty" | "disabled" | "error"; done: number; total: number; warnings: Record<string, string> };
export type SignalPool = { instrument: Instrument; periods: PeriodCode[]; watched: boolean };
export type SignalSnapshot = { settings: SignalSettings; pool: SignalPool[]; status: SignalStatus; recent: SignalEvent[] };
export type ChartSignal = { time: string; kind: SignalKind; score: number; maximum: number; reasons: string[]; price: number; markerPrice: number };
export type ChartHighlight = { id: string; time: string; signal?: ChartSignal; massEnd?: string };
export type SignalEvent = {
  id: number; instrumentKey: string; name: string; period: PeriodCode; periodLabel: string; signal: ChartSignal;
  triggeredAt: number; barEpoch: number; mode: string; origin: string; source: string; industry: string; concepts: string; delivery: string;
};
export type Annotation = { index: number; study: string; label: string; bullish: boolean; state: "warning" | "confirm" | "invalid"; from: number | null };
export type ChartAnalysis = { signals: ChartSignal[]; lines: Record<string, (number | null)[]>; annotations: Annotation[]; smiZone: number[]; massZone: boolean[] };

export const signalLabels: Record<SignalKind, string> = { buy: "买点", sell: "卖点", "tema-buy": "T确买", "tema-sell": "T确卖" };
export const signalColors: Record<SignalKind, string> = { buy: "#c82534", sell: "#077b52", "tema-buy": "#d97706", "tema-sell": "#0e6973" };
export const monitorPeriods: PeriodCode[] = ["1", "5", "15", "30", "60", "101", "102"];
export const defaultRules: SignalRules = { sensitivity: 6, mode: "score", routes: [] };
export const resonanceScore = (period: PeriodCode, sensitivity: SignalRules["sensitivity"]) =>
  period === "101" || period === "102" ? `${Math.round(sensitivity * 19 / 15)}/19` : `${sensitivity}/15`;

export const routeGroups = [
  { label: "震荡", routes: [["rsiCross", "RSI"], ["kdjCross", "KDJ"], ["cciCross", "CCI"]] },
  { label: "动量", routes: [["macdCross", "MACD"], ["temaSlope", "TEMA"], ["trixSlope", "TRIX"], ["adxSlope", "ADX"]] },
  { label: "量价", routes: [["vwapCross", "VWAP"], ["volSpike", "放量"], ["mfiCross", "MFI"], ["cmfZero", "CMF"]] },
  { label: "趋势", routes: [["donBreak", "Donchian"], ["stFlip", "Supertrend"], ["bbiCross", "BBI"]] },
  { label: "摆动区", routes: [["smiZone", "SMI区域"]] },
];

export const studyGroups = [
  { label: "主图叠加与形态", items: [
    ["ma", "MA均线", "5 / 20 根简单移动平均"], ["boll", "BOLL", "20 根均线 ± 2 倍标准差"],
    ["bbi", "BBI多空", "3、6、12、24 根均线平均"], ["limit", "涨跌停线", "分钟 K 和日 K 按上一交易日收盘价估算"],
    ["vpvr", "VPVR分布", "可视区间成交量分布及 POC"], ["td", "神奇九转", "连续与前四根收盘价同向比较"],
    ["divergence", "自动背离", "枢轴确认后标注价格和指标背离"], ["smi", "SMI区域", "滚动 P20 / P80 低高位区域"],
    ["mass", "MASS预警", "MASS 越过 27 后监看回落至 26.5"], ["ema", "EMA", "21 根指数移动平均"],
    ["supertrend", "Supertrend", "ATR(10) × 3 的方向带"], ["chip", "筹码峰", "已加载 K 线的成交成本分布估算"],
  ] },
  { label: "信号标注", items: [
    ["signal", "买卖点", "15 路共振，日 K 和周 K 增加 4 路"], ["tema", "TEMA转折", "TEMA 标准化斜率温和穿越零轴"],
    ["falseBreak", "假突破", "突破前 20 根极值后的反向收复"], ["rsiSwing", "RSI摆动", "RSI 超买超卖后的摆动确认"],
    ["exhaustion", "衰竭量", "趋势末端放量反转，预警/确认/失效"], ["double", "双底/双顶", "延迟确认第二枢轴，等待颈线突破"],
    ["patterns", "K线形态", "星形态、吞没、锤头、三兵等"], ["smc", "SMC结构", "摆动枢轴突破 BOS 与结构转向 CHoCH"],
  ] },
  { label: "副图指标", items: [
    ["volume", "成交量", "每根 K 线的成交量"], ["macd", "MACD", "DIF、DEA 及差值"],
    ["kdj", "KDJ", "K(9)、D(3)、J"], ["rsi", "RSI", "14 根相对强弱指数"],
    ["weis", "威斯波浪", "5% 反转阈值的方向累积量"], ["bias", "BIAS乖离", "相对 MA6 的偏离百分比"],
    ["profit", "获利盘%", "需要有换手率的日 K 样本"], ["mtf", "多周期分", "日 K 与已收盘周 K 各占 50%"],
  ] },
];

export type Anchor = { time: string; price: number };
export type Drawing = { id: number; period: PeriodCode; tool: Tool; anchors: Anchor[]; savedAt: number };
export const drawingTools = {
  cursor: ["光标", 0], measure: ["测量画框", 2], impulse5: ["5浪", 6], predict3: ["3浪预测", 4],
  trend: ["趋势线", 2], ray: ["射线", 2], horizontal: ["水平线", 1], vertical: ["垂直线", 1], cross: ["十字线", 1],
  retracement: ["斐波那契回撤", 2], extension: ["斐波那契扩展", 3], channel: ["斐波那契通道", 3], circle: ["斐波那契圆", 2],
  long: ["多头位置", 2], short: ["空头位置", 2], forecast: ["价格预测", 3], gann: ["江恩扇", 2],
} as const;
export type Tool = keyof typeof drawingTools;
export const drawingGroups: { label: string; tools: Tool[] }[] = [
  { label: "线型", tools: ["trend", "ray", "horizontal", "vertical", "cross"] },
  { label: "斐波那契", tools: ["retracement", "extension", "channel", "circle"] },
  { label: "预测与位置", tools: ["long", "short", "forecast", "gann"] },
];

type TradingDay = { date: string; open: number; high: number; low: number; close: number };

function mainBoardLimit(days: TradingDay[], name: string) {
  const cents = (price: number) => Math.round(price * 100);
  const evidence: { excursion: number; hitSt: boolean; ordinary: boolean }[] = [];
  for (let i = 1; i < days.length; i += 1) {
    const previous = days[i - 1].close;
    const { open, high, low } = days[i];
    if (!Number.isFinite(previous) || previous < 2 || Math.abs(open / previous - 1) > 0.12) continue;
    const excursion = Math.max((high - previous) / previous, (previous - low) / previous);
    if (!Number.isFinite(excursion) || excursion <= 0) continue;
    const hitSt = cents(high) === cents(previous * 1.05) || cents(low) === cents(previous * 0.95);
    const ordinary = !hitSt && ((excursion > 0.056 && excursion <= 0.12) ||
      cents(high) === cents(previous * 1.1) || cents(low) === cents(previous * 0.9));
    evidence.push({ excursion, hitSt, ordinary });
  }
  const recent = evidence.slice(-10).reverse().find((day) => day.ordinary || day.hitSt);
  if (/^S?ST/i.test(name.replace(/[\s*]/g, ""))) return recent?.ordinary ? 0.1 : 0.05;
  if (name.trim()) return 0.1;
  const maxExcursion = evidence.reduce((max, day) => Math.max(max, day.excursion), 0);
  const stDays = evidence.filter((day) => day.hitSt).length;
  return recent?.hitSt || (evidence.length >= 20 && maxExcursion >= 0.02 &&
    maxExcursion <= 0.056 && stDays >= 2) ? 0.05 : 0.1;
}

export function currentPriceLimits(bars: DailyBar[], period: PeriodCode, instrumentKey?: string, stockName = "") {
  const match = /^(SH|SZ|BJ):stock:(\d{6})$/.exec(instrumentKey ?? "");
  if (!match || (period !== "101" && !isMinutePeriod(period))) return null;
  const days: TradingDay[] = [];
  for (const bar of bars) {
    const date = bar.tradingDate.slice(0, 10);
    const last = days[days.length - 1];
    if (last?.date === date) {
      last.high = Math.max(last.high, bar.high);
      last.low = Math.min(last.low, bar.low);
      last.close = bar.close;
    } else {
      days.push({ date, open: bar.open, high: bar.high, low: bar.low, close: bar.close });
    }
  }
  const previousClose = days[days.length - 2]?.close;
  if (previousClose === undefined || !Number.isFinite(previousClose) || previousClose <= 0) return null;
  const [, market, symbol] = match;
  const rate = market === "BJ" ? 0.3 : /^(30|68)/.test(symbol) ? 0.2 : mainBoardLimit(days, stockName);
  return {
    previousClose,
    rate,
    up: Math.round(previousClose * (1 + rate) * 100) / 100,
    down: Math.round(previousClose * (1 - rate) * 100) / 100,
  };
}

const cstDate = new Intl.DateTimeFormat("en-CA", { timeZone: "Asia/Shanghai", year: "numeric", month: "2-digit", day: "2-digit" });
const cstTime = new Intl.DateTimeFormat("en-GB", { timeZone: "Asia/Shanghai", dateStyle: "short", timeStyle: "medium", hourCycle: "h23" });
export const todayCst = () => cstDate.format(Date.now());
export const formatCst = (epoch: number) => cstTime.format(epoch * 1000);
export function signalPrice(price: number) {
  return formatPrice(price, price < 0.1 ? 6 : price < 10 ? 4 : 2);
}

export function barTimeInTimezone(epoch: number, timezone: string) {
  const date = new Intl.DateTimeFormat("en-CA", {
    timeZone: timezone,
    year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", hourCycle: "h23",
  });
  const parts = Object.fromEntries(date.formatToParts(epoch * 1000).map(({ type, value }) => [type, value]));
  return `${parts.year}-${parts.month}-${parts.day} ${parts.hour}:${parts.minute}`;
}
export function dayEpoch(day: string, end = false) {
  return Math.floor(Date.parse(`${day}T${end ? "23:59:59" : "00:00:00"}+08:00`) / 1000);
}
