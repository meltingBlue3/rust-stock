import { Activity, lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { eventKey, tone, type EventRow, type ResearchTab, type TdxStatus } from "./research.ts";
import { stockKey, type ChartTarget, type Stock } from "./scan.ts";
import { effectivePrice, referenceLines, ruleLabels, tradeTabs, type Editor, type Jump, type Tab } from "./trading.ts";
import { calculateHolding, holdingsSummary, type WatchAssets, type WatchChange, type WatchDialog } from "./watchAssets.ts";
import { HoldingStrip, WatchAssetDialogs, WatchBadges, WatchMenu } from "./components/trading/WatchAssets.tsx";
import { NumberCell } from "./components/trading/shared.tsx";
import { useOperationPlans } from "./components/trading/useOperationPlans.ts";

import {
  AlertModal,
  type CreateAlertPayload,
} from "./components/AlertModal.tsx";
import { CloseConfirmModal } from "./components/CloseConfirmModal.tsx";
import { DailyKlineChart } from "./components/DailyKlineChart.tsx";
import { TimesharePanel } from "./components/TimesharePanel.tsx";
import { AuctionPanel } from "./components/AuctionPanel.tsx";
import type { SignalTab } from "./components/SignalMonitorDrawer.tsx";
import { useSignalMonitor } from "./components/useSignalMonitor.ts";
import { signalColors, signalLabels, signalPrice, type SignalEvent } from "./chartStudies.ts";
import "./components/Phase4C.css";
import {
  DEFAULT_PAGE_LIMIT,
  applyEarlierKlineSuccess,
  applyInitialKlineFailure,
  applyInitialKlineSuccess,
  applyLiveKlineSuccess,
  beginInitialKlineRequest,
  beginStockSwitchKlineRequest,
  computeNextBeforeCursor,
  computeSourceSwitchReloadLimit,
  createEmptyKlineState,
  defaultLimitForPeriod,
  directionClass,
  formatAdjustLabel,
  formatPeriodLabel,
  formatPrice,
  formatSignedPercent,
  formatSignedPrice,
  isMinutePeriod,
  type KlineViewState,
} from "./kline.ts";
import {
  QUICK_INDEXES,
  WATCHLIST_FILTERS,
  alertPriceDecimals,
  createEmptyQuotesStore,
  formatAlertRuleThreshold,
  formatExtendedHoursSummary,
  formatMoneyPrice,
  formatProvenanceTimezoneShort,
  formatTimezoneLabel,
  instrumentCurrency,
  instrumentDefaultAdjust,
  instrumentDisplayCode,
  instrumentHasOrderbook,
  instrumentHidesAdjust,
  instrumentKey,
  instrumentPriceDecimals,
  marketBadgeInfo,
  markQuotesRefreshError,
  matchesWatchlistFilter,
  mergeQuoteBatch,
  mergeQuoteSingle,
  selectMarketSessionForInstrument,
  type QuotesStore,
  type WatchlistFilter,
} from "./quotes.ts";
import type {
  Adjust,
  AlertEvent,
  AllMarketSessions,
  ChartViewMode,
  DailyKLinePage,
  FocusAlertPayload,
  Instrument,
  PeriodCode,
  PriceAlert,
  Quote,
  QuotesRefreshErrorPayload,
  QuotesUpdatedPayload,
  TickBundle,
  TickTierFilter,
  TimeshareBundle,
  TimeshareMode,
  Workspace,
} from "./types.ts";
import {
  applyTicksFailure,
  applyTicksSuccess,
  applyTimeshareFailure,
  applyTimeshareSuccess,
  beginTicksRequest,
  beginTimeshareRequest,
  createEmptyTimeshareState,
  daysForTimeshareMode,
  resetTimeshareForStockSwitch,
  type TimeshareViewState,
} from "./timeshare.ts";
import "./App.css";
import "./components/ResearchWorkbench.css";
import "./components/Phase4E.css";

const FundWorkbench = lazy(() => import("./components/FundWorkbench.tsx"));
const MarketBoard = lazy(() => import("./components/MarketBoard.tsx"));
const ResearchWorkbench = lazy(() => import("./components/ResearchWorkbench.tsx"));
const ScanWorkbench = lazy(() => import("./components/ScanWorkbench.tsx"));
const TradingWorkbench = lazy(() => import("./components/TradingWorkbench.tsx"));
const TradingEditors = lazy(() => import("./components/trading/Editors.tsx"));
const SignalMonitorDrawer = lazy(() => import("./components/SignalMonitorDrawer.tsx").then((module) => ({ default: module.SignalMonitorDrawer })));

const quantityFormat = new Intl.NumberFormat("zh-CN");
const levelNames = ["一", "二", "三", "四", "五"];

function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

function nowTimeString(): string {
  const now = new Date();
  const hh = String(now.getHours()).padStart(2, "0");
  const mm = String(now.getMinutes()).padStart(2, "0");
  const ss = String(now.getSeconds()).padStart(2, "0");
  return `${hh}:${mm}:${ss}`;
}

function OrderBookPopover({
  quote,
  priceDecimals,
  onClose,
}: {
  quote: Quote;
  priceDecimals: number;
  onClose: () => void;
}) {
  const asksReversed = [...quote.asks]
    .map((level, index) => ({ level, index }))
    .reverse();
  const maxLots = Math.max(
    ...quote.asks.map((level) => level.lots ?? 0),
    ...quote.bids.map((level) => level.lots ?? 0),
    1,
  );
  const priceDirection = (price: number | null) =>
    price !== null && quote.previousClose !== null
      ? directionClass(price - quote.previousClose)
      : "flat";

  return (
    <div className="orderbook-popover open" role="region" aria-label="五档盘口">
      <div className="ob-header">
        <span>五档盘口 · {quote.source}</span>
        <button
          type="button"
          className="ob-close-btn"
          aria-label="关闭五档盘口"
          onClick={onClose}
        >
          ×
        </button>
      </div>
      <table className="ob-grid">
        <thead>
          <tr>
            <th scope="col">档位</th>
            <th scope="col">价格</th>
            <th scope="col">手数</th>
          </tr>
        </thead>
        <tbody>
          {asksReversed.map(({ level, index }) => {
            const widthPct =
              level.lots !== null ? Math.round((level.lots / maxLots) * 78) : 0;
            return (
              <tr key={`ask-${index}`}>
                <td>卖{levelNames[index]}</td>
                <td className={`num price-cell ${priceDirection(level.price)}`}>
                  {formatPrice(level.price, priceDecimals)}
                </td>
                <td className="num ob-bar-cell">
                  <span
                    className="ob-bar-bg ask"
                    style={{ width: `${widthPct}%` }}
                  />
                  <span className="ob-lots">
                    {level.lots === null
                      ? "—"
                      : quantityFormat.format(level.lots)}
                  </span>
                </td>
              </tr>
            );
          })}
          <tr className="ob-split-row">
            <td colSpan={3}>
              现价{" "}
              <strong className={`num ${directionClass(quote.change)}`}>
                {formatPrice(quote.price, priceDecimals)}
              </strong>{" "}
              · 昨收{" "}
              <span className="num">
                {formatPrice(quote.previousClose, priceDecimals)}
              </span>
            </td>
          </tr>
          {quote.bids.map((level, index) => {
            const widthPct =
              level.lots !== null ? Math.round((level.lots / maxLots) * 78) : 0;
            return (
              <tr key={`bid-${index}`}>
                <td>买{levelNames[index]}</td>
                <td className={`num price-cell ${priceDirection(level.price)}`}>
                  {formatPrice(level.price, priceDecimals)}
                </td>
                <td className="num ob-bar-cell">
                  <span
                    className="ob-bar-bg bid"
                    style={{ width: `${widthPct}%` }}
                  />
                  <span className="ob-lots">
                    {level.lots === null
                      ? "—"
                      : quantityFormat.format(level.lots)}
                  </span>
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

function App() {
  const [mode, setWorkbenchMode] = useState<"stock" | "fund" | "board" | "research" | "scan" | "trading">("stock");
  const [tradingOpened, setTradingOpened] = useState(false);
  const [tradingTab, setTradingTab] = useState<Tab>("journal");
  const [tradingEditor, setTradingEditor] = useState<Editor | null>(null);
  const [journalVersion, setJournalVersion] = useState(0);
  const [planDetail, setPlanDetail] = useState<number | null>(null);
  const [tradeJump, setTradeJump] = useState<Jump | null>(null);
  const [scanOpened, setScanOpened] = useState(false);
  const [scanProgress, setScanProgress] = useState<number | null>(null);
  const [scanReturn, setScanReturn] = useState<string | null>(null);
  const [scanFocus, setScanFocus] = useState<(ChartTarget & { instrumentKey: string; id: number }) | null>(null);
  const [scanNavigationError, setScanNavigationError] = useState("");
  const [fundOpened, setFundOpened] = useState(false);
  const [boardOpened, setBoardOpened] = useState(false);
  const [boardContext, setBoardContext] = useState<string | null>(null);
  const [researchOpened, setResearchOpened] = useState(false);
  const [researchTab, setSelectedResearchTab] = useState<ResearchTab>("news");
  const [researchContext, setResearchContext] = useState<string | null>(null);
  const [researchNavigationError, setResearchNavigationError] = useState("");
  const researchNavigationSeq = useRef(0);
  const cancelScanNavigation = useCallback(() => {
    researchNavigationSeq.current += 1;
    setScanNavigationError("");
  }, []);
  const [signalJumpError, setSignalJumpError] = useState("");
  const signalNavigationSeq = useRef(0);
  const cancelSignalNavigation = useCallback(() => {
    signalNavigationSeq.current += 1;
    setSignalJumpError("");
  }, []);
  const setMode = useCallback((next: typeof mode) => {
    researchNavigationSeq.current += 1;
    cancelSignalNavigation();
    setResearchNavigationError("");
    setWorkbenchMode(next);
  }, [cancelSignalNavigation]);
  function setResearchTab(next: ResearchTab) {
    researchNavigationSeq.current += 1;
    setResearchNavigationError("");
    setSelectedResearchTab(next);
  }
  const [tdxStatus, setTdxStatus] = useState<TdxStatus>();
  const [tdxStatusError, setTdxStatusError] = useState("");
  const [tdxToggleBusy, setTdxToggleBusy] = useState(false);
  const [tdxEvents, setTdxEvents] = useState<EventRow[]>([]);
  const [showTdx, setShowTdx] = useState(0);
  const fundSearchInputRef = useRef<HTMLInputElement>(null);
  const [workspaceReady, setWorkspaceReady] = useState(false);
  const [startupError, setStartupError] = useState("");
  const [startupAttempt, setStartupAttempt] = useState(0);

  const [activeInstrument, setActiveInstrument] = useState<Instrument | null>(
    null,
  );
  const [quickIndexOverride, setQuickIndexOverride] =
    useState<Instrument | null>(null);
  const [watchlist, setWatchlist] = useState<Instrument[]>([]);
  const [watchAssets, setWatchAssets] = useState<WatchAssets>();
  const [watchDialog, setWatchDialog] = useState<WatchDialog | null>(null);
  const [watchGroup, setWatchGroup] = useState<number | null>(null);
  const [watchConcept, setWatchConcept] = useState<number | null>(null);
  const [watchSort, setWatchSort] = useState<"manual" | "change" | "pnl">("manual");
  const [watchAssetBusy, setWatchAssetBusy] = useState(false);
  const [watchAssetError, setWatchAssetError] = useState("");
  const assetRequest = useRef(0);
  const dragWatchKey = useRef<string | null>(null);
  const [alerts, setAlerts] = useState<PriceAlert[]>([]);
  const [recentEvents, setRecentEvents] = useState<AlertEvent[]>([]);
  const [allowAfterHoursAlerts, setAllowAfterHoursAlerts] = useState(false);

  const [quotesStore, setQuotesStore] = useState<QuotesStore>(() =>
    createEmptyQuotesStore(),
  );
  const [marketSessions, setMarketSessions] = useState<AllMarketSessions | null>(null);
  const [quoteBusy, setQuoteBusy] = useState(false);
  const [quoteError, setQuoteError] = useState("");
  const [watchBusy, setWatchBusy] = useState<"follow" | "remove" | null>(null);
  const [orderbookOpen, setOrderbookOpen] = useState(false);

  // Search autocomplete state
  const [query, setQuery] = useState("");
  const [searchResults, setSearchResults] = useState<Instrument[]>([]);
  const [searchResultsQuery, setSearchResultsQuery] = useState("");
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchHighlight, setSearchHighlight] = useState(0);
  const [searchError, setSearchError] = useState("");
  const currentSearchResults =
    searchResultsQuery === query.trim() && searchResultsQuery !== ""
      ? searchResults
      : null;

  // Alert & close confirmation modal state
  const [alertModalOpen, setAlertModalOpen] = useState(false);
  const [alertBusy, setAlertBusy] = useState(false);
  const [alertError, setAlertError] = useState("");
  const [alertNotice, setAlertNotice] = useState("");
  const [focusedAlertEventId, setFocusedAlertEventId] = useState<number | null>(
    null,
  );
  const [closeModalOpen, setCloseModalOpen] = useState(false);
  const [closeBusy, setCloseBusy] = useState(false);

  const [chartView, setChartView] = useState<ChartViewMode>("kline");
  const [auctionOpened, setAuctionOpened] = useState(false);
  const [signalTab, setSignalTab] = useState<SignalTab>("pool");
  const [signalFocus, setSignalFocus] = useState<SignalEvent | null>(null);
  const [signalReturn, setSignalReturn] = useState<SignalTab | null>(null);
  const [kline, setKline] = useState<KlineViewState>(() =>
    createEmptyKlineState("qfq"),
  );
  const [timeshare, setTimeshare] = useState<TimeshareViewState>(() =>
    createEmptyTimeshareState(),
  );
  const [watchlistFilter, setWatchlistFilter] =
    useState<WatchlistFilter>("ALL");
  const [watchlistWidth, setWatchlistWidth] = useState(() => window.innerWidth <= 1280 ? 224 : 256);
  const [resizingPane, setResizingPane] = useState(false);

  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const searchWrapRef = useRef<HTMLDivElement | null>(null);
  const orderbookWrapRef = useRef<HTMLDivElement | null>(null);

  // Unified request ownership: `selectionSeqRef` binds quote, K-line, and timeshare/ticks together
  // per active stock selection so superseded slow responses can never cross-wire.
  const selectionSeqRef = useRef(0);
  const searchSubmitSeqRef = useRef(0);
  const quoteReqSeqRef = useRef(0);
  const klineReqSeqRef = useRef(0);
  const timeshareReqSeqRef = useRef(0);
  const ticksReqSeqRef = useRef(0);
  const chartViewRef = useRef(chartView);
  chartViewRef.current = chartView;
  const klineStateRef = useRef(kline);
  klineStateRef.current = kline;
  const timeshareStateRef = useRef(timeshare);
  timeshareStateRef.current = timeshare;
  const activeCodeRef = useRef("");
  const activeKeyRef = useRef("");
  const watchlistRef = useRef(watchlist);
  watchlistRef.current = watchlist;
  const alertsRef = useRef(alerts);
  alertsRef.current = alerts;

  const displayInstrument = quickIndexOverride ?? activeInstrument;
  const code = displayInstrument ? instrumentDisplayCode(displayInstrument) : "";
  const activeKey = displayInstrument ? instrumentKey(displayInstrument) : "";
  const quickIndexKey = quickIndexOverride
    ? instrumentKey(quickIndexOverride)
    : null;
  activeCodeRef.current = code;
  activeKeyRef.current = activeKey;

  const activeQuoteEntry = displayInstrument
    ? quotesStore.byKey[activeKey]
    : undefined;
  const quote = activeQuoteEntry?.quote ?? null;
  const activeCurrency = displayInstrument
    ? instrumentCurrency(quote ?? displayInstrument)
    : "CNY";
  const activeDecimals = displayInstrument
    ? instrumentPriceDecimals(displayInstrument, quote)
    : 2;
  const activeHasOrderbook = displayInstrument
    ? instrumentHasOrderbook(displayInstrument, quote)
    : false;
  const activeBadge = displayInstrument
    ? marketBadgeInfo(displayInstrument)
    : null;
  const activeSession = selectMarketSessionForInstrument(
    marketSessions,
    displayInstrument,
  );
  const hideAdjust = displayInstrument
    ? instrumentHidesAdjust(displayInstrument, kline.requestedPeriod)
    : false;

  const loadQuote = useCallback(async (input: string, selectionId: number) => {
    const reqId = ++quoteReqSeqRef.current;
    const isCurrent = () =>
      selectionSeqRef.current === selectionId &&
      quoteReqSeqRef.current === reqId;

    setQuoteBusy(true);
    setQuoteError("");
    try {
      const startedAt = Date.now();
      const nextQuote = await invoke<Quote>("quote_stock", { input });
      if (!isCurrent()) {
        return null;
      }
      setQuotesStore((prev) =>
        mergeQuoteSingle(prev, nextQuote, nowTimeString(), startedAt),
      );
      return nextQuote;
    } catch (error) {
      if (isCurrent()) {
        setQuoteError(String(error));
      }
      return null;
    } finally {
      if (isCurrent()) {
        setQuoteBusy(false);
      }
    }
  }, []);

  const refreshWatchlistQuotesNow = useCallback(
    async (items: Instrument[]) => {
      if (items.length === 0) return;
      const requestedKeys = items.map((item) => instrumentKey(item));
      const startedAt = Date.now();
      try {
        const quotes = await invoke<Quote[]>("quote_batch", {
          inputs: requestedKeys,
        });
        setQuotesStore((prev) =>
          mergeQuoteBatch(
            prev,
            quotes,
            nowTimeString(),
            prev.tradingSession,
            requestedKeys,
            startedAt,
          ),
        );
      } catch (error) {
        setQuotesStore((prev) =>
          markQuotesRefreshError(prev, String(error), requestedKeys, startedAt),
        );
      }
    },
    [],
  );

  const loadInitialKline = useCallback(
    async (
      input: string,
      displayCode: string,
      period: PeriodCode,
      adjust: Adjust,
      selectionId: number,
      pinnedSource?: string,
      limitOverride?: number,
    ) => {
      const reqId = ++klineReqSeqRef.current;
      const isCurrent = () =>
        selectionSeqRef.current === selectionId &&
        klineReqSeqRef.current === reqId;

      setKline((prev) => beginInitialKlineRequest(prev, adjust, period));

      try {
        const page = await invoke<DailyKLinePage>("kline_page", {
          input,
          period,
          adjust,
          limit: limitOverride ?? defaultLimitForPeriod(period),
          source: pinnedSource ?? null,
        });
        if (!isCurrent()) return;
        setKline((prev) => applyInitialKlineSuccess(prev, page, pinnedSource));
      } catch (error) {
        if (!isCurrent()) return;
        setKline((prev) =>
          applyInitialKlineFailure(
            prev,
            adjust,
            String(error),
            displayCode,
            period,
          ),
        );
      }
    },
    [],
  );

  const loadTimeshareAndTicks = useCallback(
    async (
      input: string,
      mode: TimeshareMode,
      tradeDate: string,
      selectionId: number,
      options?: {
        skipCache?: boolean;
        incremental?: boolean;
        preserveExisting?: boolean;
        quoteHint?: Pick<Quote, "tradingDate" | "previousClose"> | null;
      },
    ) => {
      const tsReqId = ++timeshareReqSeqRef.current;
      const tickReqId = ++ticksReqSeqRef.current;
      const isTsCurrent = () =>
        selectionSeqRef.current === selectionId &&
        timeshareReqSeqRef.current === tsReqId;
      const isTickCurrent = () =>
        selectionSeqRef.current === selectionId &&
        ticksReqSeqRef.current === tickReqId;

      const skipCache = Boolean(options?.skipCache);
      const incremental = Boolean(options?.incremental);
      const preserveExisting = incremental || Boolean(options?.preserveExisting);
      const days = daysForTimeshareMode(mode);
      const reqDate = mode === "history" && tradeDate ? tradeDate : null;

      setTimeshare((prev) =>
        beginTicksRequest(
          beginTimeshareRequest(prev, mode, tradeDate, preserveExisting),
          preserveExisting,
        ),
      );

      const fetchTicks = async (explicitDates: string[]) => {
        try {
          const tickBundle = await invoke<TickBundle>("tick_transactions", {
            input,
            tradeDate: reqDate,
            days,
            skipCache,
            explicitDates,
          });
          if (!isTickCurrent()) return;
          setTimeshare((prev) => applyTicksSuccess(prev, tickBundle));
        } catch (error) {
          if (!isTickCurrent()) return;
          setTimeshare((prev) => applyTicksFailure(prev, String(error)));
        }
      };

      try {
        const hint = options?.quoteHint;
        const bundle = await invoke<TimeshareBundle>("timeshare_series", {
          input,
          tradeDate: reqDate,
          days,
          quoteHint:
            !reqDate && hint?.tradingDate
              ? { tradingDate: hint.tradingDate, previousClose: hint.previousClose }
              : null,
        });
        if (!isTsCurrent()) return;
        const currentBundle = preserveExisting ? timeshareStateRef.current.bundle : null;
        const currentDates = currentBundle?.tradeDates ?? [];
        const currentDate = currentDates[currentDates.length - 1];
        const incomingDate = bundle.tradeDates[bundle.tradeDates.length - 1];
        if (
          currentBundle?.instrumentKey === bundle.instrumentKey &&
          currentDate &&
          (!incomingDate || incomingDate < currentDate)
        ) {
          throw new Error("上游未返回当前已显示的交易日。");
        }
        setTimeshare((prev) =>
          applyTimeshareSuccess(prev, bundle, nowTimeString(), incremental),
        );
        if (bundle.tradeDates.length > 0) {
          await fetchTicks(bundle.tradeDates);
        } else {
          setTimeshare((prev) =>
            applyTicksFailure(prev, "分时未返回交易日，无法查询分笔。"),
          );
        }
      } catch (error) {
        if (!isTsCurrent()) return;
        setTimeshare((prev) => applyTimeshareFailure(prev, String(error)));
        if (reqDate) {
          await fetchTicks([reqDate]);
        } else {
          setTimeshare((prev) =>
            applyTicksFailure(prev, "分时交易日未确认，无法更新分笔。"),
          );
        }
      }
    },
    [],
  );

  const selectInstrument = useCallback(
    (target: Instrument, resolvedQuote?: { quote: Quote; startedAt: number }, periodOverride?: PeriodCode) => {
      const targetKey = instrumentKey(target);
      const targetCode = instrumentDisplayCode(target);
      const selectionId = ++selectionSeqRef.current;
      const currentPeriod = periodOverride ?? klineStateRef.current.requestedPeriod;
      const adjust = instrumentHidesAdjust(target, currentPeriod)
        ? "none"
        : instrumentDefaultAdjust(target);

      setBoardContext(null);
      setResearchContext(null);
      setScanReturn(null);
      setScanFocus(null);
      setTradeJump(null);
      setSignalFocus(null);
      setSignalReturn(null);
      setSignalJumpError("");
      setQuickIndexOverride(null);
      setActiveInstrument(target);
      setOrderbookOpen(false);
      setSearchOpen(false);
      setSearchError("");
      setQuoteError("");
      setTimeshare((prev) => resetTimeshareForStockSwitch(prev));

      if (resolvedQuote) {
        setQuotesStore((prev) =>
          mergeQuoteSingle(
            prev,
            resolvedQuote.quote,
            nowTimeString(),
            resolvedQuote.startedAt,
          ),
        );
        setQuoteBusy(false);
      } else {
        void loadQuote(targetKey, selectionId);
      }

      if (chartViewRef.current === "timeshare") {
        setKline(() => createEmptyKlineState(adjust, currentPeriod));
        void loadTimeshareAndTicks(targetKey, "today", "", selectionId, {
          quoteHint: resolvedQuote?.quote,
        });
      } else {
        setKline((prev) =>
          beginStockSwitchKlineRequest(prev, adjust, currentPeriod),
        );
        void loadInitialKline(
          targetKey,
          targetCode,
          currentPeriod,
          adjust,
          selectionId,
        );
      }
    },
    [loadQuote, loadInitialKline, loadTimeshareAndTicks],
  );

  function openSignalChart(key: string, period: PeriodCode, event?: SignalEvent, from = signalTab) {
    const selection = selectionSeqRef.current;
    const request = ++signalNavigationSeq.current;
    const isCurrent = () => request === signalNavigationSeq.current && selection === selectionSeqRef.current;
    setSignalJumpError("");
    void invoke<Instrument>("signal_instrument", { instrumentKey: key }).then((instrument) => {
      if (!isCurrent()) return;
      chartViewRef.current = "kline";
      setChartView("kline");
      setMode("stock");
      selectInstrument(instrument, undefined, period);
      setSignalFocus(event ?? null);
      setSignalReturn(from);
      signals.setOpen(false);
      signals.setBanner([]);
    }).catch((error: unknown) => {
      if (isCurrent()) setSignalJumpError(String(error));
    });
  }
  const signals = useSignalMonitor(isTauriRuntime(), (event) => openSignalChart(event.instrumentKey, event.period, event, "feed"));
  const planMonitor = useOperationPlans(isTauriRuntime(), (id) => {
    setPlanDetail(id);
    openTrading("plans");
  });
  const reloadPlans = planMonitor.reload;
  useEffect(() => { if (workspaceReady) void reloadPlans(); }, [watchlist, workspaceReady, reloadPlans]);
  const signalCount = signals.settings?.enabled ? signals.pool.length : 0;
  const signalWaiting = signals.settings?.enabled && (signals.status?.state === "idle" || signals.status?.state === "empty");
  const monitoredKeySet = useMemo(() => new Set(signals.pool.map((row) => instrumentKey(row.instrument))), [signals.pool]);

  function openTrading(tab = tradingTab) {
    setTradingOpened(true);
    setTradingTab(tab);
    signals.setOpen(false);
    setMode("trading");
  }

  function openTradingStock(jump: Jump) {
    const next = jump.timeshare ? "timeshare" : "kline";
    chartViewRef.current = next;
    setChartView(next);
    selectInstrument(jump.instrument, undefined, "101");
    setTradeJump(jump);
    setMode("stock");
  }

  const refreshWatchAssets = useCallback(async () => {
    if (!workspaceReady) return;
    const seq = ++assetRequest.current;
    try {
      const result = await invoke<WatchAssets>("watch_assets");
      if (seq === assetRequest.current) { setWatchAssets(result); setWatchAssetError(""); }
    } catch (error) {
      if (seq === assetRequest.current) setWatchAssetError(String(error));
    }
  }, [workspaceReady]);
  useEffect(() => {
    void refreshWatchAssets();
  }, [watchlist, alerts, refreshWatchAssets]);

  async function changeWatchAssets(change: WatchChange) {
    const seq = ++assetRequest.current;
    const result = await invoke<WatchAssets>("change_watch_assets", { change });
    if (seq === assetRequest.current) { setWatchAssets(result); setWatchAssetError(""); }
    if (change.type === "holding") setAlerts(result.alerts);
    if (change.type === "delete_label") {
      setWatchGroup((current) => current === change.id ? null : current);
      setWatchConcept((current) => current === change.id ? null : current);
    }
  }

  function openScan() {
    setScanOpened(true);
    setMode("scan");
    signals.setOpen(false);
  }

  function openScanStock(stock: Stock, context: string, target?: ChartTarget) {
    setScanNavigationError("");
    const request = ++researchNavigationSeq.current;
    const selection = selectionSeqRef.current;
    const current = () => request === researchNavigationSeq.current && selection === selectionSeqRef.current;
    void invoke<Instrument>("research_stock", { market: stock.market, code: stock.code }).then((instrument) => {
      if (!current()) return;
      chartViewRef.current = "kline";
      setChartView("kline");
      selectInstrument(instrument, undefined, target?.period);
      setScanReturn(context);
      if (target) setScanFocus({ ...target, instrumentKey: instrumentKey(instrument), id: request });
      setMode("stock");
    }).catch((reason: unknown) => { if (current()) setScanNavigationError(String(reason)); });
  }

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    let receivedStatus = false;
    const errors = (error: unknown) => { if (active) setTdxStatusError(String(error)); };
    const status = listen<TdxStatus>("tdx-unusual-status", ({ payload }) => {
      if (active) { receivedStatus = true; setTdxStatus(payload); }
    });
    const events = listen<EventRow[]>("tdx-unusual-events", ({ payload }) => {
      if (active && payload.length) setTdxEvents((previous) => previous[0]?.date === payload[0].date ? [...payload, ...previous] : payload);
    });
    void status.then(() => invoke<TdxStatus>("research_tdx_status")).then((value) => {
      if (active && !receivedStatus) setTdxStatus(value);
    }).catch(errors);
    void events.catch(errors);
    return () => { active = false; void status.then((unlisten) => unlisten()).catch(() => {}); void events.then((unlisten) => unlisten()).catch(() => {}); };
  }, []);

  function openResearch() {
    setResearchOpened(true);
    setMode("research");
  }

  function openTdxStats() {
    setResearchTab("unusual");
    setShowTdx((value) => value + 1);
    openResearch();
  }

  function openResearchStock(market: string, code: string, context: string, timeshare = false) {
    setResearchNavigationError("");
    const seq = ++researchNavigationSeq.current;
    void invoke<Instrument>("research_stock", { market, code }).then((instrument) => {
      if (seq !== researchNavigationSeq.current) return;
      if (timeshare) { chartViewRef.current = "timeshare"; setChartView("timeshare"); }
      selectInstrument(instrument);
      setResearchContext(context);
      setMode("stock");
    }).catch((error: unknown) => { if (seq === researchNavigationSeq.current) setResearchNavigationError(String(error)); });
  }

  async function followResearchStock(market: string, code: string) {
    const startedAt = Date.now();
    const result = await invoke<{ quote: Quote; watchlist: Instrument[] }>("follow_stock", { input: `${market}:stock:${code}` });
    setQuotesStore((previous) => mergeQuoteSingle(previous, result.quote, nowTimeString(), startedAt));
    setWatchlist(result.watchlist);
  }

  function toggleTdx(enabled: boolean) {
    if (tdxToggleBusy) return;
    setTdxToggleBusy(true);
    setTdxStatusError("");
    void invoke<TdxStatus>("research_tdx_enable", { enabled }).then(setTdxStatus)
      .catch((error: unknown) => setTdxStatusError(String(error))).finally(() => setTdxToggleBusy(false));
  }

  const loadEarlierKline = useCallback(async (origin: "drag" | "button") => {
    const current = klineStateRef.current;
    const loaded = current.loaded;
    const requestInput =
      activeKeyRef.current ||
      loaded?.instrumentKey ||
      loaded?.code ||
      activeCodeRef.current;
    if (
      !requestInput ||
      !loaded ||
      current.loadingInitial ||
      current.loadingMore ||
      !loaded.hasMore ||
      current.bars.length === 0
    ) {
      return;
    }

    const beforeCursor =
      loaded.nextBeforeCursor ??
      loaded.nextBeforeDate ??
      (loaded.oldestTradingDate
        ? computeNextBeforeCursor(loaded.oldestTradingDate, loaded.period)
        : null);
    if (!beforeCursor) {
      setKline((prev) =>
        prev.loaded
          ? {
              ...prev,
              loaded: {
                ...prev.loaded,
                hasMore: false,
                nextBeforeDate: null,
                nextBeforeCursor: null,
              },
              pageFeedback: {
                type: "exhausted",
                text: `暂无更早数据（最早 ${prev.loaded.oldestTradingDate ?? "—"}）`,
              },
            }
          : prev,
      );
      return;
    }

    const selectionId = selectionSeqRef.current;
    const reqId = ++klineReqSeqRef.current;
    const isCurrent = () =>
      selectionSeqRef.current === selectionId &&
      klineReqSeqRef.current === reqId;

    const period = loaded.period as PeriodCode;
    const sourceLabel = loaded.sourceLabel;
    const oldestBefore = loaded.oldestTradingDate ?? beforeCursor;
    const periodLabel = formatPeriodLabel(period);

    setKline((prev) => ({
      ...prev,
      loadingMore: true,
      pageError: "",
      pageErrorRequiresReload: false,
      pageErrorReloadSource: null,
      pageErrorReloadSourceLabel: null,
      pageFeedback: {
        type: "loading",
        text: `正在向 ${sourceLabel} 请求 ${oldestBefore} 之前${periodLabel}…`,
      },
    }));

    try {
      const page = await invoke<DailyKLinePage>("kline_page", {
        input: requestInput,
        period,
        adjust: loaded.requestedAdjust,
        limit: DEFAULT_PAGE_LIMIT,
        before: beforeCursor,
        beforeTimezone: isMinutePeriod(period) ? loaded.timezone || null : null,
        source: loaded.pinnedSource,
      });
      if (!isCurrent()) return;

      setKline((prev) => applyEarlierKlineSuccess(prev, page, origin));
    } catch (error) {
      if (!isCurrent()) return;
      const message = String(error);
      setKline((prev) => ({
        ...prev,
        loadingMore: false,
        pageError: message,
        pageErrorRequiresReload: false,
        pageErrorReloadSource: null,
        pageErrorReloadSourceLabel: null,
        pageFeedback: {
          type: "error",
          text: "加载更早历史失败，可重试",
        },
      }));
    }
  }, []);

  // Open SQLite workspace and load initial stock quote + daily K-line + batch watchlist quotes.
  useEffect(() => {
    let active = true;
    invoke<Workspace>("open_workspace").then(
      (result) => {
        if (!active) return;
        setWorkspaceReady(true);
        setActiveInstrument(result.instrument);
        setWatchlist(result.watchlist);
        setAlerts(result.alerts);
        setRecentEvents(result.recentEvents);
        setAllowAfterHoursAlerts(result.allowAfterHoursAlerts);

        const initialKey = instrumentKey(result.instrument);
        const initialCode = instrumentDisplayCode(result.instrument);
        const initialAdjust = instrumentDefaultAdjust(result.instrument);
        const selectionId = ++selectionSeqRef.current;
        void loadQuote(initialKey, selectionId);
        void loadInitialKline(
          initialKey,
          initialCode,
          "101",
          initialAdjust,
          selectionId,
        );
        if (result.watchlist.length > 0) {
          void refreshWatchlistQuotesNow(result.watchlist);
        }
      },
      (error: unknown) => {
        if (active) setStartupError(String(error));
      },
    );
    return () => {
      active = false;
    };
  }, [startupAttempt, loadQuote, loadInitialKline, refreshWatchlistQuotesNow]);

  // Subscribe to Rust background monitor & tray/window Tauri events.
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let disposed = false;
    const unlisteners: Array<() => void> = [];

    const setupListeners = async () => {
      const unlistenMarketSessions = await listen<AllMarketSessions>(
        "market-sessions-updated",
        (event) => setMarketSessions(event.payload),
      );
      if (disposed) {
        unlistenMarketSessions();
        return;
      }
      unlisteners.push(unlistenMarketSessions);

      const unlistenQuotes = await listen<QuotesUpdatedPayload>(
        "quotes-updated",
        (event) => {
          setQuotesStore((prev) =>
            mergeQuoteBatch(
              prev,
              event.payload.quotes,
              event.payload.fetchedAt,
              event.payload.tradingSession,
              event.payload.requestedKeys,
              event.payload.startedAt,
              event.payload.partialError,
            ),
          );
        },
      );
      if (disposed) {
        unlistenQuotes();
        return;
      }
      unlisteners.push(unlistenQuotes);

      const unlistenQuotesErr = await listen<QuotesRefreshErrorPayload>(
        "quotes-refresh-error",
        (event) => {
          setQuotesStore((prev) =>
            markQuotesRefreshError(
              prev,
              event.payload.error,
              event.payload.requestedKeys,
              event.payload.startedAt,
            ),
          );
        },
      );
      if (disposed) {
        unlistenQuotesErr();
        return;
      }
      unlisteners.push(unlistenQuotesErr);

      const unlistenTriggered = await listen<AlertEvent>(
        "alert-triggered",
        (event) => {
          const triggered = event.payload;
          setRecentEvents((prev) => [
            triggered,
            ...prev.filter((item) => item.id !== triggered.id),
          ]);
          void invoke<PriceAlert[]>("list_alerts")
            .then((nextAlerts) => setAlerts(nextAlerts))
            .catch(() => {});
        },
      );
      if (disposed) {
        unlistenTriggered();
        return;
      }
      unlisteners.push(unlistenTriggered);

      const unlistenFocus = await listen<FocusAlertPayload>(
        "focus-alert-instrument",
        async (event) => {
          const { tsCode, instrumentKey: payloadKey, eventId } = event.payload;
          setMode("stock");
          setCloseModalOpen(false);
          setAlertModalOpen(false);

          let target =
            watchlistRef.current.find((item) =>
              payloadKey
                ? instrumentKey(item) === payloadKey
                : instrumentDisplayCode(item) === tsCode,
            ) ?? null;
          if (!target) {
            const matchedAlert = alertsRef.current.find((a) =>
              payloadKey ? instrumentKey(a) === payloadKey : a.tsCode === tsCode,
            );
            if (matchedAlert) {
              target = {
                market: matchedAlert.market,
                kind: matchedAlert.kind,
                symbol: matchedAlert.symbol,
                name: matchedAlert.name,
              };
            }
          }
          if (!target) {
            try {
              const found = await invoke<Instrument[]>("search_instruments", {
                query: payloadKey || tsCode,
                limit: 1,
              });
              if (found.length > 0) {
                target = found[0];
              }
            } catch {
              // Ignore lookup failure
            }
          }
          if (target) {
            selectInstrument(target);
          }
          if (eventId !== null) {
            setFocusedAlertEventId(eventId);
          }
        },
      );
      if (disposed) {
        unlistenFocus();
        return;
      }
      unlisteners.push(unlistenFocus);

      const unlistenClose = await listen("close-requested", () => {
        setCloseModalOpen(true);
      });
      if (disposed) {
        unlistenClose();
        return;
      }
      unlisteners.push(unlistenClose);
    };

    void setupListeners();
    return () => {
      disposed = true;
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, [selectInstrument, setMode]);

  // Debounced A-share search autocomplete via Rust `search_instruments`.
  useEffect(() => {
    const trimmed = query.trim();
    if (mode !== "stock" || !workspaceReady || !trimmed) {
      setSearchResults([]);
      setSearchResultsQuery("");
      setSearchHighlight(0);
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(() => {
      invoke<Instrument[]>("search_instruments", {
        query: trimmed,
        limit: 10,
      }).then(
        (results) => {
          if (cancelled) return;
          setSearchResults(results);
          setSearchResultsQuery(trimmed);
          setSearchHighlight(0);
          setSearchOpen(true);
        },
        () => {
          if (!cancelled) {
            setSearchResults([]);
            setSearchResultsQuery("");
          }
        },
      );
    }, 80);

    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [mode, query, workspaceReady]);

  // Global "/" & Ctrl+K shortcuts, Escape dismiss, and click-outside handlers.
  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if (
        (event.key === "/" &&
          document.activeElement !== searchInputRef.current &&
          !(document.activeElement instanceof HTMLInputElement) &&
          !(document.activeElement instanceof HTMLSelectElement)) ||
        ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k")
      ) {
        event.preventDefault();
        const input = mode === "fund" ? fundSearchInputRef.current : searchInputRef.current;
        input?.focus();
        input?.select();
      } else if (event.key === "Escape") {
        setOrderbookOpen(false);
        setSearchOpen(false);
        setAlertModalOpen(false);
        if (!closeBusy) {
          setCloseModalOpen(false);
        }
      }
    };

    const handlePointerDown = (event: MouseEvent) => {
      const targetNode = event.target as Node;
      if (
        orderbookOpen &&
        orderbookWrapRef.current &&
        !orderbookWrapRef.current.contains(targetNode)
      ) {
        setOrderbookOpen(false);
      }
      if (
        searchOpen &&
        searchWrapRef.current &&
        !searchWrapRef.current.contains(targetNode)
      ) {
        setSearchOpen(false);
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    document.addEventListener("mousedown", handlePointerDown);
    return () => {
      window.removeEventListener("keydown", handleKeyDown);
      document.removeEventListener("mousedown", handlePointerDown);
    };
  }, [mode, orderbookOpen, searchOpen, closeBusy]);

  // Resizable watchlist splitter drag handlers.
  const startWatchlistResize = (event: React.MouseEvent<HTMLDivElement>) => {
    event.preventDefault();
    const startX = event.clientX;
    const startWidth = watchlistWidth;
    setResizingPane(true);
    document.body.style.cursor = "col-resize";

    const handleMove = (moveEvent: MouseEvent) => {
      const nextWidth = Math.max(
        224,
        Math.min(340, startWidth + (moveEvent.clientX - startX)),
      );
      setWatchlistWidth(nextWidth);
    };

    const handleUp = () => {
      setResizingPane(false);
      document.body.style.cursor = "";
      window.removeEventListener("mousemove", handleMove);
      window.removeEventListener("mouseup", handleUp);
    };

    window.addEventListener("mousemove", handleMove);
    window.addEventListener("mouseup", handleUp);
  };

  const followedKeySet = useMemo(
    () => new Set(watchlist.map((item) => instrumentKey(item))),
    [watchlist],
  );
  const followed = displayInstrument ? followedKeySet.has(activeKey) : false;

  const assetsByKey = useMemo(() => new Map(watchAssets?.assets.map((asset) => [asset.key, asset])), [watchAssets]);
  const orderByKey = useMemo(() => new Map(watchAssets?.assets.map((asset, index) => [asset.key, index])), [watchAssets]);
  const watchLabels = watchAssets?.labels ?? [];
  const activeHolding = assetsByKey.get(activeKey);
  const sortedWatchlist = useMemo(() => {
    const manual = watchlist.filter((stock) => {
      const labels = assetsByKey.get(instrumentKey(stock))?.labels;
      return matchesWatchlistFilter(stock, watchlistFilter) && (watchGroup === null || labels?.includes(watchGroup)) &&
        (watchConcept === null || labels?.includes(watchConcept));
    });
    return manual.sort((a, b) => (orderByKey.get(instrumentKey(a)) ?? Infinity) -
      (orderByKey.get(instrumentKey(b)) ?? Infinity));
  }, [watchlist, watchlistFilter, watchGroup, watchConcept, assetsByKey, orderByKey]);
  const filteredWatchlist = useMemo(() => {
    if (watchSort === "manual") return sortedWatchlist;
    const value = (item: Instrument) => {
      const key = instrumentKey(item), quote = quotesStore.byKey[key]?.quote;
      return (watchSort === "change" ? quote?.changePercent : calculateHolding(assetsByKey.get(key), quote).rate) ?? -Infinity;
    };
    return [...sortedWatchlist].sort((a, b) => value(b) - value(a));
  }, [watchSort, sortedWatchlist, assetsByKey, quotesStore]);
  const positionTotals = useMemo(() => holdingsSummary(filteredWatchlist, assetsByKey, quotesStore), [filteredWatchlist, assetsByKey, quotesStore]);
  const referencePrices = useMemo(() => {
    const holding = activeHolding ? referenceLines("自选", { cost: activeHolding.costPrice, entry: activeHolding.entryPrice,
      stopLoss: activeHolding.stopLoss, takeProfit: activeHolding.takeProfit }) : [];
    const jump = tradeJump && instrumentKey(tradeJump.instrument) === activeKey ? tradeJump.lines : [];
    return [...holding, ...jump];
  }, [activeHolding, activeKey, tradeJump]);

  async function reorderWatch(key: string, destination: number) {
    if (watchSort !== "manual" || watchAssetBusy) return;
    const keys = filteredWatchlist.map(instrumentKey);
    const from = keys.indexOf(key);
    if (from === -1 || from === destination || destination < 0 || destination >= keys.length) return;
    keys.splice(from, 1);
    keys.splice(destination, 0, key);
    setWatchAssetBusy(true);
    try { await changeWatchAssets({ type: "reorder", keys }); }
    catch (error) { setWatchAssetError(String(error)); }
    finally { setWatchAssetBusy(false); }
  }

  const enabledAlertCount = useMemo(
    () => alerts.filter((a) => a.enabled).length,
    [alerts],
  );
  const alertCounts = useMemo(() => {
    const keys = new Map<string, number>();
    for (const alert of alerts) {
      if (!alert.enabled) continue;
      const key = instrumentKey(alert);
      keys.set(key, (keys.get(key) ?? 0) + 1);
    }
    return keys;
  }, [alerts]);
  const unackEventsByKey = useMemo(() => {
    const map = new Map<string, AlertEvent>();
    for (const ev of recentEvents) {
      const evKey = instrumentKey(ev);
      if (ev.acknowledgedAt === null && !map.has(evKey)) {
        map.set(evKey, ev);
      }
    }
    return map;
  }, [recentEvents]);

  const activeAlertsForInstrument = useMemo(
    () => alerts.filter((a) => instrumentKey(a) === activeKey),
    [alerts, activeKey],
  );
  const activeEnabledAlertsCount = useMemo(
    () => activeAlertsForInstrument.filter((a) => a.enabled).length,
    [activeAlertsForInstrument],
  );

  const activeFocusEvent = useMemo(() => {
    if (!activeKey) return null;
    if (focusedAlertEventId !== null) {
      const exact = recentEvents.find(
        (ev) =>
          ev.id === focusedAlertEventId &&
          instrumentKey(ev) === activeKey &&
          ev.acknowledgedAt === null,
      );
      if (exact) return exact;
    }
    return unackEventsByKey.get(activeKey) ?? null;
  }, [activeKey, focusedAlertEventId, recentEvents, unackEventsByKey]);

  function updateSearchQuery(input: string) {
    searchSubmitSeqRef.current += 1;
    setQuery(input);
    setSearchOpen(false);
    setSearchError("");
  }

  function selectSearchResult(target: Instrument) {
    updateSearchQuery("");
    selectInstrument(target);
  }

  async function handleSearchSubmit() {
    const trimmed = query.trim();
    if (!workspaceReady || !trimmed) return;

    if (currentSearchResults?.length) {
      const picked =
        currentSearchResults[
          Math.min(searchHighlight, currentSearchResults.length - 1)
        ];
      selectSearchResult(picked);
      return;
    }

    const submitSeq = ++searchSubmitSeqRef.current;
    const baseSelectionId = selectionSeqRef.current;
    const isStillValid = () =>
      searchSubmitSeqRef.current === submitSeq &&
      selectionSeqRef.current === baseSelectionId;

    try {
      const found = await invoke<Instrument[]>("search_instruments", {
        query: trimmed,
        limit: 1,
      });
      if (!isStillValid()) return;
      if (found.length > 0) {
        selectSearchResult(found[0]);
        return;
      }
    } catch {
      if (!isStillValid()) return;
      // Fall through to direct quote lookup for alias forms like `600519.SS` or clear Chinese error
    }

    setSearchError("");
    try {
      const startedAt = Date.now();
      const nextQuote = await invoke<Quote>("quote_stock", { input: trimmed });
      if (!isStillValid()) return;
      const resolved: Instrument = {
        market: nextQuote.market,
        kind: nextQuote.kind,
        symbol: nextQuote.symbol,
        name: nextQuote.name,
        currency: nextQuote.currency,
        priceDecimals: nextQuote.priceDecimals,
        volumeUnit: nextQuote.volumeUnit,
        timezone: nextQuote.timezone,
      };
      updateSearchQuery("");
      selectInstrument(resolved, { quote: nextQuote, startedAt });
    } catch (error) {
      if (isStillValid()) {
        setSearchError(String(error));
      }
    }
  }

  function handleSelectInstrumentByCode(instrumentInput: string) {
    const fromWatch = watchlist.find(
      (item) =>
        instrumentKey(item) === instrumentInput ||
        instrumentDisplayCode(item) === instrumentInput,
    );
    if (fromWatch) {
      selectInstrument(fromWatch);
      return;
    }
    const fromAlert = alerts.find(
      (item) =>
        instrumentKey(item) === instrumentInput ||
        item.tsCode === instrumentInput,
    );
    if (fromAlert) {
      selectInstrument({
        market: fromAlert.market,
        kind: fromAlert.kind,
        symbol: fromAlert.symbol,
        name: fromAlert.name,
      });
      return;
    }
    void invoke<Instrument[]>("search_instruments", {
      query: instrumentInput,
      limit: 1,
    }).then((found) => {
      if (found.length > 0) selectInstrument(found[0]);
    });
  }

  async function handleToggleFollow() {
    if (!workspaceReady || !displayInstrument || !activeKey || watchBusy) return;
    setQuoteError("");
    if (followed) {
      setWatchBusy("remove");
      try {
        const nextWatchlist = await invoke<Instrument[]>("unfollow_stock", {
          input: activeKey,
        });
        setWatchlist(nextWatchlist);
        void invoke<PriceAlert[]>("list_alerts").then(setAlerts).catch((error: unknown) => setWatchAssetError(String(error)));
      } catch (error) {
        setQuoteError(String(error));
      } finally {
        setWatchBusy(null);
      }
    } else {
      setWatchBusy("follow");
      try {
        const startedAt = Date.now();
        const result = await invoke<{ quote: Quote; watchlist: Instrument[] }>(
          "follow_stock",
          { input: activeKey },
        );
        setQuotesStore((prev) =>
          mergeQuoteSingle(prev, result.quote, nowTimeString(), startedAt),
        );
        setWatchlist(result.watchlist);
      } catch (error) {
        setQuoteError(String(error));
      } finally {
        setWatchBusy(null);
      }
    }
  }

  async function handleRemoveWatchItem(item: Instrument) {
    if (!workspaceReady || watchBusy) return;
    setWatchBusy("remove");
    setQuoteError("");
    try {
      const nextWatchlist = await invoke<Instrument[]>("unfollow_stock", {
        input: instrumentKey(item),
      });
      setWatchlist(nextWatchlist);
      void invoke<PriceAlert[]>("list_alerts").then(setAlerts).catch((error: unknown) => setWatchAssetError(String(error)));
    } catch (error) {
      setQuoteError(String(error));
    } finally {
      setWatchBusy(null);
    }
  }

  function handlePeriodChange(nextPeriod: PeriodCode) {
    if (!displayInstrument || !activeKey || !code || nextPeriod === kline.requestedPeriod) {
      return;
    }
    cancelSignalNavigation();
    const prevWasMinute = isMinutePeriod(kline.requestedPeriod);
    const nextAdjust: Adjust = instrumentHidesAdjust(displayInstrument, nextPeriod)
      ? "none"
      : prevWasMinute
        ? instrumentDefaultAdjust(displayInstrument)
        : kline.requestedAdjust;
    void loadInitialKline(
      activeKey,
      code,
      nextPeriod,
      nextAdjust,
      selectionSeqRef.current,
    );
  }

  function handleAdjustChange(nextAdjust: Adjust) {
    if (!activeKey || !code || nextAdjust === kline.requestedAdjust) return;
    void loadInitialKline(
      activeKey,
      code,
      kline.requestedPeriod,
      nextAdjust,
      selectionSeqRef.current,
    );
  }

  function handleSwitchToTimeshare() {
    if (!displayInstrument || !activeKey) return;
    cancelSignalNavigation();
    // Preserve loaded K-line state untouched when switching to `分时`.
    setChartView("timeshare");
    const ts = timeshareStateRef.current;
    if (ts.bundle?.instrumentKey !== activeKey && !ts.loadingTimeshare) {
      void loadTimeshareAndTicks(
        activeKey,
        ts.mode,
        ts.tradeDate,
        selectionSeqRef.current,
        { quoteHint: quote },
      );
    }
  }

  function handleSwitchToAuction() {
    if (!displayInstrument || !activeKey) return;
    cancelSignalNavigation();
    setAuctionOpened(true);
    setChartView("auction");
  }

  const chartMonitorInterval = signals.settings?.chartSound ? signals.settings.interval : 0;
  useEffect(() => {
    if (!chartMonitorInterval || mode !== "stock" || chartView !== "kline" || !activeSession?.isTrading || !activeKey || signalFocus || scanFocus) return;
    let pending = false;
    let active = true;
    const refresh = async () => {
      const { loaded, loadingInitial, loadingMore } = klineStateRef.current;
      if (pending || !loaded || loadingInitial || loadingMore || loaded.instrumentKey !== activeKey) return;
      const request = klineReqSeqRef.current;
      const selection = selectionSeqRef.current;
      pending = true;
      try {
        const page = await invoke<DailyKLinePage>("kline_page", {
          input: activeKey, period: loaded.period, adjust: loaded.requestedAdjust, limit: defaultLimitForPeriod(loaded.period), source: loaded.source,
        });
        if (active && request === klineReqSeqRef.current && selection === selectionSeqRef.current) setKline((state) => applyLiveKlineSuccess(state, page));
      } catch { /* The last successful series remains visible through upstream errors. */ }
      finally { pending = false; }
    };
    const interval = window.setInterval(() => void refresh(), chartMonitorInterval * 1000);
    return () => { active = false; window.clearInterval(interval); };
  }, [chartMonitorInterval, mode, chartView, activeSession?.isTrading, activeKey, signalFocus, scanFocus]);

  function handleSelectKlinePeriodFromTimeshare(nextPeriod: PeriodCode) {
    if (!displayInstrument || !activeKey || !code) return;
    cancelSignalNavigation();
    setChartView("kline");
    const curKline = klineStateRef.current;
    // Reuse preserved K-line state immediately if same instrument and period!
    if (
      curKline.loaded?.instrumentKey === activeKey &&
      curKline.requestedPeriod === nextPeriod &&
      curKline.bars.length > 0
    ) {
      return;
    }
    const prevWasMinute = isMinutePeriod(curKline.requestedPeriod);
    const nextAdjust: Adjust = instrumentHidesAdjust(displayInstrument, nextPeriod)
      ? "none"
      : prevWasMinute || !curKline.loaded
        ? instrumentDefaultAdjust(displayInstrument)
        : curKline.requestedAdjust;
    void loadInitialKline(
      activeKey,
      code,
      nextPeriod,
      nextAdjust,
      selectionSeqRef.current,
    );
  }

  function handleTimeshareModeChange(mode: TimeshareMode, tradeDate = "") {
    if (!activeKey) return;
    void loadTimeshareAndTicks(
      activeKey,
      mode,
      tradeDate,
      selectionSeqRef.current,
      { quoteHint: quote },
    );
  }

  function handleTimeshareRefresh(skipCache: boolean) {
    if (!activeKey) return;
    const ts = timeshareStateRef.current;
    void loadTimeshareAndTicks(
      activeKey,
      ts.mode,
      ts.tradeDate,
      selectionSeqRef.current,
      {
        skipCache,
        incremental: !skipCache && ts.mode === "today",
        preserveExisting: true,
        quoteHint: quote,
      },
    );
  }

  const quoteTradingDate = quote?.tradingDate ?? null;
  const quotePreviousClose = quote?.previousClose ?? null;
  // Intraday auto-refresh timer (10s) for today's timeshare & live ticks during active market sessions.
  useEffect(() => {
    if (
      mode !== "stock" ||
      !workspaceReady ||
      chartView !== "timeshare" ||
      !timeshare.autoRefresh ||
      timeshare.mode !== "today" ||
      !activeKey ||
      !activeSession?.isTrading
    ) {
      return;
    }
    const timer = window.setInterval(() => {
      const ts = timeshareStateRef.current;
      if (ts.loadingTimeshare || ts.loadingTicks) return;
      void loadTimeshareAndTicks(
        activeKeyRef.current,
        "today",
        "",
        selectionSeqRef.current,
        {
          skipCache: true,
          incremental: true,
          quoteHint: { tradingDate: quoteTradingDate, previousClose: quotePreviousClose },
        },
      );
    }, 10_000);
    return () => window.clearInterval(timer);
  }, [
    mode,
    workspaceReady,
    chartView,
    timeshare.autoRefresh,
    timeshare.mode,
    activeKey,
    activeSession?.isTrading,
    quoteTradingDate,
    quotePreviousClose,
    loadTimeshareAndTicks,
  ]);

  function handleToggleQuickIndex(targetIndex: Instrument) {
    const targetKey = instrumentKey(targetIndex);
    const currentPeriod = klineStateRef.current.requestedPeriod;
    if (quickIndexKey === targetKey && activeInstrument) {
      const returnKey = instrumentKey(activeInstrument);
      const returnCode = instrumentDisplayCode(activeInstrument);
      const returnAdjust = instrumentHidesAdjust(activeInstrument, currentPeriod)
        ? "none"
        : instrumentDefaultAdjust(activeInstrument);
      const selectionId = ++selectionSeqRef.current;
      setQuickIndexOverride(null);
      setOrderbookOpen(false);
      setQuoteError("");
      setTimeshare((prev) => resetTimeshareForStockSwitch(prev));
      void loadQuote(returnKey, selectionId);
      if (chartViewRef.current === "timeshare") {
        setKline(() => createEmptyKlineState(returnAdjust, currentPeriod));
        void loadTimeshareAndTicks(returnKey, "today", "", selectionId);
      } else {
        setKline((prev) =>
          beginStockSwitchKlineRequest(prev, returnAdjust, currentPeriod),
        );
        void loadInitialKline(
          returnKey,
          returnCode,
          currentPeriod,
          returnAdjust,
          selectionId,
        );
      }
      return;
    }

    const targetCode = instrumentDisplayCode(targetIndex);
    const selectionId = ++selectionSeqRef.current;
    setQuickIndexOverride(targetIndex);
    setOrderbookOpen(false);
    setQuoteError("");
    setTimeshare((prev) => resetTimeshareForStockSwitch(prev));
    void loadQuote(targetKey, selectionId);
    if (chartViewRef.current === "timeshare") {
      setKline(() => createEmptyKlineState("none", currentPeriod));
      void loadTimeshareAndTicks(targetKey, "today", "", selectionId);
    } else {
      setKline((prev) =>
        beginStockSwitchKlineRequest(prev, "none", currentPeriod),
      );
      void loadInitialKline(
        targetKey,
        targetCode,
        currentPeriod,
        "none",
        selectionId,
      );
    }
  }

  async function handleCreateAlert(payload: CreateAlertPayload) {
    setAlertBusy(true);
    setAlertError("");
    setAlertNotice("");
    try {
      const nextAlerts = await invoke<PriceAlert[]>("create_alert", {
        input: payload.input,
        ruleType: payload.ruleType,
        threshold: payload.threshold,
        cooldownSeconds: payload.cooldownSeconds,
        oncePerDay: payload.oncePerDay,
      });
      setAlerts(nextAlerts);
      setAlertNotice(
        `已启用 ${code || payload.input} 价位预警（${formatAlertRuleThreshold(
          payload.ruleType,
          payload.threshold,
          activeCurrency,
          activeDecimals,
        )}）。`,
      );
    } catch (error) {
      setAlertError(String(error));
    } finally {
      setAlertBusy(false);
    }
  }

  async function handleToggleAlert(id: number, enabled: boolean) {
    setAlertBusy(true);
    setAlertError("");
    setAlertNotice("");
    try {
      const nextAlerts = await invoke<PriceAlert[]>("toggle_alert", {
        id,
        enabled,
      });
      setAlerts(nextAlerts);
    } catch (error) {
      setAlertError(String(error));
    } finally {
      setAlertBusy(false);
    }
  }

  async function handleDeleteAlert(id: number) {
    setAlertBusy(true);
    setAlertError("");
    setAlertNotice("");
    try {
      const nextAlerts = await invoke<PriceAlert[]>("delete_alert", { id });
      setAlerts(nextAlerts);
    } catch (error) {
      setAlertError(String(error));
    } finally {
      setAlertBusy(false);
    }
  }

  async function handleSetAfterHours(enabled: boolean) {
    setAlertBusy(true);
    setAlertError("");
    setAlertNotice("");
    try {
      const next = await invoke<boolean>("set_after_hours_alerts", { enabled });
      setAllowAfterHoursAlerts(next);
      setAlertNotice(
        next
          ? "已开启盘外验证模式：非交易时段也会按 5 秒周期评估价位预警。"
          : "已恢复仅在各市场交易时段评估常规价位预警。",
      );
    } catch (error) {
      setAlertError(String(error));
    } finally {
      setAlertBusy(false);
    }
  }

  async function handleSendTestNotification(tsCode: string) {
    setAlertBusy(true);
    setAlertError("");
    setAlertNotice("");
    try {
      const ev = await invoke<AlertEvent>("send_test_alert_notification", {
        input: tsCode,
      });
      setRecentEvents((prev) => [
        ev,
        ...prev.filter((item) => item.id !== ev.id),
      ]);
      setAlertNotice(
        `已推送 ${ev.name}（${ev.tsCode}）系统测试通知，并更新托盘定位菜单项。`,
      );
    } catch (error) {
      setAlertError(String(error));
    } finally {
      setAlertBusy(false);
    }
  }

  async function handleAcknowledgeEvent(eventId: number) {
    try {
      const nextEvents = await invoke<AlertEvent[]>("acknowledge_alert_event", {
        eventId,
      });
      setRecentEvents(nextEvents);
      if (focusedAlertEventId === eventId) {
        setFocusedAlertEventId(null);
      }
    } catch {
      // Ignore transient DB errors
    }
  }

  async function handleHideToTray() {
    setCloseBusy(true);
    try {
      setCloseModalOpen(false);
      await invoke("hide_to_tray");
    } catch (error) {
      setQuoteError(String(error));
    } finally {
      setCloseBusy(false);
    }
  }

  async function handleConfirmQuit() {
    setCloseBusy(true);
    try {
      await invoke("confirm_quit");
    } finally {
      setCloseBusy(false);
    }
  }

  const quoteDirection = directionClass(quote?.changePercent ?? quote?.change);
  const openDirection =
    quote?.open !== null &&
    quote?.open !== undefined &&
    quote.previousClose !== null
      ? directionClass(quote.open - quote.previousClose)
      : "flat";
  const highDirection =
    quote?.high !== null &&
    quote?.high !== undefined &&
    quote.previousClose !== null
      ? directionClass(quote.high - quote.previousClose)
      : "flat";
  const lowDirection =
    quote?.low !== null &&
    quote?.low !== undefined &&
    quote.previousClose !== null
      ? directionClass(quote.low - quote.previousClose)
      : "flat";

  const staleErrorText = activeQuoteEntry?.staleError ?? (quote ? quoteError : "");

  const headerSession = mode === "trading"
    ? [marketSessions?.cn, marketSessions?.hk, marketSessions?.us].find((session) => session?.phase === "open") ?? marketSessions?.cn
    : mode === "board" || mode === "research" || mode === "scan" ? marketSessions?.cn : activeSession;
  const headerStatusText =
    chartView === "timeshare"
      ? timeshare.bundle
        ? `分时 · ${timeshare.bundle.sourceLabel}${timeshare.bundle.isMultiDay ? ` · ${timeshare.bundle.tradeDates.length}日` : ""}`
        : timeshare.loadingTimeshare
          ? "分时 · 加载中…"
          : "分时 · 未加载"
      : kline.loaded
        ? `${formatPeriodLabel(kline.loaded.period)} · ${kline.loaded.sourceLabel} · ${formatAdjustLabel(kline.loaded.actualAdjust)}`
        : kline.loadingInitial
          ? `${formatPeriodLabel(kline.requestedPeriod)} · 加载中…`
          : `${formatPeriodLabel(kline.requestedPeriod)} · 未加载`;

  return (
    <div className="app-shell">
      {/* Top App Bar (48px) */}
      <header className="app-header">
        <div className="brand">
          <span className="brand-mark" aria-hidden="true">
            <i />
            <i />
            <i />
          </span>
          <span className="brand-name">Rust Stock</span>
        </div>

        <div className="workbench-mode" role="group" aria-label="工作台模式">
          <button type="button" aria-pressed={mode === "stock"} onClick={() => setMode("stock")}>股票 · ETF</button>
          <button type="button" aria-pressed={mode === "fund"} onClick={() => {
            setFundOpened(true);
            setMode("fund");
          }}>基金</button>
          <button type="button" aria-pressed={mode === "board"} onClick={() => {
            setBoardOpened(true);
            setMode("board");
          }}>市场看板</button>
          <button type="button" aria-pressed={mode === "research"} onClick={openResearch}>资讯 · 异动
            {tdxStatus?.enabled ? <span className={`research-status-dot ${tdxStatus.markets.some((market) => market.error) ? "warning" : tdxStatus.trading ? "running" : ""}`} aria-label="通达信采集状态" /> : null}
          </button>
          <button type="button" aria-pressed={mode === "scan"} onClick={openScan}>扫描 · 回测
            {scanProgress !== null ? <span className="scan-job-indicator"><i className="scan-running-dot" />{scanProgress}%</span> : null}
          </button>
          <button type="button" aria-pressed={mode === "trading"} onClick={() => openTrading()}>交易 · 计划
            {planMonitor.data?.status.active || planMonitor.data?.status.unread.length ? <span
              className={"phase4e-running " + (planMonitor.data.status.unread.length ? "unread" : "")}
              aria-label={planMonitor.data.status.active + " 份生效计划，" + planMonitor.data.status.unread.length + " 条未读提醒"}>
              <i />{planMonitor.data.status.active}</span> : null}
          </button>
        </div>
        {mode === "stock" ? <div className="search-wrap" ref={searchWrapRef}>
          <form
            className="search-form"
            onSubmit={(event) => {
              event.preventDefault();
              void handleSearchSubmit();
            }}
          >
            <div className="search-box">
              <svg
                className="search-icon"
                viewBox="0 0 16 16"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.6"
                aria-hidden="true"
              >
                <circle cx="7" cy="7" r="4.8" />
                <path d="M10.7 10.7L14 14" strokeLinecap="round" />
              </svg>
              <input
                ref={searchInputRef}
                aria-label="搜索多市场股票、指数或 ETF 代码、名称或拼音"
                value={query}
                onFocus={() => {
                  if (currentSearchResults?.length) setSearchOpen(true);
                }}
                onChange={(event) => updateSearchQuery(event.currentTarget.value)}
                onKeyDown={(event) => {
                  const count = currentSearchResults?.length ?? 0;
                  if (!searchOpen || count === 0) return;
                  if (event.key === "ArrowDown") {
                    event.preventDefault();
                    setSearchHighlight((idx) =>
                      (idx + 1) % count,
                    );
                  } else if (event.key === "ArrowUp") {
                    event.preventDefault();
                    setSearchHighlight((idx) =>
                      (idx - 1 + count) % count,
                    );
                  }
                }}
                placeholder="搜索 A股 / 北交所 / 港美股 / 指数 / ETF，如 000001 / 02202 / 00700 / AAPL / 510300"
                disabled={!workspaceReady}
              />
              {query ? (
                <button
                  type="button"
                  className="search-clear"
                  aria-label="清空搜索"
                  onClick={() => {
                    updateSearchQuery("");
                    searchInputRef.current?.focus();
                  }}
                >
                  ×
                </button>
              ) : null}
              <span className="search-kbd" aria-hidden="true">
                /
              </span>
            </div>
            <button
              type="submit"
              className="search-submit"
              disabled={!workspaceReady || !query.trim()}
            >
              查询
            </button>
          </form>

          {searchOpen && currentSearchResults !== null ? (
            <div
              className="search-dropdown"
              role="listbox"
              aria-label="多市场搜索结果"
            >
              {currentSearchResults.length > 0 ? (
                currentSearchResults.map((item, idx) => {
                  const itemCode = instrumentDisplayCode(item);
                  const isFollowed = followedKeySet.has(instrumentKey(item));
                  const badge = marketBadgeInfo(item);
                  return (
                    <button
                      key={instrumentKey(item)}
                      type="button"
                      role="option"
                      aria-selected={idx === searchHighlight}
                      className={`search-option ${idx === searchHighlight ? "highlighted" : ""}`}
                      onMouseEnter={() => setSearchHighlight(idx)}
                      onClick={() => selectSearchResult(item)}
                    >
                      <div className="search-opt-left">
                        <span className={`watch-mkt ${badge.cssClass}`}>
                          {badge.short}
                        </span>
                        <span className="search-opt-name">{item.name}</span>
                        <span className="search-opt-code mono">{itemCode}</span>
                      </div>
                      <div className="search-opt-right">
                        {item.industry ? (
                          <span className="search-opt-industry">
                            {item.industry}
                          </span>
                        ) : null}
                        {item.cnspell ? (
                          <span className="search-opt-pinyin mono">
                            {item.cnspell}
                          </span>
                        ) : null}
                        {isFollowed ? (
                          <span className="search-opt-followed">已自选</span>
                        ) : null}
                      </div>
                    </button>
                  );
                })
              ) : (
                <div className="search-empty">
                  未找到匹配的股票、指数或 ETF（支持沪深北 A 股、港股、美股、指数及场内 ETF）
                </div>
              )}
            </div>
          ) : null}
        </div> : null}

        <div className={`header-meta ${mode !== "stock" ? "fund-header-meta" : ""}`}>
          {(activeInstrument && mode === "stock") || mode === "board" || mode === "research" || mode === "scan" || mode === "trading" ? (
            <span
              className={`header-session-pill ${headerSession?.phase ?? "closed"}`}
              title={headerSession
                ? `${headerSession.market} 交易所当地时间 ${headerSession.exchangeDate} ${headerSession.localTime} (${headerSession.timezoneAbbr})`
                : "交易所时段未知"}
            >
              <span
                className={`session-dot ${headerSession?.phase ?? "closed"}`}
                aria-hidden="true"
              />
              <span>{headerSession?.label ?? "交易时段未知"}</span>
            </span>
          ) : null}
          <button type="button" className={`header-signal-btn ${signalWaiting ? "waiting" : signalCount ? "running" : ""}`}
            onClick={() => signals.setOpen(true)} title={signalWaiting ? "休市待机或监控池为空" : "打开独立信号监控"}>
            ◉ 信号监控 {signals.pool.length} 只{signals.unread ? <span aria-label={`${signals.unread} 条未读`} className="signal-unread" /> : null}
          </button>
          <button
            type="button"
            className={`header-alert-pill ${
              unackEventsByKey.size > 0
                ? "triggered"
                : enabledAlertCount > 0
                  ? "active"
                  : ""
            }`}
            disabled={!activeInstrument}
            onClick={() => {
              setMode("stock");
              setAlertError("");
              setAlertNotice("");
              setAlertModalOpen(true);
            }}
            title="打开价位预警管理面板"
          >
            {unackEventsByKey.size > 0
              ? `⚡ 价位预警 ${unackEventsByKey.size}`
              : `🔔 价位预警 ${enabledAlertCount}`}
          </button>
          <button
            type="button"
            className="header-tray-btn"
            onClick={() => void handleHideToTray()}
            title="隐藏主窗口至系统托盘，后台继续运行"
          >
            ▾ 托盘
          </button>
          {mode === "stock" ? <span className="header-tag mono">{headerStatusText}</span> : null}
        </div>
      </header>

      {/* Main 2-Column Workbench */}
      <Activity mode={mode === "stock" ? "visible" : "hidden"}>
      <main className="workbench">
        {/* Left Watchlist Pane */}
        <aside
          className="watchlist-pane"
          style={{
            width: `${watchlistWidth}px`,
            flexBasis: `${watchlistWidth}px`,
          }}
          aria-labelledby="watchlist-title"
        >
          <div className="watchlist-header">
            <div className="watchlist-title-wrap">
              <h2 id="watchlist-title" className="watchlist-title">
                自选股
              </h2>
              {workspaceReady ? (
                <span className="watchlist-count num">
                  {watchlist.length} 只
                </span>
              ) : null}
            </div>
            {watchlist.length > 0 ? (
              <button
                type="button"
                className="watchlist-refresh-btn"
                onClick={() => void refreshWatchlistQuotesNow(watchlist)}
                title="立即批量刷新全部自选股实时报价"
              >
                刷新
              </button>
            ) : null}
          </div>

          {workspaceReady ? <>
            <div className="phase4e-watch-groups">
              <div role="group" aria-label="自选分组">
                <button type="button" className="phase4e-chip" aria-pressed={watchGroup === null} onClick={() => setWatchGroup(null)}>全部分组</button>
                {watchLabels.filter((label) => label.kind === "group").map((label) => <button type="button" className="phase4e-chip"
                  key={label.id} aria-pressed={watchGroup === label.id} onClick={() => setWatchGroup(label.id)}>{label.name}</button>)}
              </div>
              <button type="button" className="phase4e-link" onClick={() => setWatchDialog({ type: "management", kind: "group" })}>分组管理</button>
            </div>
            <div className="phase4e-watch-concepts">
              <select aria-label="概念筛选" value={watchConcept ?? ""} onChange={(event) => setWatchConcept(event.target.value ? Number(event.target.value) : null)}>
                <option value="">全部概念</option>
                {watchLabels.filter((label) => label.kind === "concept").map((label) => <option key={label.id} value={label.id}>{label.name}</option>)}
              </select>
              <button type="button" className="phase4e-link" onClick={() => setWatchDialog({ type: "management", kind: "concept" })}>概念管理</button>
              <button type="button" className="phase4e-link" disabled={!watchlist.length} onClick={() => setWatchDialog({ type: "overview" })}>⊞ 全览</button>
            </div>
            {watchAssetError ? <div className="phase4e-watch-error" role="alert">{watchAssetError} <button type="button" className="phase4e-link"
              onClick={() => void refreshWatchAssets()}>重试</button></div> : null}
          </> : null}
          {watchlist.length > 0 ? (
            <>
              <div
                className="mkt-filter-bar"
                role="tablist"
                aria-label="自选市场筛选"
              >
                {WATCHLIST_FILTERS.map((f) => (
                  <button
                    key={f.value}
                    type="button"
                    role="tab"
                    aria-selected={watchlistFilter === f.value}
                    className={`mkt-filter-btn ${watchlistFilter === f.value ? "active" : ""}`}
                    onClick={() => setWatchlistFilter(f.value)}
                  >
                    {f.label}
                  </button>
                ))}
              </div>
              <div className="watchlist-head-cols">
                <button type="button" className="phase4e-link" aria-pressed={watchSort === "manual"} onClick={() => setWatchSort("manual")}>名称 / 序</button>
                <span>最新价</span>
                <button type="button" className="phase4e-link" aria-pressed={watchSort !== "manual"} onClick={() => setWatchSort(watchSort === "change" ? "manual" : "change")}>
                  {watchSort === "pnl" ? "浮盈率" : "涨跌幅"}
                </button>
              </div>
              <div className="phase4e-watch-sort">
                {watchSort === "manual" ? <small>自定义序</small> : <><small>按{watchSort === "change" ? "涨跌幅" : "浮盈率"}降序</small>
                  <button type="button" className="phase4e-link" onClick={() => setWatchSort("manual")}>恢复自定义序</button></>}
                {watchSort !== "pnl" ? <button type="button" className="phase4e-link" onClick={() => setWatchSort("pnl")}>按浮盈率</button> : null}
              </div>
              <div className="watchlist-body" role="list" aria-label="自选标的">
                {filteredWatchlist.length > 0 ? (
                  filteredWatchlist.map((item, index) => {
                    const key = instrumentKey(item);
                    const itemCode = instrumentDisplayCode(item);
                    const isActive = key === activeKey;
                    const badge = marketBadgeInfo(item);
                    const itemEntry = quotesStore.byKey[key];
                    const itemQuote = itemEntry?.quote ?? null;
                    const rowDecimals = instrumentPriceDecimals(item, itemQuote);
                    const itemStale = Boolean(itemEntry?.staleError);
                    const rowDir = directionClass(
                      itemQuote?.changePercent ?? itemQuote?.change,
                    );
                    const itemEnabledAlerts = alertCounts.get(key) ?? 0;
                    const itemTriggered = unackEventsByKey.has(key);
                    const itemHolding = assetsByKey.get(key);
                    const calc = calculateHolding(itemHolding, itemQuote);
                    const movable = watchSort === "manual" && !watchAssetBusy;

                    return (
                      <div
                        key={key}
                        className={`watch-row ${isActive ? "active" : ""} ${itemStale ? "stale" : ""}`}
                        role="listitem"
                        onDragOver={(event) => { if (movable && dragWatchKey.current) { event.preventDefault(); event.dataTransfer.dropEffect = "move"; } }}
                        onDrop={(event) => {
                          if (!movable || !dragWatchKey.current) return;
                          event.preventDefault();
                          const source = dragWatchKey.current;
                          dragWatchKey.current = null;
                          void reorderWatch(source, index);
                        }}
                      >
                        {movable ? <span className="phase4e-drag-handle" title="拖动调整自选顺序" draggable
                          onDragStart={(event) => { dragWatchKey.current = key; event.dataTransfer.effectAllowed = "move"; event.dataTransfer.setData("text/plain", key); }}
                          onDragEnd={() => { dragWatchKey.current = null; }}>⋮⋮</span> : null}
                        <button
                          type="button"
                          className="watch-row-trigger"
                          title={
                            itemStale && itemQuote
                              ? `${itemQuote.time ? `行情时间 ${itemQuote.time}` : "行情时间未知"} · ${itemEntry?.staleError}`
                              : undefined
                          }
                          onClick={() => selectInstrument(item)}
                        >
                          <div className="watch-id">
                            <div className="watch-name-row">
                              <span className="watch-name">{item.name}</span>
                              {itemStale ? (
                                <span
                                  className="watch-stale-tag"
                                  title={itemEntry?.staleError ?? "报价刷新失败"}
                                >
                                  旧
                                </span>
                              ) : null}
                              {itemTriggered ? (
                                <span className="watch-bell triggered">
                                  已触发
                                </span>
                              ) : itemEnabledAlerts > 0 ? (
                                <span className="watch-bell">
                                  🔔 {itemEnabledAlerts}
                                </span>
                              ) : null}
                            </div>
                            <div className="watch-code">
                              <span className={`watch-mkt ${badge.cssClass}`}>
                                {badge.short}
                              </span>
                              <span>{itemCode}</span>
                            </div>
                            {itemHolding && itemHolding.shares > 0 ? <div className="phase4e-watch-position">
                              持{itemHolding.shares} · 本{formatPrice(itemHolding.costPrice || null, rowDecimals)} · <NumberCell value={calc.rate} percent sign />
                            </div> : null}
                            <WatchBadges asset={itemHolding} labels={watchLabels} max={2} />
                            {itemQuote?.extendedQuote ? (
                              <div className="watch-ext-sub mono">
                                {itemQuote.extendedQuote.label} $
                                {itemQuote.extendedQuote.price.toFixed(
                                  rowDecimals,
                                )}
                              </div>
                            ) : null}
                          </div>
                          <div className={`watch-price num ${rowDir}`}>
                            {itemQuote
                              ? formatPrice(itemQuote.price, rowDecimals)
                              : "—"}
                          </div>
                          <div className={`watch-pct num ${watchSort === "pnl" ? directionClass(calc.rate) : rowDir}`}>
                            {watchSort === "pnl" ? formatSignedPercent(calc.rate, 2)
                              : itemQuote ? formatSignedPercent(itemQuote.changePercent, 2) : "—"}
                          </div>
                        </button>
                        <WatchMenu stock={item} disabled={watchBusy !== null} actions={[
                          { label: "成本与持仓", run: () => setWatchDialog({ type: "holding", stock: item }) },
                          { label: "设置分组", run: () => setWatchDialog({ type: "membership", stock: item, kind: "group" }) },
                          { label: "设置概念", run: () => setWatchDialog({ type: "membership", stock: item, kind: "concept" }) },
                          { label: "记一笔交易", run: () => setTradingEditor({ type: "trade", seed: { instrument: item, price: effectivePrice(itemQuote ?? undefined) ?? undefined } }) },
                          { label: "新建操作计划", run: () => setTradingEditor({ type: "plan", instrument: item }) },
                          { label: "置顶", disabled: !movable || index === 0, run: () => void reorderWatch(key, 0) },
                          { label: "上移", disabled: !movable || index === 0, run: () => void reorderWatch(key, index - 1) },
                          { label: "下移", disabled: !movable || index === filteredWatchlist.length - 1, run: () => void reorderWatch(key, index + 1) },
                          { label: "取消自选", danger: true, run: () => void handleRemoveWatchItem(item) },
                        ]} />
                      </div>
                    );
                  })
                ) : (
                  <div className="watchlist-empty">
                    <p>当前筛选下暂无自选标的。</p>
                    <button
                      type="button"
                      className="quick-chip"
                      onClick={() => { setWatchlistFilter("ALL"); setWatchGroup(null); setWatchConcept(null); }}
                    >
                      查看全部自选（{watchlist.length}）
                    </button>
                  </div>
                )}
              </div>
            </>
          ) : workspaceReady ? (
            <div className="watchlist-body">
              <div className="watchlist-empty">
                <h3>自选列表为空</h3>
                <p>
                  可在顶部搜索 A 股 / 北交所 / 港美股 / 指数 / ETF（如 600519 / 00700 / AAPL / 510300），或点击下方将{" "}
                  <strong className="mono">{code}</strong> 加入自选。
                </p>
                {activeInstrument ? (
                  <button
                    type="button"
                    className="quick-chip"
                    disabled={watchBusy !== null}
                    onClick={() => void handleToggleFollow()}
                  >
                    + 加入 {activeInstrument.name}（{code}）
                  </button>
                ) : null}
              </div>
            </div>
          ) : (
            <div className="watchlist-body">
              <div className="watchlist-empty">
                <p>正在打开本地自选数据库…</p>
              </div>
            </div>
          )}

          {positionTotals.size ? <div className="phase4e-watch-total">
            {[...positionTotals].map(([currency, total]) => <div key={currency}>
              <strong>持仓 {total.count} 只</strong> · {currency} <NumberCell value={total.cost} />
              {total.marked ? <> · 浮盈 <NumberCell value={total.pnl} sign />（<NumberCell value={total.pnl / total.markedCost * 100} sign percent />）</> : null}
              {total.marked < total.count ? " · 部分暂无估值" : ""}
            </div>)}
          </div> : null}
          <div className="watchlist-footer">
            {quotesStore.lastRefreshError ? (
              <button
                type="button"
                className="watchlist-stale-retry"
                onClick={() => void refreshWatchlistQuotesNow(watchlist)}
                title={quotesStore.lastRefreshError}
              >
                上次更新 {quotesStore.lastRefreshAt ?? "—"} · 刷新失败（点击重试）
              </button>
            ) : quotesStore.lastRefreshAt ? (
              <span className="mono">
                腾讯(沪深北港) + 新浪(美) · {quotesStore.lastRefreshAt}
              </span>
            ) : (
              <span>本地自选 · SQLite 持久化</span>
            )}
          </div>
        </aside>

        {/* Draggable Pane Resizer */}
        <div
          className={`pane-resizer ${resizingPane ? "dragging" : ""}`}
          role="separator"
          aria-orientation="vertical"
          aria-label="调整自选栏宽度"
          title="拖动调整自选栏宽度"
          onMouseDown={startWatchlistResize}
        />

        {/* Right Detail Area: Quote on Top + Max-Space K-Line Chart */}
        <section className="detail-area" aria-label="行情与 K 线主区">
          {tradeJump ? <div className="board-return"><button type="button" onClick={() => openTrading(tradeJump.from)}>
            ← 返回 交易 · 计划 · {tradeTabs[tradeJump.from]}</button></div> : null}
          {researchContext ? <div className="board-return"><button type="button" onClick={openResearch}>← 返回 资讯 · 异动 · {researchContext}</button></div> : null}
          {scanReturn ? <div className="board-return"><button type="button" onClick={openScan}>← 返回 扫描 · 回测 · {scanReturn}</button>
            {scanFocus ? <span>{scanFocus.time}</span> : null}</div> : null}
          {signalReturn ? <div className="board-return"><button type="button" onClick={() => {
            setSignalTab(signalReturn); setSignalFocus(null); setSignalReturn(null); signals.setOpen(true);
          }}>← 返回{signalReturn === "stats" ? "信号收益统计" : signalReturn === "pool" ? "信号监控池" : "信号流水"}</button>
            {signalFocus ? <span> {signalLabels[signalFocus.signal.kind]} · {signalFocus.signal.time}</span> : null}</div> : null}
          {signalJumpError ? <div className="board-return" role="alert">{signalJumpError}</div> : null}
          {boardContext ? (
            <div className="board-return">
              <button type="button" onClick={() => setMode("board")}>← 返回 市场看板 · {boardContext}</button>
            </div>
          ) : null}
          {displayInstrument ? (
            <div className="detail-content">
              {/* Top Quote Region */}
              <div
                className="quote-panel"
                ref={orderbookWrapRef}
                aria-labelledby="stock-title"
              >
                <div className="quote-main-row">
                  <div className="quote-identity-price">
                    <div className="stock-id-block">
                      <h1 id="stock-title" className="stock-name">
                        {quote?.name ?? displayInstrument.name}
                      </h1>
                      <span className="stock-code">{code}</span>
                      {activeBadge ? (
                        <span
                          className={`stock-market-pill mkt-${activeBadge.cssClass}`}
                        >
                          {activeBadge.full}
                        </span>
                      ) : null}
                      {displayInstrument.industry ? (
                        <span className="stock-market-pill">
                          {displayInstrument.industry}
                        </span>
                      ) : null}
                      <span className="stock-market-pill mono">
                        {formatTimezoneLabel(
                          quote?.timezone ?? displayInstrument.timezone,
                          activeSession,
                        )}
                      </span>
                    </div>

                    <div className="price-hero" aria-live="polite">
                      <span className={`price-value num ${quoteDirection}`}>
                        {quote
                          ? formatMoneyPrice(
                              quote.price,
                              activeCurrency,
                              activeDecimals,
                            )
                          : "—"}
                      </span>
                      <span
                        className={`price-change-group num ${quoteDirection}`}
                      >
                        <span>
                          {quote
                            ? formatSignedPrice(quote.change, activeDecimals)
                            : "—"}
                        </span>
                        <span>
                          {quote
                            ? formatSignedPercent(quote.changePercent, 2)
                            : ""}
                        </span>
                      </span>
                      {quote?.extendedQuote ? (
                        <span
                          className={`ext-hours-chip mono ${directionClass(
                            quote.extendedQuote.changePercent ??
                              quote.extendedQuote.change,
                          )}`}
                          title={`${quote.extendedQuote.label}最新价 · ${quote.extendedQuote.time}`}
                        >
                          {formatExtendedHoursSummary(
                            quote.extendedQuote,
                            activeDecimals,
                          )}
                        </span>
                      ) : null}
                    </div>
                  </div>

                  <div className="quote-right-controls">
                    <div
                      className={`quote-provenance ${staleErrorText && quote ? "stale" : ""}`}
                      aria-label="报价来源与时间"
                    >
                      <span className="prov-source-tag">
                        <span className="prov-dot" aria-hidden="true" />
                        <span>{quote?.source ?? "实时行情"}</span>
                      </span>
                      <span className="prov-divider" aria-hidden="true" />
                      {staleErrorText && quote ? (
                        <button
                          type="button"
                          className="stale-retry-btn mono"
                          title={staleErrorText}
                          onClick={() =>
                            void loadQuote(activeKey, selectionSeqRef.current)
                          }
                        >
                          {quote.time ? `行情时间 ${quote.time}` : "行情时间未知"} · 刷新失败（点击重试）
                        </button>
                      ) : (
                        <span className="mono">
                          {quote?.tradingDate && quote.time ? (
                            <time
                              dateTime={`${quote.tradingDate}T${quote.time}`}
                            >
                              {quote.tradingDate} {quote.time} (
                              {formatProvenanceTimezoneShort(
                                quote.timezone,
                                activeSession,
                              )}
                              )
                            </time>
                          ) : quote ? (
                            "行情时间未知"
                          ) : quoteBusy ? (
                            "正在拉取实时行情…"
                          ) : (
                            "尚未刷新"
                          )}
                        </span>
                      )}
                    </div>

                    <div className="quote-actions">
                      <button
                        type="button"
                        className="btn-warn"
                        onClick={() => {
                          setAlertError("");
                          setAlertNotice("");
                          setAlertModalOpen(true);
                        }}
                      >
                        🔔 价位预警
                        {activeEnabledAlertsCount > 0
                          ? ` (${activeEnabledAlertsCount})`
                          : ""}
                      </button>
                      <button
                        type="button"
                        className="btn-secondary"
                        disabled={quoteBusy}
                        onClick={() =>
                          void loadQuote(activeKey, selectionSeqRef.current)
                        }
                      >
                        {quoteBusy ? (
                          <>
                            <span className="spinner" aria-hidden="true" />
                            <span>查询中…</span>
                          </>
                        ) : quote ? (
                          "刷新报价"
                        ) : (
                          "查询报价"
                        )}
                      </button>
                      <button
                        type="button"
                        className={
                          followed ? "btn-secondary followed" : "btn-primary"
                        }
                        disabled={watchBusy !== null}
                        onClick={() => void handleToggleFollow()}
                      >
                        {watchBusy === "follow"
                          ? "添加中…"
                          : watchBusy === "remove"
                            ? "移除中…"
                            : followed
                              ? "已加自选 ✓"
                              : "+ 加入自选"}
                      </button>
                    </div>
                  </div>
                </div>

                <div className="phase4e-quote-tools">
                  <div>{followed ? <><WatchBadges asset={activeHolding} labels={watchLabels} />
                    <button type="button" className="phase4e-chip group" onClick={() => setWatchDialog({ type: "membership", stock: displayInstrument, kind: "group" })}>+ 分组</button>
                    <button type="button" className="phase4e-chip concept" onClick={() => setWatchDialog({ type: "membership", stock: displayInstrument, kind: "concept" })}>+ 概念</button></> : null}</div>
                  <div>{followed ? <button type="button" className="btn-secondary" onClick={() => setWatchDialog({ type: "holding", stock: displayInstrument })}>成本/持仓</button> : null}
                    <button type="button" className="btn-secondary" disabled={!workspaceReady} onClick={() => setTradingEditor({ type: "trade",
                      seed: { instrument: displayInstrument, price: effectivePrice(quote ?? undefined) ?? undefined, stopLoss: activeHolding?.stopLoss, takeProfit: activeHolding?.takeProfit } })}>记一笔</button>
                    <button type="button" className="btn-secondary" disabled={!workspaceReady} onClick={() => setTradingEditor({ type: "plan", instrument: displayInstrument })}>计划</button></div>
                </div>
                <HoldingStrip holding={activeHolding} quote={quote} />

                {searchError || (quoteError && !quote) ? (
                  <div className="quote-error-bar" role="alert">
                    <span>{searchError || quoteError}</span>
                    <button
                      type="button"
                      className="quote-error-close"
                      aria-label="关闭提示"
                      onClick={() => {
                        setSearchError("");
                        setQuoteError("");
                      }}
                    >
                      ×
                    </button>
                  </div>
                ) : null}

                {activeFocusEvent ? (
                  <div className="alert-focus-banner" role="status">
                    <span>
                      ⚡{" "}
                      {activeFocusEvent.alertId === 0 ? "测试通知" : "预警触发"}
                      ：{activeFocusEvent.name}（{activeFocusEvent.tsCode}）在{" "}
                      <strong className="mono">
                        {activeFocusEvent.triggeredAtText}
                      </strong>{" "}
                      现价{" "}
                      <strong className="mono">
                        {formatMoneyPrice(
                          activeFocusEvent.triggerPrice,
                          instrumentCurrency(activeFocusEvent),
                          alertPriceDecimals(activeFocusEvent, activeFocusEvent.triggerPrice),
                        )}
                      </strong>
                      {activeFocusEvent.alertId === 0
                        ? "（通知与托盘定位验证）"
                        : ` 触及 ${formatAlertRuleThreshold(
                            activeFocusEvent.ruleType,
                            activeFocusEvent.threshold,
                            instrumentCurrency(activeFocusEvent),
                            alertPriceDecimals(activeFocusEvent, activeFocusEvent.threshold),
                          )}（来源：${activeFocusEvent.source}）`}
                    </span>
                    <button
                      type="button"
                      className="btn-secondary alert-ack-btn"
                      onClick={() =>
                        void handleAcknowledgeEvent(activeFocusEvent.id)
                      }
                    >
                      知道了
                    </button>
                  </div>
                ) : null}

                <div className="quote-metrics-row">
                  <div className="metrics-list">
                    <span className="metric-item">
                      <span className="metric-label">今开</span>
                      <span className={`metric-val num ${openDirection}`}>
                        {formatPrice(quote?.open, activeDecimals)}
                      </span>
                    </span>
                    <span className="metric-item">
                      <span className="metric-label">昨收</span>
                      <span className="metric-val num">
                        {formatPrice(quote?.previousClose, activeDecimals)}
                      </span>
                    </span>
                    <span className="metric-item">
                      <span className="metric-label">最高</span>
                      <span className={`metric-val num ${highDirection}`}>
                        {formatPrice(quote?.high, activeDecimals)}
                      </span>
                    </span>
                    <span className="metric-item">
                      <span className="metric-label">最低</span>
                      <span className={`metric-val num ${lowDirection}`}>
                        {formatPrice(quote?.low, activeDecimals)}
                      </span>
                    </span>
                    <span className="metric-item">
                      <span className="metric-label">量比</span>
                      <span className="metric-val num">
                        {formatPrice(quote?.volumeRatio, 2)}
                      </span>
                    </span>
                  </div>

                  <div className="quick-index-strip" role="group" aria-label="快捷指数">
                    <span className="quick-index-label">快捷指数</span>
                    {QUICK_INDEXES.map((idxItem) => {
                      const idxKey = instrumentKey(idxItem);
                      const isActiveQuick = activeKey === idxKey;
                      return (
                        <button
                          key={idxKey}
                          type="button"
                          className={`quick-index-pill ${isActiveQuick ? "active" : ""}`}
                          aria-pressed={isActiveQuick}
                          title={
                            quickIndexKey === idxKey
                              ? `再次点击退出 ${idxItem.name}，返回原标的`
                              : `快速查看 ${idxItem.name}（${instrumentDisplayCode(idxItem)}）`
                          }
                          onClick={() => handleToggleQuickIndex(idxItem)}
                        >
                          {idxItem.shortLabel}
                        </button>
                      );
                    })}
                  </div>

                  {activeHasOrderbook ? (
                    <button
                      type="button"
                      className="orderbook-toggle"
                      disabled={!quote}
                      aria-expanded={orderbookOpen}
                      onClick={() => setOrderbookOpen((open) => !open)}
                    >
                      <span>五档盘口</span>
                      <span aria-hidden="true">{orderbookOpen ? "▴" : "▾"}</span>
                    </button>
                  ) : (
                    <button
                      type="button"
                      className="orderbook-toggle unsupported"
                      disabled
                      title="港股、美股及指数暂不提供 A 股五档盘口"
                    >
                      <span>无五档盘口</span>
                    </button>
                  )}
                </div>

                {orderbookOpen && quote && activeHasOrderbook ? (
                  <OrderBookPopover
                    quote={quote}
                    priceDecimals={activeDecimals}
                    onClose={() => setOrderbookOpen(false)}
                  />
                ) : null}
              </div>

              {/* Multi-Period K-Line or Timeshare + Tick-by-Tick Region */}
              {chartView === "timeshare" ? (
                <TimesharePanel
                  code={code}
                  currency={activeCurrency}
                  priceDecimals={activeDecimals}
                  quickIndexReturnLabel={
                    quickIndexOverride && activeInstrument
                      ? activeInstrument.name
                      : null
                  }
                  state={timeshare}
                  activeAlertCount={activeEnabledAlertsCount}
                  hasTriggeredAlert={unackEventsByKey.has(activeKey)}
                  onSelectKlinePeriod={handleSelectKlinePeriodFromTimeshare}
                  onSwitchToAuction={handleSwitchToAuction}
                  onModeChange={handleTimeshareModeChange}
                  onForceRefresh={() => handleTimeshareRefresh(true)}
                  onRefresh={() => handleTimeshareRefresh(false)}
                  onToggleAutoRefresh={() =>
                    setTimeshare((prev) => ({
                      ...prev,
                      autoRefresh: !prev.autoRefresh,
                    }))
                  }
                  onToggleTickPane={() =>
                    setTimeshare((prev) => ({
                      ...prev,
                      tickPaneOpen: !prev.tickPaneOpen,
                    }))
                  }
                  onTierFilterChange={(tier: TickTierFilter) =>
                    setTimeshare((prev) => ({
                      ...prev,
                      tierFilter: tier,
                      tickPage: 1,
                    }))
                  }
                  onTickPageChange={(page: number) =>
                    setTimeshare((prev) => ({
                      ...prev,
                      tickPage: page,
                    }))
                  }
                  onOpenAlerts={() => {
                    setAlertError("");
                    setAlertNotice("");
                    setAlertModalOpen(true);
                  }}
                  onExitQuickIndex={
                    quickIndexOverride
                      ? () => handleToggleQuickIndex(quickIndexOverride)
                      : undefined
                  }
                />
              ) : null}
              {auctionOpened && displayInstrument ? <div className="kline-preserved" hidden={chartView !== "auction"}>
                <AuctionPanel key={activeKey} instrumentKey={activeKey} market={displayInstrument.market}
                  active={chartView === "auction"} decimals={activeDecimals} previousClose={quote?.previousClose ?? null} quoteDate={quote?.tradingDate}
                  onTimeshare={handleSwitchToTimeshare} onPeriod={handleSelectKlinePeriodFromTimeshare}
                  onReturnIndex={quickIndexOverride ? () => handleToggleQuickIndex(quickIndexOverride) : undefined}
                />
              </div> : null}
              <div className="kline-preserved" hidden={chartView !== "kline"}>
                <DailyKlineChart
                  code={code}
                  activeKey={activeKey}
                  stockName={quote?.name ?? displayInstrument?.name}
                  currency={activeCurrency}
                  priceDecimals={activeDecimals}
                  hideAdjust={hideAdjust}
                  quickIndexReturnLabel={
                    quickIndexOverride && activeInstrument
                      ? activeInstrument.name
                      : null
                  }
                  bars={kline.bars}
                  loaded={kline.loaded}
                  updateMeta={kline.updateMeta}
                  requestedPeriod={kline.requestedPeriod}
                  requestedAdjust={kline.requestedAdjust}
                  loadingInitial={kline.loadingInitial}
                  loadingMore={kline.loadingMore}
                  initialError={kline.initialError}
                  pageError={kline.pageError}
                  pageErrorRequiresReload={kline.pageErrorRequiresReload}
                  pageErrorReloadSource={kline.pageErrorReloadSource}
                  pageErrorReloadSourceLabel={kline.pageErrorReloadSourceLabel}
                  pageFeedback={kline.pageFeedback}
                  alerts={activeAlertsForInstrument}
                  referencePrices={referencePrices}
                  recentEvents={recentEvents}
                  onPeriodChange={handlePeriodChange}
                  onAdjustChange={handleAdjustChange}
                  onSwitchToTimeshare={handleSwitchToTimeshare}
                  onSwitchToAuction={handleSwitchToAuction}
                  active={chartView === "kline"}
                  signalSettings={signals.settings}
                  onSignalSettings={(settings) => void signals.saveSettings(settings)}
                  signalFocus={signalFocus}
                  scanFocus={scanFocus}
                  recentSignals={signals.recent}
                  onExitQuickIndex={
                    quickIndexOverride
                      ? () => handleToggleQuickIndex(quickIndexOverride)
                      : undefined
                  }
                  onReload={() => {
                    const pin = kline.loaded?.pinnedSource ?? undefined;
                    const period = kline.requestedPeriod;
                    void loadInitialKline(
                      activeKey,
                      code,
                      period,
                      kline.requestedAdjust,
                      selectionSeqRef.current,
                      pin,
                      pin
                        ? Math.max(defaultLimitForPeriod(period), kline.bars.length)
                        : undefined,
                    );
                  }}
                  onReloadWithSource={(source) => {
                    const period = kline.requestedPeriod;
                    const targetLimit = computeSourceSwitchReloadLimit(
                      klineStateRef.current.bars.length,
                      defaultLimitForPeriod(period),
                    );
                    void loadInitialKline(
                      activeKey,
                      code,
                      period,
                      kline.requestedAdjust,
                      selectionSeqRef.current,
                      source,
                      targetLimit,
                    );
                  }}
                  onLoadEarlier={loadEarlierKline}
                  onOpenAlerts={() => {
                    setAlertError("");
                    setAlertNotice("");
                    setAlertModalOpen(true);
                  }}
                />
              </div>
            </div>
          ) : (
            <div className="startup-panel">
              {startupError ? (
                <div className="startup-card">
                  <p className="startup-error" role="alert">
                    {startupError}
                  </p>
                  <button
                    type="button"
                    className="btn-secondary"
                    onClick={() => {
                      setStartupError("");
                      setStartupAttempt((attempt) => attempt + 1);
                    }}
                  >
                    重试
                  </button>
                </div>
              ) : (
                <div className="startup-card" role="status">
                  <span className="spinner large" aria-hidden="true" />
                  <p>正在打开本地数据库…</p>
                </div>
              )}
            </div>
          )}
        </section>
      </main>
      </Activity>

      {fundOpened ? (
        <Activity mode={mode === "fund" ? "visible" : "hidden"}>
          <Suspense fallback={<main className="workbench" role="status">正在打开基金工作台…</main>}>
            <FundWorkbench searchInput={fundSearchInputRef} />
          </Suspense>
        </Activity>
      ) : null}

      {boardOpened ? (
        <Activity mode={mode === "board" ? "visible" : "hidden"}>
          <Suspense fallback={<main className="workbench" role="status">正在打开市场看板…</main>}>
            <MarketBoard onOpenInstrument={(instrument, context) => {
              selectInstrument(instrument);
              setBoardContext(context);
              setMode("stock");
            }} />
          </Suspense>
        </Activity>
      ) : null}

      {researchOpened ? <Activity mode={mode === "research" ? "visible" : "hidden"}>
        <Suspense fallback={<main className="workbench" role="status">正在打开资讯与异动工作台…</main>}>
          <ResearchWorkbench tab={researchTab} setTab={setResearchTab} open={openResearchStock} follow={followResearchStock}
            followed={followedKeySet} trading={marketSessions?.cn.phase === "open"} status={tdxStatus} toggle={toggleTdx}
            statusError={tdxStatusError} showTdx={showTdx} navigationError={researchNavigationError} />
        </Suspense>
      </Activity> : null}

      {scanOpened ? <Suspense fallback={<main className="workbench" role="status">正在打开扫描与回测工作台…</main>}>
        <ScanWorkbench visible={mode === "scan"} enabled={isTauriRuntime()} open={openScanStock} onNavigationChange={cancelScanNavigation}
          navigationError={scanNavigationError} onProgress={setScanProgress} followed={followedKeySet} monitored={monitoredKeySet}
          follow={(stock) => followResearchStock(stock.market, stock.code)}
          monitor={async (stock, period) => {
            const added = await signals.changePool(stockKey(stock), [period]);
            if (!added) throw new Error("添加监控标的失败，请在信号监控中查看状态。");
          }} />
      </Suspense> : null}

      {tradingOpened ? <Suspense fallback={mode === "trading" ? <main className="workbench" role="status">正在打开交易与计划工作台…</main> : null}>
        <TradingWorkbench enabled={workspaceReady} visible={mode === "trading"} tab={tradingTab} onTab={setTradingTab} journalVersion={journalVersion}
          plans={planMonitor.data} error={planMonitor.error || startupError} sessions={marketSessions} detailId={planDetail} onDetail={setPlanDetail}
          refreshPlans={() => void reloadPlans()} openChannels={() => { setSignalTab("channels"); signals.setOpen(true); }}
          edit={setTradingEditor} jump={openTradingStock} />
      </Suspense> : null}
      {tradingEditor ? <Suspense fallback={<div className="signal-loading" role="status">正在打开表单…</div>}>
        <TradingEditors draft={tradingEditor} close={() => setTradingEditor(null)} saved={(type) => {
          setTradingEditor(null);
          if (type === "trade") setJournalVersion((value) => value + 1);
          else void reloadPlans();
        }} />
      </Suspense> : null}
      {watchDialog ? <WatchAssetDialogs dialog={watchDialog} assets={assetsByKey} labels={watchLabels} stocks={filteredWatchlist} quotes={quotesStore}
        alertKeys={alertCounts} onStock={selectInstrument} onDialog={setWatchDialog} change={changeWatchAssets} /> : null}
      {planMonitor.data?.status.unread.length ? <aside className="phase4e-banner" aria-label="操作计划提醒">
        <header><strong>操作计划提醒</strong><button className="phase4e-link" type="button" onClick={() => void planMonitor.acknowledge(null)}>全部已读</button></header>
        {planMonitor.data.status.unread.slice(0, 4).map((event) => <button type="button" key={event.id} onClick={() => {
          setPlanDetail(event.planId); openTrading("plans"); void planMonitor.acknowledge(event.id);
        }}><span className={"phase4e-tag " + event.rule}>{ruleLabels[event.rule]}</span>
          <span>{event.title} · <NumberCell value={event.price} />　查看 ↗</span></button>)}
      </aside> : null}

      {tdxEvents.length ? <aside className="research-toast" aria-label="通达信异动提醒">
        <header><strong>通达信异动（{tdxEvents.length} 条）</strong><span className="research-tag">通达信</span>
          <button type="button" className="research-toast-link" onClick={openTdxStats}>查看统计</button>
          <button type="button" className="research-toast-link" onClick={() => setTdxEvents([])}>关闭</button>
        </header>
        <div className="research-toast-rows">{tdxEvents.map((row) => <button type="button" className={tone(row.direction)} onClick={() => {
          setResearchOpened(true); setResearchTab("unusual"); setShowTdx((value) => value + 1);
          openResearchStock(row.market, row.code, "通达信异动 · 统计");
        }} key={eventKey(row)}>{row.time}　{row.code}　{row.name}　{row.typeName}　{row.value}</button>)}</div>
      </aside> : null}

      <button type="button" className="signal-edge" onClick={() => signals.setOpen(true)}>信号监控{signals.unread ? <span className="signal-unread" /> : null}</button>
      {signals.banner.length ? <aside className="signal-banner" aria-label="技术信号提醒">
        <header><strong>技术信号 · {signals.banner.length} 条</strong><button type="button" onClick={() => {
          cancelSignalNavigation(); setSignalTab("feed"); signals.setBanner([]); signals.setOpen(true);
        }}>信号流水</button><button type="button" onClick={() => {
          cancelSignalNavigation();
          signals.setBanner([]);
        }} aria-label="关闭技术信号提醒">×</button></header>
        {signals.banner.map((row) => <button type="button" key={row.id} onClick={() => openSignalChart(row.instrumentKey, row.period, row, "feed")}>
          <span className="signal-kind" style={{ background: signalColors[row.signal.kind] }}>{signalLabels[row.signal.kind]}</span>
          <span>{row.name} · {row.periodLabel} · {signalPrice(row.signal.price)}　看 K 线 ↗</span>
        </button>)}
      </aside> : null}
      {signals.opened ? <Suspense fallback={<div className="signal-loading" role="status">正在打开信号监控…</div>}>
        <SignalMonitorDrawer monitor={signals} tab={signalTab} onTab={(tab) => {
          cancelSignalNavigation();
          setSignalTab(tab);
        }} onClose={() => {
          cancelSignalNavigation();
          signals.setOpen(false);
        }} onOpen={openSignalChart} onOpenScan={openScan} />
      </Suspense> : null}
      {signals.testBanner ? <aside className="signal-banner signal-test-banner" role="status">
        <header><strong>本地信号通知测试</strong><button type="button" onClick={() => signals.setTestBanner(false)} aria-label="关闭本地测试提示">×</button></header>
      </aside> : null}

      {displayInstrument ? (
        <AlertModal
          open={alertModalOpen}
          instrument={displayInstrument}
          quote={quote}
          alerts={alerts}
          allowAfterHoursAlerts={allowAfterHoursAlerts}
          busy={alertBusy}
          error={alertError}
          notice={alertNotice}
          onClose={() => setAlertModalOpen(false)}
          onCreate={handleCreateAlert}
          onToggle={handleToggleAlert}
          onDelete={handleDeleteAlert}
          onSetAfterHours={handleSetAfterHours}
          onSendTestNotification={handleSendTestNotification}
          onSelectInstrument={handleSelectInstrumentByCode}
        />
      ) : null}

      <CloseConfirmModal
        open={closeModalOpen}
        enabledAlertCount={enabledAlertCount}
        signalCount={signalCount}
        unusualCount={tdxStatus?.enabled ? tdxStatus.markets.length : 0}
        planCount={planMonitor.data?.status.active ?? 0}
        busy={closeBusy}
        onCancel={() => setCloseModalOpen(false)}
        onHideToTray={handleHideToTray}
        onConfirmQuit={handleConfirmQuit}
      />
    </div>
  );
}

export default App;
