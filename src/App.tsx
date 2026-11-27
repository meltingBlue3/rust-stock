import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import {
  AlertModal,
  type CreateAlertPayload,
} from "./components/AlertModal.tsx";
import { CloseConfirmModal } from "./components/CloseConfirmModal.tsx";
import { DailyKlineChart } from "./components/DailyKlineChart.tsx";
import {
  DEFAULT_INITIAL_LIMIT,
  DEFAULT_PAGE_LIMIT,
  applyEarlierKlineSuccess,
  applyInitialKlineFailure,
  applyInitialKlineSuccess,
  beginInitialKlineRequest,
  beginStockSwitchKlineRequest,
  computeSourceSwitchReloadLimit,
  createEmptyKlineState,
  directionClass,
  formatAdjustLabel,
  formatPrice,
  formatSignedPercent,
  formatSignedPrice,
  previousCalendarDate,
  type KlineViewState,
} from "./kline.ts";
import {
  createEmptyQuotesStore,
  formatAlertRuleThreshold,
  instrumentDisplayCode,
  instrumentKey,
  markQuotesRefreshError,
  mergeQuoteBatch,
  mergeQuoteSingle,
  type QuotesStore,
} from "./quotes.ts";
import type {
  Adjust,
  AlertEvent,
  DailyKLinePage,
  FocusAlertPayload,
  Instrument,
  PriceAlert,
  Quote,
  QuotesRefreshErrorPayload,
  QuotesUpdatedPayload,
  Workspace,
} from "./types.ts";
import "./App.css";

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

function marketLabel(market: string): string {
  switch (market.toUpperCase()) {
    case "SZ":
      return "深市 A 股";
    case "SH":
      return "沪市 A 股";
    case "BJ":
      return "北交所";
    default:
      return market;
  }
}

function marketShort(market: string): string {
  switch (market.toUpperCase()) {
    case "SZ":
      return "深";
    case "SH":
      return "沪";
    case "BJ":
      return "北";
    default:
      return market;
  }
}

function OrderBookPopover({
  quote,
  onClose,
}: {
  quote: Quote;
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
                  {formatPrice(level.price)}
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
                {formatPrice(quote.price)}
              </strong>{" "}
              · 昨收{" "}
              <span className="num">{formatPrice(quote.previousClose)}</span>
            </td>
          </tr>
          {quote.bids.map((level, index) => {
            const widthPct =
              level.lots !== null ? Math.round((level.lots / maxLots) * 78) : 0;
            return (
              <tr key={`bid-${index}`}>
                <td>买{levelNames[index]}</td>
                <td className={`num price-cell ${priceDirection(level.price)}`}>
                  {formatPrice(level.price)}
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
  const [workspaceReady, setWorkspaceReady] = useState(false);
  const [startupError, setStartupError] = useState("");
  const [startupAttempt, setStartupAttempt] = useState(0);

  const [activeInstrument, setActiveInstrument] = useState<Instrument | null>(
    null,
  );
  const [watchlist, setWatchlist] = useState<Instrument[]>([]);
  const [alerts, setAlerts] = useState<PriceAlert[]>([]);
  const [recentEvents, setRecentEvents] = useState<AlertEvent[]>([]);
  const [allowAfterHoursAlerts, setAllowAfterHoursAlerts] = useState(false);

  const [quotesStore, setQuotesStore] = useState<QuotesStore>(() =>
    createEmptyQuotesStore(),
  );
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

  const [kline, setKline] = useState<KlineViewState>(() =>
    createEmptyKlineState("qfq"),
  );
  const [watchlistWidth, setWatchlistWidth] = useState(264);
  const [resizingPane, setResizingPane] = useState(false);

  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const searchWrapRef = useRef<HTMLDivElement | null>(null);
  const orderbookWrapRef = useRef<HTMLDivElement | null>(null);

  // Unified request ownership: `selectionSeqRef` binds quote and K-line together
  // per active stock selection so superseded slow responses can never cross-wire.
  const selectionSeqRef = useRef(0);
  const searchSubmitSeqRef = useRef(0);
  const quoteReqSeqRef = useRef(0);
  const klineReqSeqRef = useRef(0);
  const klineStateRef = useRef(kline);
  klineStateRef.current = kline;
  const activeCodeRef = useRef("");
  const watchlistRef = useRef(watchlist);
  watchlistRef.current = watchlist;
  const alertsRef = useRef(alerts);
  alertsRef.current = alerts;

  const code = activeInstrument ? instrumentDisplayCode(activeInstrument) : "";
  activeCodeRef.current = code;

  const activeQuoteEntry = activeInstrument
    ? quotesStore.byKey[instrumentKey(activeInstrument)]
    : undefined;
  const quote = activeQuoteEntry?.quote ?? null;

  const loadQuote = useCallback(async (input: string, selectionId: number) => {
    const reqId = ++quoteReqSeqRef.current;
    const isCurrent = () =>
      selectionSeqRef.current === selectionId &&
      quoteReqSeqRef.current === reqId;

    setQuoteBusy(true);
    setQuoteError("");
    try {
      const nextQuote = await invoke<Quote>("quote_stock", { input });
      if (!isCurrent()) {
        return null;
      }
      setQuotesStore((prev) =>
        mergeQuoteSingle(prev, nextQuote, nowTimeString()),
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
      const inputs = items.map((item) => instrumentDisplayCode(item));
      const requestedKeys = items.map((item) => instrumentKey(item));
      try {
        const quotes = await invoke<Quote[]>("quote_batch", { inputs });
        setQuotesStore((prev) =>
          mergeQuoteBatch(
            prev,
            quotes,
            nowTimeString(),
            prev.tradingSession,
            requestedKeys,
          ),
        );
      } catch (error) {
        setQuotesStore((prev) =>
          markQuotesRefreshError(prev, String(error), nowTimeString()),
        );
      }
    },
    [],
  );

  const loadInitialKline = useCallback(
    async (
      input: string,
      adjust: Adjust,
      selectionId: number,
      pinnedSource?: string,
      limitOverride?: number,
    ) => {
      const reqId = ++klineReqSeqRef.current;
      const isCurrent = () =>
        selectionSeqRef.current === selectionId &&
        klineReqSeqRef.current === reqId;

      setKline((prev) => beginInitialKlineRequest(prev, adjust));

      try {
        const page = await invoke<DailyKLinePage>("daily_kline", {
          input,
          adjust,
          limit: limitOverride ?? DEFAULT_INITIAL_LIMIT,
          source: pinnedSource ?? null,
        });
        if (!isCurrent()) return;
        setKline((prev) => applyInitialKlineSuccess(prev, page));
      } catch (error) {
        if (!isCurrent()) return;
        setKline((prev) =>
          applyInitialKlineFailure(prev, adjust, String(error), input),
        );
      }
    },
    [],
  );

  const selectInstrument = useCallback(
    (target: Instrument) => {
      const targetCode = instrumentDisplayCode(target);
      const selectionId = ++selectionSeqRef.current;
      const adjust = klineStateRef.current.requestedAdjust;

      setActiveInstrument(target);
      setOrderbookOpen(false);
      setSearchOpen(false);
      setSearchError("");
      setQuoteError("");
      setKline((prev) => beginStockSwitchKlineRequest(prev, adjust));

      void loadQuote(targetCode, selectionId);
      void loadInitialKline(targetCode, adjust, selectionId);
    },
    [loadQuote, loadInitialKline],
  );

  const loadEarlierKline = useCallback(async (origin: "drag" | "button") => {
    const current = klineStateRef.current;
    const loaded = current.loaded;
    const currentCode = loaded?.code ?? activeCodeRef.current;
    if (
      !currentCode ||
      !loaded ||
      current.loadingInitial ||
      current.loadingMore ||
      !loaded.hasMore ||
      current.bars.length === 0
    ) {
      return;
    }

    const beforeDate =
      loaded.nextBeforeDate ??
      (loaded.oldestTradingDate
        ? previousCalendarDate(loaded.oldestTradingDate)
        : null);
    if (!beforeDate) {
      setKline((prev) =>
        prev.loaded
          ? {
              ...prev,
              loaded: { ...prev.loaded, hasMore: false, nextBeforeDate: null },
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

    const adjust = loaded.actualAdjust;
    const sourceLabel = loaded.sourceLabel;
    const oldestBefore = loaded.oldestTradingDate ?? beforeDate;

    setKline((prev) => ({
      ...prev,
      loadingMore: true,
      pageError: "",
      pageErrorRequiresReload: false,
      pageErrorReloadSource: null,
      pageErrorReloadSourceLabel: null,
      pageFeedback: {
        type: "loading",
        text: `正在向 ${sourceLabel} 请求 ${oldestBefore} 之前日 K…`,
      },
    }));

    try {
      const page = await invoke<DailyKLinePage>("daily_kline", {
        input: currentCode,
        adjust,
        limit: DEFAULT_PAGE_LIMIT,
        before: beforeDate,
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

        const initialCode = instrumentDisplayCode(result.instrument);
        const selectionId = ++selectionSeqRef.current;
        void loadQuote(initialCode, selectionId);
        void loadInitialKline(initialCode, "qfq", selectionId);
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
              event.payload.attemptedAt,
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
          const { tsCode, eventId } = event.payload;
          setCloseModalOpen(false);
          setAlertModalOpen(false);

          let target =
            watchlistRef.current.find(
              (item) => instrumentDisplayCode(item) === tsCode,
            ) ?? null;
          if (!target) {
            const matchedAlert = alertsRef.current.find(
              (a) => a.tsCode === tsCode,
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
                query: tsCode,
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
  }, [selectInstrument]);

  // Debounced A-share search autocomplete via Rust `search_instruments`.
  useEffect(() => {
    const trimmed = query.trim();
    if (!workspaceReady || !trimmed) {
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
  }, [query, workspaceReady]);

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
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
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
  }, [orderbookOpen, searchOpen, closeBusy]);

  // Resizable watchlist splitter drag handlers.
  const startWatchlistResize = (event: React.MouseEvent<HTMLDivElement>) => {
    event.preventDefault();
    const startX = event.clientX;
    const startWidth = watchlistWidth;
    setResizingPane(true);
    document.body.style.cursor = "col-resize";

    const handleMove = (moveEvent: MouseEvent) => {
      const nextWidth = Math.max(
        220,
        Math.min(360, startWidth + (moveEvent.clientX - startX)),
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
  const followed = activeInstrument
    ? followedKeySet.has(instrumentKey(activeInstrument))
    : false;

  const enabledAlertCount = useMemo(
    () => alerts.filter((a) => a.enabled).length,
    [alerts],
  );
  const unackEventsByCode = useMemo(() => {
    const map = new Map<string, AlertEvent>();
    for (const ev of recentEvents) {
      if (ev.acknowledgedAt === null && !map.has(ev.tsCode)) {
        map.set(ev.tsCode, ev);
      }
    }
    return map;
  }, [recentEvents]);

  const activeAlertsForCode = useMemo(
    () => alerts.filter((a) => a.tsCode === code),
    [alerts, code],
  );
  const activeEnabledAlertsCount = useMemo(
    () => activeAlertsForCode.filter((a) => a.enabled).length,
    [activeAlertsForCode],
  );

  const activeFocusEvent = useMemo(() => {
    if (!code) return null;
    if (focusedAlertEventId !== null) {
      const exact = recentEvents.find(
        (ev) =>
          ev.id === focusedAlertEventId &&
          ev.tsCode === code &&
          ev.acknowledgedAt === null,
      );
      if (exact) return exact;
    }
    return unackEventsByCode.get(code) ?? null;
  }, [code, focusedAlertEventId, recentEvents, unackEventsByCode]);

  async function handleSearchSubmit(input: string) {
    const trimmed = input.trim();
    if (!workspaceReady || !trimmed) return;

    // Only reuse cached autocomplete results if they belong to this exact input string
    // (avoids picking stale dropdown results when pressing Enter before debounce fires).
    if (searchResults.length > 0 && searchResultsQuery === trimmed) {
      const picked =
        searchResults[
          Math.min(searchHighlight, searchResults.length - 1)
        ] ?? searchResults[0];
      setQuery("");
      setSearchResults([]);
      setSearchResultsQuery("");
      setSearchOpen(false);
      selectInstrument(picked);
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
        setQuery("");
        setSearchResults([]);
        setSearchResultsQuery("");
        setSearchOpen(false);
        selectInstrument(found[0]);
        return;
      }
    } catch {
      if (!isStillValid()) return;
      // Fall through to direct quote lookup for alias forms like `600519.SS` or clear Chinese error
    }

    setQuoteBusy(true);
    setSearchError("");
    try {
      const nextQuote = await invoke<Quote>("quote_stock", { input: trimmed });
      if (!isStillValid()) return;
      setQuoteBusy(false);
      const selectionId = ++selectionSeqRef.current;
      const adjust = klineStateRef.current.requestedAdjust;
      const resolved: Instrument = {
        market: nextQuote.market,
        kind: nextQuote.kind,
        symbol: nextQuote.symbol,
        name: nextQuote.name,
      };
      setQuotesStore((prev) =>
        mergeQuoteSingle(prev, nextQuote, nowTimeString()),
      );
      setActiveInstrument(resolved);
      setOrderbookOpen(false);
      setQuery("");
      setSearchResults([]);
      setSearchResultsQuery("");
      setSearchOpen(false);
      setQuoteError("");
      // Clear previous stock's K-line bars & loaded metadata immediately so an in-flight or failed
      // K-line load can never leave the previous stock's chart visible under the newly selected title.
      setKline((prev) => beginStockSwitchKlineRequest(prev, adjust));
      void loadInitialKline(nextQuote.tsCode, adjust, selectionId);
    } catch (error) {
      if (isStillValid()) {
        setQuoteBusy(false);
        setSearchError(String(error));
      }
    }
  }

  function handleSelectInstrumentByCode(tsCode: string) {
    const fromWatch = watchlist.find(
      (item) => instrumentDisplayCode(item) === tsCode,
    );
    if (fromWatch) {
      selectInstrument(fromWatch);
      return;
    }
    const fromAlert = alerts.find((item) => item.tsCode === tsCode);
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
      query: tsCode,
      limit: 1,
    }).then((found) => {
      if (found.length > 0) selectInstrument(found[0]);
    });
  }

  async function handleToggleFollow() {
    if (!workspaceReady || !activeInstrument || !code || watchBusy) return;
    setQuoteError("");
    if (followed) {
      setWatchBusy("remove");
      try {
        const nextWatchlist = await invoke<Instrument[]>("unfollow_stock", {
          input: code,
        });
        setWatchlist(nextWatchlist);
      } catch (error) {
        setQuoteError(String(error));
      } finally {
        setWatchBusy(null);
      }
    } else {
      setWatchBusy("follow");
      try {
        const result = await invoke<{ quote: Quote; watchlist: Instrument[] }>(
          "follow_stock",
          { input: code },
        );
        setQuotesStore((prev) =>
          mergeQuoteSingle(prev, result.quote, nowTimeString()),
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
        input: instrumentDisplayCode(item),
      });
      setWatchlist(nextWatchlist);
    } catch (error) {
      setQuoteError(String(error));
    } finally {
      setWatchBusy(null);
    }
  }

  function handleAdjustChange(nextAdjust: Adjust) {
    if (!code || nextAdjust === kline.requestedAdjust) return;
    void loadInitialKline(code, nextAdjust, selectionSeqRef.current);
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
        `已启用 ${payload.input} 价位预警（${formatAlertRuleThreshold(payload.ruleType, payload.threshold)}）。`,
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
          : "已恢复仅在 A 股交易时段评估常规价位预警。",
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

  const headerStatusText = kline.loaded
    ? `${kline.loaded.sourceLabel} · ${formatAdjustLabel(kline.loaded.actualAdjust)}`
    : kline.loadingInitial
      ? `${formatAdjustLabel(kline.requestedAdjust)} · 加载中…`
      : `${formatAdjustLabel(kline.requestedAdjust)} · 未加载`;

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
          <span className="brand-scope">沪深 A 股看盘工作台</span>
        </div>

        <div className="search-wrap" ref={searchWrapRef}>
          <form
            className="search-form"
            onSubmit={(event) => {
              event.preventDefault();
              void handleSearchSubmit(query);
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
                aria-label="搜索沪深 A 股代码、名称或拼音"
                value={query}
                onFocus={() => {
                  if (searchResults.length > 0) setSearchOpen(true);
                }}
                onChange={(event) => setQuery(event.currentTarget.value)}
                onKeyDown={(event) => {
                  if (!searchOpen || searchResults.length === 0) return;
                  if (event.key === "ArrowDown") {
                    event.preventDefault();
                    setSearchHighlight((idx) =>
                      (idx + 1) % searchResults.length,
                    );
                  } else if (event.key === "ArrowUp") {
                    event.preventDefault();
                    setSearchHighlight((idx) =>
                      (idx - 1 + searchResults.length) % searchResults.length,
                    );
                  }
                }}
                placeholder="搜索沪深 A 股代码、名称或拼音，如 600519 / 茅台 / gzmt / 002241"
                disabled={!workspaceReady}
              />
              {query ? (
                <button
                  type="button"
                  className="search-clear"
                  aria-label="清空搜索"
                  onClick={() => {
                    setQuery("");
                    setSearchResults([]);
                    setSearchOpen(false);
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

          {searchOpen && query.trim() ? (
            <div
              className="search-dropdown"
              role="listbox"
              aria-label="沪深 A 股搜索结果"
            >
              {searchResults.length > 0 ? (
                searchResults.map((item, idx) => {
                  const itemCode = instrumentDisplayCode(item);
                  const isFollowed = followedKeySet.has(instrumentKey(item));
                  return (
                    <button
                      key={instrumentKey(item)}
                      type="button"
                      role="option"
                      aria-selected={idx === searchHighlight}
                      className={`search-option ${idx === searchHighlight ? "highlighted" : ""}`}
                      onMouseEnter={() => setSearchHighlight(idx)}
                      onMouseDown={(event) => {
                        event.preventDefault();
                        setQuery("");
                        setSearchResults([]);
                        setSearchOpen(false);
                        selectInstrument(item);
                      }}
                    >
                      <div className="search-opt-left">
                        <span
                          className={`watch-mkt ${item.market.toLowerCase()}`}
                        >
                          {marketShort(item.market)}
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
                  未找到匹配的沪深 A 股（Phase 2 暂不含北交所/港股/美股）
                </div>
              )}
            </div>
          ) : null}
        </div>

        <div className="header-meta">
          <button
            type="button"
            className={`header-alert-pill ${
              unackEventsByCode.size > 0
                ? "triggered"
                : enabledAlertCount > 0
                  ? "active"
                  : ""
            }`}
            disabled={!activeInstrument}
            onClick={() => {
              setAlertError("");
              setAlertNotice("");
              setAlertModalOpen(true);
            }}
            title="打开价位预警管理面板"
          >
            {unackEventsByCode.size > 0
              ? `⚡ 预警：${unackEventsByCode.size} 条已触发`
              : `🔔 预警：${enabledAlertCount} 条运行中`}
          </button>
          <button
            type="button"
            className="header-tray-btn"
            onClick={() => void handleHideToTray()}
            title="隐藏主窗口至系统托盘，后台继续监控价位预警"
          >
            ▾ 隐藏至托盘
          </button>
          <span className="header-tag mono">{headerStatusText}</span>
        </div>
      </header>

      {/* Main 2-Column Workbench */}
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

          {watchlist.length > 0 ? (
            <>
              <div className="watchlist-head-cols">
                <span>名称 / 代码</span>
                <span>最新价</span>
                <span>涨跌幅</span>
              </div>
              <div className="watchlist-body" role="list" aria-label="自选股票">
                {watchlist.map((item) => {
                  const key = instrumentKey(item);
                  const itemCode = instrumentDisplayCode(item);
                  const isActive = itemCode === code;
                  const itemEntry = quotesStore.byKey[key];
                  const itemQuote = itemEntry?.quote ?? null;
                  const itemStale = Boolean(itemEntry?.staleError);
                  const rowDir = directionClass(
                    itemQuote?.changePercent ?? itemQuote?.change,
                  );
                  const itemEnabledAlerts = alerts.filter(
                    (a) => a.enabled && a.tsCode === itemCode,
                  ).length;
                  const itemTriggered = unackEventsByCode.has(itemCode);

                  return (
                    <div
                      key={key}
                      className={`watch-row ${isActive ? "active" : ""} ${itemStale ? "stale" : ""}`}
                      role="listitem"
                    >
                      <button
                        type="button"
                        className="watch-row-trigger"
                        title={
                          itemStale && itemQuote
                            ? `上次更新 ${itemQuote.time} · ${itemEntry?.staleError}`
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
                            <span
                              className={`watch-mkt ${item.market.toLowerCase()}`}
                            >
                              {marketShort(item.market)}
                            </span>
                            <span>{itemCode}</span>
                          </div>
                        </div>
                        <div className={`watch-price num ${rowDir}`}>
                          {itemQuote ? formatPrice(itemQuote.price) : "—"}
                        </div>
                        <div className={`watch-pct num ${rowDir}`}>
                          {itemQuote
                            ? formatSignedPercent(itemQuote.changePercent, 2)
                            : "—"}
                        </div>
                      </button>
                      <button
                        type="button"
                        className="watch-remove"
                        disabled={watchBusy !== null}
                        title={`移出 ${item.name}`}
                        aria-label={`移出 ${item.name}`}
                        onClick={() => void handleRemoveWatchItem(item)}
                      >
                        ×
                      </button>
                    </div>
                  );
                })}
              </div>
            </>
          ) : workspaceReady ? (
            <div className="watchlist-body">
              <div className="watchlist-empty">
                <h3>自选列表为空</h3>
                <p>
                  可在顶部搜索任意沪深 A 股（如 600519 / 贵州茅台 / 300750），或点击下方将{" "}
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
                5 秒批量刷新 · {quotesStore.lastRefreshAt}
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
          {activeInstrument ? (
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
                        {quote?.name ?? activeInstrument.name}
                      </h1>
                      <span className="stock-code">{code}</span>
                      <span className="stock-market-pill">
                        {marketLabel(activeInstrument.market)}
                      </span>
                      {activeInstrument.industry ? (
                        <span className="stock-market-pill">
                          {activeInstrument.industry}
                        </span>
                      ) : null}
                    </div>

                    <div className="price-hero" aria-live="polite">
                      <span className={`price-value num ${quoteDirection}`}>
                        {quote ? formatPrice(quote.price) : "—"}
                      </span>
                      <span
                        className={`price-change-group num ${quoteDirection}`}
                      >
                        <span>
                          {quote ? formatSignedPrice(quote.change) : "—"}
                        </span>
                        <span>
                          {quote
                            ? formatSignedPercent(quote.changePercent, 3)
                            : ""}
                        </span>
                      </span>
                    </div>
                  </div>

                  <div className="quote-right-controls">
                    <div
                      className={`quote-provenance ${staleErrorText && quote ? "stale" : ""}`}
                      aria-label="报价来源与时间"
                    >
                      <span className="prov-source-tag">
                        <span className="prov-dot" aria-hidden="true" />
                        <span>{quote?.source ?? "腾讯行情"}</span>
                      </span>
                      <span className="prov-divider" aria-hidden="true" />
                      {staleErrorText && quote ? (
                        <button
                          type="button"
                          className="stale-retry-btn mono"
                          title={staleErrorText}
                          onClick={() =>
                            void loadQuote(code, selectionSeqRef.current)
                          }
                        >
                          上次更新 {quote.time} · 刷新失败（点击重试）
                        </button>
                      ) : (
                        <span className="mono">
                          {quote ? (
                            <time
                              dateTime={`${quote.tradingDate}T${quote.time}+08:00`}
                            >
                              {quote.tradingDate} {quote.time} (北京)
                            </time>
                          ) : quoteBusy ? (
                            "正在连接腾讯行情…"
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
                          void loadQuote(code, selectionSeqRef.current)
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
                      ⚡ {activeFocusEvent.alertId === 0 ? "测试通知" : "预警触发"}：
                      {activeFocusEvent.name}（{activeFocusEvent.tsCode}）在{" "}
                      <strong className="mono">
                        {activeFocusEvent.triggeredAtText}
                      </strong>{" "}
                      现价{" "}
                      <strong className="mono">
                        {formatPrice(activeFocusEvent.triggerPrice)}
                      </strong>{" "}
                      元
                      {activeFocusEvent.alertId === 0
                        ? "（通知与托盘定位验证）"
                        : ` 触及 ${formatAlertRuleThreshold(
                            activeFocusEvent.ruleType,
                            activeFocusEvent.threshold,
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
                        {formatPrice(quote?.open)}
                      </span>
                    </span>
                    <span className="metric-item">
                      <span className="metric-label">昨收</span>
                      <span className="metric-val num">
                        {formatPrice(quote?.previousClose)}
                      </span>
                    </span>
                    <span className="metric-item">
                      <span className="metric-label">最高</span>
                      <span className={`metric-val num ${highDirection}`}>
                        {formatPrice(quote?.high)}
                      </span>
                    </span>
                    <span className="metric-item">
                      <span className="metric-label">最低</span>
                      <span className={`metric-val num ${lowDirection}`}>
                        {formatPrice(quote?.low)}
                      </span>
                    </span>
                    <span className="metric-item">
                      <span className="metric-label">量比</span>
                      <span className="metric-val num">
                        {formatPrice(quote?.volumeRatio)}
                      </span>
                    </span>
                  </div>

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
                </div>

                {orderbookOpen && quote ? (
                  <OrderBookPopover
                    quote={quote}
                    onClose={() => setOrderbookOpen(false)}
                  />
                ) : null}
              </div>

              {/* Daily K-Line Chart Region */}
              <DailyKlineChart
                code={code}
                bars={kline.bars}
                loaded={kline.loaded}
                updateMeta={kline.updateMeta}
                requestedAdjust={kline.requestedAdjust}
                loadingInitial={kline.loadingInitial}
                loadingMore={kline.loadingMore}
                initialError={kline.initialError}
                pageError={kline.pageError}
                pageErrorRequiresReload={kline.pageErrorRequiresReload}
                pageErrorReloadSource={kline.pageErrorReloadSource}
                pageErrorReloadSourceLabel={kline.pageErrorReloadSourceLabel}
                pageFeedback={kline.pageFeedback}
                alerts={activeAlertsForCode}
                recentEvents={recentEvents}
                onAdjustChange={handleAdjustChange}
                onReload={() =>
                  void loadInitialKline(
                    code,
                    kline.requestedAdjust,
                    selectionSeqRef.current,
                  )
                }
                onReloadWithSource={(source) => {
                  const targetLimit = computeSourceSwitchReloadLimit(
                    klineStateRef.current.bars.length,
                  );
                  void loadInitialKline(
                    code,
                    kline.requestedAdjust,
                    selectionSeqRef.current,
                    source,
                    targetLimit,
                  );
                }}
                onLoadEarlier={(origin) => void loadEarlierKline(origin)}
                onOpenAlerts={() => {
                  setAlertError("");
                  setAlertNotice("");
                  setAlertModalOpen(true);
                }}
              />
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

      {activeInstrument ? (
        <AlertModal
          open={alertModalOpen}
          instrument={activeInstrument}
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
        busy={closeBusy}
        onCancel={() => setCloseModalOpen(false)}
        onHideToTray={handleHideToTray}
        onConfirmQuit={handleConfirmQuit}
      />
    </div>
  );
}

export default App;
