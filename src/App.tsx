import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import {
  DailyKlineChart,
  type KlineUpdateMeta,
  type PageFeedback,
} from "./components/DailyKlineChart.tsx";
import {
  DEFAULT_INITIAL_LIMIT,
  DEFAULT_PAGE_LIMIT,
  directionClass,
  formatAdjustLabel,
  formatPrice,
  formatSignedPercent,
  formatSignedPrice,
  mergeDailyBars,
  previousCalendarDate,
} from "./kline.ts";
import type {
  Adjust,
  DailyBar,
  DailyKLinePage,
  Instrument,
  Quote,
  Workspace,
} from "./types.ts";
import "./App.css";

const quantityFormat = new Intl.NumberFormat("zh-CN");
const levelNames = ["一", "二", "三", "四", "五"];

type KlineState = {
  bars: DailyBar[];
  updateMeta: KlineUpdateMeta;
  period: string;
  source: string;
  sourceLabel: string;
  host: string | null;
  requestedAdjust: Adjust;
  actualAdjust: Adjust;
  oldestTradingDate: string | null;
  latestTradingDate: string | null;
  nextBeforeDate: string | null;
  hasMore: boolean;
  loadingInitial: boolean;
  loadingMore: boolean;
  initialError: string;
  pageError: string;
  pageFeedback: PageFeedback;
};

function createEmptyKlineState(adjust: Adjust = "qfq"): KlineState {
  return {
    bars: [],
    updateMeta: { seq: 0, kind: "initial", prependedCount: 0, origin: "button" },
    period: "101",
    source: "tdx-mac",
    sourceLabel: "通达信 MAC",
    host: null,
    requestedAdjust: adjust,
    actualAdjust: adjust,
    oldestTradingDate: null,
    latestTradingDate: null,
    nextBeforeDate: null,
    hasMore: false,
    loadingInitial: false,
    loadingMore: false,
    initialError: "",
    pageError: "",
    pageFeedback: { type: "idle", text: "" },
  };
}

function displayCode(instrument: Instrument): string {
  return `${instrument.symbol}.${instrument.market}`;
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
              · 昨收 <span className="num">{formatPrice(quote.previousClose)}</span>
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
  const [workspace, setWorkspace] = useState<Workspace | null>(null);
  const [startupError, setStartupError] = useState("");
  const [startupAttempt, setStartupAttempt] = useState(0);

  const [query, setQuery] = useState("");
  const [quote, setQuote] = useState<Quote | null>(null);
  const [quoteBusy, setQuoteBusy] = useState(false);
  const [watchBusy, setWatchBusy] = useState<"follow" | "remove" | null>(null);
  const [quoteError, setQuoteError] = useState("");
  const [orderbookOpen, setOrderbookOpen] = useState(false);

  const [kline, setKline] = useState<KlineState>(() =>
    createEmptyKlineState("qfq"),
  );
  const [watchlistWidth, setWatchlistWidth] = useState(252);
  const [resizingPane, setResizingPane] = useState(false);

  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const orderbookWrapRef = useRef<HTMLDivElement | null>(null);
  const quoteReqSeqRef = useRef(0);
  const klineReqSeqRef = useRef(0);
  const klineStateRef = useRef(kline);
  klineStateRef.current = kline;
  const activeCodeRef = useRef("");

  const instrument = workspace?.instrument ?? null;
  const code = instrument ? displayCode(instrument) : "";
  activeCodeRef.current = code;

  const loadQuote = useCallback(async (input: string) => {
    const reqId = ++quoteReqSeqRef.current;
    setQuoteBusy(true);
    setQuoteError("");
    try {
      const nextQuote = await invoke<Quote>("quote_stock", { input });
      if (quoteReqSeqRef.current === reqId) {
        setQuote(nextQuote);
      }
      return true;
    } catch (error) {
      if (quoteReqSeqRef.current === reqId) {
        setQuoteError(String(error));
      }
      return false;
    } finally {
      if (quoteReqSeqRef.current === reqId) {
        setQuoteBusy(false);
      }
    }
  }, []);

  const loadInitialKline = useCallback(
    async (input: string, adjust: Adjust) => {
      const reqId = ++klineReqSeqRef.current;
      setKline((prev) => ({
        ...prev,
        requestedAdjust: adjust,
        loadingInitial: true,
        loadingMore: false,
        initialError: "",
        pageError: "",
        pageFeedback:
          prev.bars.length > 0
            ? {
                type: "loading",
                text: `正在加载${formatAdjustLabel(adjust)}日 K…`,
              }
            : { type: "idle", text: "" },
      }));

      try {
        const page = await invoke<DailyKLinePage>("daily_kline", {
          input,
          adjust,
          limit: DEFAULT_INITIAL_LIMIT,
        });
        if (klineReqSeqRef.current !== reqId) return;

        const merged = mergeDailyBars([], page.bars);
        setKline((prev) => ({
          bars: merged.bars,
          updateMeta: {
            seq: prev.updateMeta.seq + 1,
            kind: "initial",
            prependedCount: 0,
            origin: "button",
          },
          period: page.period,
          source: page.source,
          sourceLabel: page.sourceLabel,
          host: page.host,
          requestedAdjust: page.requestedAdjust,
          actualAdjust: page.actualAdjust,
          oldestTradingDate:
            merged.oldestTradingDate ?? page.oldestTradingDate,
          latestTradingDate:
            merged.latestTradingDate ?? page.latestTradingDate,
          nextBeforeDate: page.nextBeforeDate,
          hasMore: page.hasMore && merged.bars.length > 0,
          loadingInitial: false,
          loadingMore: false,
          initialError: "",
          pageError: "",
          pageFeedback:
            !page.hasMore && merged.bars.length > 0
              ? {
                  type: "exhausted",
                  text: `已加载全部 ${merged.bars.length} 根日 K`,
                }
              : { type: "idle", text: "" },
        }));
      } catch (error) {
        if (klineReqSeqRef.current !== reqId) return;
        setKline((prev) => ({
          ...prev,
          bars: prev.actualAdjust === adjust ? prev.bars : [],
          loadingInitial: false,
          loadingMore: false,
          initialError: String(error),
          pageFeedback: { type: "idle", text: "" },
        }));
      }
    },
    [],
  );

  const loadEarlierKline = useCallback(async (origin: "drag" | "button") => {
    const current = klineStateRef.current;
    const currentCode = activeCodeRef.current;
    if (
      !currentCode ||
      current.loadingInitial ||
      current.loadingMore ||
      !current.hasMore ||
      current.bars.length === 0
    ) {
      return;
    }

    const beforeDate =
      current.nextBeforeDate ??
      (current.oldestTradingDate
        ? previousCalendarDate(current.oldestTradingDate)
        : null);
    if (!beforeDate) {
      setKline((prev) => ({
        ...prev,
        hasMore: false,
        pageFeedback: {
          type: "exhausted",
          text: `暂无更早数据（最早 ${prev.oldestTradingDate ?? "—"}）`,
        },
      }));
      return;
    }

    const reqId = ++klineReqSeqRef.current;
    const adjust = current.requestedAdjust;
    const sourceLabel = current.sourceLabel || "通达信 MAC";
    const oldestBefore = current.oldestTradingDate ?? beforeDate;

    setKline((prev) => ({
      ...prev,
      loadingMore: true,
      pageError: "",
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
      if (klineReqSeqRef.current !== reqId) return;

      setKline((prev) => {
        const merged = mergeDailyBars(prev.bars, page.bars);
        if (merged.addedCount === 0) {
          return {
            ...prev,
            host: page.host ?? prev.host,
            nextBeforeDate: null,
            hasMore: false,
            loadingMore: false,
            pageError: "",
            pageFeedback: {
              type: "exhausted",
              text: `暂无更早数据（最早 ${prev.oldestTradingDate ?? "—"} · 共 ${prev.bars.length} 根）`,
            },
          };
        }

        const nextCursor = page.hasMore
          ? (page.nextBeforeDate ??
            (merged.oldestTradingDate
              ? previousCalendarDate(merged.oldestTradingDate)
              : null))
          : null;
        const stillHasMore = page.hasMore && nextCursor !== null;

        return {
          ...prev,
          bars: merged.bars,
          updateMeta: {
            seq: prev.updateMeta.seq + 1,
            kind: "prepend",
            prependedCount: merged.prependedCount,
            origin,
          },
          source: page.source,
          sourceLabel: page.sourceLabel,
          host: page.host ?? prev.host,
          actualAdjust: page.actualAdjust,
          oldestTradingDate: merged.oldestTradingDate,
          latestTradingDate: merged.latestTradingDate,
          nextBeforeDate: nextCursor,
          hasMore: stillHasMore,
          loadingMore: false,
          pageError: "",
          pageFeedback: stillHasMore
            ? {
                type: "success",
                text: `✓ 已追加 ${merged.addedCount} 根（至 ${merged.oldestTradingDate}，共 ${merged.bars.length} 根）`,
              }
            : {
                type: "exhausted",
                text: `✓ 已追加 ${merged.addedCount} 根至最早记录（${merged.oldestTradingDate}，共 ${merged.bars.length} 根）`,
              },
        };
      });
    } catch (error) {
      if (klineReqSeqRef.current !== reqId) return;
      const message = String(error);
      setKline((prev) => ({
        ...prev,
        loadingMore: false,
        pageError: message,
        pageFeedback: {
          type: "error",
          text: "加载更早历史失败，可重试",
        },
      }));
    }
  }, []);

  // Open SQLite workspace and immediately load initial quote + TDX MAC daily K-line.
  useEffect(() => {
    let active = true;
    invoke<Workspace>("open_workspace").then(
      (result) => {
        if (!active) return;
        setWorkspace(result);
        const initialCode = displayCode(result.instrument);
        void loadQuote(initialCode);
        void loadInitialKline(initialCode, "qfq");
      },
      (error: unknown) => {
        if (active) setStartupError(String(error));
      },
    );
    return () => {
      active = false;
    };
  }, [startupAttempt, loadQuote, loadInitialKline]);

  // Global "/" and Ctrl+K search focus shortcuts, plus click-outside to close order book popover.
  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if (
        (event.key === "/" &&
          document.activeElement !== searchInputRef.current &&
          !(document.activeElement instanceof HTMLInputElement)) ||
        ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k")
      ) {
        event.preventDefault();
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
      } else if (event.key === "Escape") {
        setOrderbookOpen(false);
      }
    };

    const handlePointerDown = (event: MouseEvent) => {
      if (
        orderbookOpen &&
        orderbookWrapRef.current &&
        !orderbookWrapRef.current.contains(event.target as Node)
      ) {
        setOrderbookOpen(false);
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    document.addEventListener("mousedown", handlePointerDown);
    return () => {
      window.removeEventListener("keydown", handleKeyDown);
      document.removeEventListener("mousedown", handlePointerDown);
    };
  }, [orderbookOpen]);

  // Resizable watchlist splitter drag handlers.
  const startWatchlistResize = (event: React.MouseEvent<HTMLDivElement>) => {
    event.preventDefault();
    const startX = event.clientX;
    const startWidth = watchlistWidth;
    setResizingPane(true);
    document.body.style.cursor = "col-resize";

    const handleMove = (moveEvent: MouseEvent) => {
      const nextWidth = Math.max(
        216,
        Math.min(344, startWidth + (moveEvent.clientX - startX)),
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

  const followed =
    workspace?.watchlist.some(
      (item) =>
        item.market === instrument?.market &&
        item.kind === instrument.kind &&
        item.symbol === instrument.symbol,
    ) ?? false;

  async function handleSearchSubmit(input: string) {
    const trimmed = input.trim();
    if (!workspace || !trimmed) return;
    const ok = await loadQuote(trimmed);
    if (ok) {
      void loadInitialKline(trimmed, klineStateRef.current.requestedAdjust);
    }
  }

  async function handleToggleFollow() {
    if (!workspace || !code || watchBusy) return;
    setQuoteError("");
    if (followed) {
      setWatchBusy("remove");
      try {
        const watchlist = await invoke<Instrument[]>("unfollow_stock", {
          input: code,
        });
        setWorkspace({ ...workspace, watchlist });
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
        setQuote(result.quote);
        setWorkspace({ ...workspace, watchlist: result.watchlist });
      } catch (error) {
        setQuoteError(String(error));
      } finally {
        setWatchBusy(null);
      }
    }
  }

  async function handleRemoveWatchItem(item: Instrument) {
    if (!workspace || watchBusy) return;
    setWatchBusy("remove");
    setQuoteError("");
    try {
      const watchlist = await invoke<Instrument[]>("unfollow_stock", {
        input: displayCode(item),
      });
      setWorkspace({ ...workspace, watchlist });
    } catch (error) {
      setQuoteError(String(error));
    } finally {
      setWatchBusy(null);
    }
  }

  function handleAdjustChange(nextAdjust: Adjust) {
    if (!code || nextAdjust === kline.requestedAdjust) return;
    void loadInitialKline(code, nextAdjust);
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
          <span className="brand-scope">A 股看盘工作台</span>
        </div>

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
              aria-label="股票代码或名称"
              value={query}
              onChange={(event) => setQuery(event.currentTarget.value)}
              placeholder={
                instrument
                  ? `输入代码、名称或拼音，如 ${instrument.name} / ${code} / gegf`
                  : "输入股票代码或名称"
              }
              disabled={!workspace}
            />
            {query ? (
              <button
                type="button"
                className="search-clear"
                aria-label="清空搜索"
                onClick={() => {
                  setQuery("");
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
            disabled={!workspace || quoteBusy || !query.trim()}
          >
            查询
          </button>
        </form>

        <div className="header-meta">
          <span className="header-tag mono">
            {kline.sourceLabel} · {formatAdjustLabel(kline.actualAdjust)}
          </span>
        </div>
      </header>

      {/* Main 2-Column Workbench */}
      <main className="workbench">
        {/* Left Watchlist Pane */}
        <aside
          className="watchlist-pane"
          style={{ width: `${watchlistWidth}px`, flexBasis: `${watchlistWidth}px` }}
          aria-labelledby="watchlist-title"
        >
          <div className="watchlist-header">
            <div className="watchlist-title-wrap">
              <h2 id="watchlist-title" className="watchlist-title">
                自选股
              </h2>
              {workspace ? (
                <span className="watchlist-count num">
                  {workspace.watchlist.length} 只
                </span>
              ) : null}
            </div>
          </div>

          {workspace?.watchlist.length ? (
            <>
              <div className="watchlist-head-cols">
                <span>名称 / 代码</span>
                <span>最新价</span>
                <span>涨跌幅</span>
              </div>
              <div className="watchlist-body" role="list" aria-label="自选股票">
                {workspace.watchlist.map((item) => {
                  const itemCode = displayCode(item);
                  const isActive = itemCode === code;
                  const itemQuote = isActive ? quote : null;
                  const rowDir = directionClass(
                    itemQuote?.changePercent ?? itemQuote?.change,
                  );
                  return (
                    <div
                      key={`${item.market}:${item.kind}:${item.symbol}`}
                      className={`watch-row ${isActive ? "active" : ""}`}
                      role="listitem"
                    >
                      <button
                        type="button"
                        className="watch-row-trigger"
                        disabled={quoteBusy}
                        onClick={() => {
                          void loadQuote(itemCode);
                          void loadInitialKline(
                            itemCode,
                            klineStateRef.current.requestedAdjust,
                          );
                        }}
                      >
                        <div className="watch-id">
                          <div className="watch-name">{item.name}</div>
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
          ) : workspace ? (
            <div className="watchlist-body">
              <div className="watchlist-empty">
                <h3>自选列表为空</h3>
                <p>
                  首次启动自选为空。可点击右侧「加入自选」将{" "}
                  <strong className="mono">{code}</strong> 保存到本地 SQLite，重启后自动恢复。
                </p>
                {instrument ? (
                  <button
                    type="button"
                    className="quick-chip"
                    disabled={watchBusy !== null}
                    onClick={() => void handleToggleFollow()}
                  >
                    + 加入 {instrument.name}（{code}）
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
            <span>本地自选 · SQLite 持久化</span>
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
          {instrument ? (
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
                        {quote?.name ?? instrument.name}
                      </h1>
                      <span className="stock-code">{code}</span>
                      <span className="stock-market-pill">
                        {marketLabel(instrument.market)}
                      </span>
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
                    <div className="quote-provenance" aria-label="报价来源与时间">
                      <span className="prov-source-tag">
                        <span className="prov-dot" aria-hidden="true" />
                        <span>{quote?.source ?? "腾讯行情"}</span>
                      </span>
                      <span className="prov-divider" aria-hidden="true" />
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
                    </div>

                    <div className="quote-actions">
                      <button
                        type="button"
                        className="btn-secondary"
                        disabled={quoteBusy}
                        onClick={() => void loadQuote(code)}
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

                {quoteError ? (
                  <div className="quote-error-bar" role="alert">
                    <span>{quoteError}</span>
                    <button
                      type="button"
                      className="quote-error-close"
                      aria-label="关闭提示"
                      onClick={() => setQuoteError("")}
                    >
                      ×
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
                updateMeta={kline.updateMeta}
                period={kline.period}
                source={kline.source}
                sourceLabel={kline.sourceLabel}
                host={kline.host}
                requestedAdjust={kline.requestedAdjust}
                actualAdjust={kline.actualAdjust}
                oldestTradingDate={kline.oldestTradingDate}
                latestTradingDate={kline.latestTradingDate}
                hasMore={kline.hasMore}
                loadingInitial={kline.loadingInitial}
                loadingMore={kline.loadingMore}
                initialError={kline.initialError}
                pageError={kline.pageError}
                pageFeedback={kline.pageFeedback}
                onAdjustChange={handleAdjustChange}
                onReload={() =>
                  void loadInitialKline(code, kline.requestedAdjust)
                }
                onLoadEarlier={(origin) => void loadEarlierKline(origin)}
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
    </div>
  );
}

export default App;
