import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import "./App.css";

type Instrument = {
  market: string;
  kind: string;
  symbol: string;
  name: string;
};

type Workspace = { instrument: Instrument; watchlist: Instrument[] };
type BookLevel = { price: number | null; lots: number | null };
type Quote = {
  name: string;
  source: string;
  tradingDate: string;
  time: string;
  price: number;
  previousClose: number | null;
  open: number | null;
  high: number | null;
  low: number | null;
  change: number | null;
  changePercent: number | null;
  volumeRatio: number | null;
  bids: BookLevel[];
  asks: BookLevel[];
};

const priceFormat = new Intl.NumberFormat("zh-CN", {
  minimumFractionDigits: 2,
  maximumFractionDigits: 2,
});
const signedPrice = new Intl.NumberFormat("zh-CN", {
  minimumFractionDigits: 2,
  maximumFractionDigits: 2,
  signDisplay: "exceptZero",
});
const signedPercent = new Intl.NumberFormat("zh-CN", {
  minimumFractionDigits: 3,
  maximumFractionDigits: 3,
  signDisplay: "exceptZero",
});
const quantityFormat = new Intl.NumberFormat("zh-CN");
const levelNames = ["一", "二", "三", "四", "五"];

function displayCode(instrument: Instrument) {
  return `${instrument.symbol}.${instrument.market}`;
}

function formatPrice(value: number | null) {
  return value === null ? "—" : priceFormat.format(value);
}

function OrderBook({ quote }: { quote: Quote }) {
  return (
    <section className="order-book" aria-labelledby="book-title">
      <h2 id="book-title">五档盘口</h2>
      <table>
        <thead>
          <tr>
            <th scope="col">买盘</th>
            <th scope="col">价格</th>
            <th scope="col">手数</th>
            <th scope="col">卖盘</th>
            <th scope="col">价格</th>
            <th scope="col">手数</th>
          </tr>
        </thead>
        <tbody>
          {quote.bids.map((bid, index) => {
            const ask = quote.asks[index];
            return (
              <tr key={levelNames[index]}>
                <th scope="row">买{levelNames[index]}</th>
                <td>{formatPrice(bid.price)}</td>
                <td>
                  {bid.lots === null ? "—" : quantityFormat.format(bid.lots)}
                </td>
                <th scope="row">卖{levelNames[index]}</th>
                <td>{formatPrice(ask.price)}</td>
                <td>
                  {ask.lots === null ? "—" : quantityFormat.format(ask.lots)}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </section>
  );
}

function QuoteDetails({ quote }: { quote: Quote }) {
  const movement = quote.changePercent ?? 0;
  const direction = movement > 0 ? "up" : movement < 0 ? "down" : "";
  const values = [
    ["昨收", quote.previousClose],
    ["今开", quote.open],
    ["最高", quote.high],
    ["最低", quote.low],
    ["量比", quote.volumeRatio],
  ] as const;

  return (
    <>
      <div className="quote-line" aria-live="polite">
        <div className={`price ${direction}`}>
          <span className="currency">¥</span>
          {formatPrice(quote.price)}
        </div>
        <div className={`movement ${direction}`}>
          {quote.change === null ? "—" : signedPrice.format(quote.change)}
          <span>
            {quote.changePercent === null
              ? "—"
              : `${signedPercent.format(quote.changePercent)}%`}
          </span>
        </div>
      </div>
      <p className="quote-time">
        {quote.source} ·{" "}
        <time dateTime={`${quote.tradingDate}T${quote.time}+08:00`}>
          {quote.tradingDate} {quote.time}
        </time>
        （北京时间）
      </p>
      <dl className="metrics">
        {values.map(([label, value]) => (
          <div key={label}>
            <dt>{label}</dt>
            <dd>{formatPrice(value)}</dd>
          </div>
        ))}
      </dl>
      <OrderBook quote={quote} />
    </>
  );
}

function App() {
  const [workspace, setWorkspace] = useState<Workspace | null>(null);
  const [startupError, setStartupError] = useState("");
  const [startupAttempt, setStartupAttempt] = useState(0);
  const [query, setQuery] = useState("");
  const [quote, setQuote] = useState<Quote | null>(null);
  const [busy, setBusy] = useState<"quote" | "follow" | "remove" | null>(null);
  const [error, setError] = useState("");

  useEffect(() => {
    let current = true;
    invoke<Workspace>("open_workspace").then(
      (result) => {
        if (current) setWorkspace(result);
      },
      (error: unknown) => {
        if (current) setStartupError(String(error));
      },
    );
    return () => {
      current = false;
    };
  }, [startupAttempt]);

  const instrument = workspace?.instrument;
  const code = instrument ? displayCode(instrument) : "";
  const followed =
    workspace?.watchlist.some(
      (item) =>
        item.market === instrument?.market &&
        item.kind === instrument.kind &&
        item.symbol === instrument.symbol,
    ) ?? false;

  async function run(
    action: NonNullable<typeof busy>,
    effect: () => Promise<void>,
  ) {
    setBusy(action);
    setError("");
    try {
      await effect();
    } catch (error) {
      setError(String(error));
    } finally {
      setBusy(null);
    }
  }

  function loadQuote(input: string) {
    void run("quote", async () => {
      setQuote(await invoke<Quote>("quote_stock", { input }));
    });
  }

  function toggleFollow() {
    if (!workspace) return;
    if (followed) {
      void run("remove", async () => {
        const watchlist = await invoke<Instrument[]>("unfollow_stock", {
          input: code,
        });
        setWorkspace({ ...workspace, watchlist });
      });
    } else {
      void run("follow", async () => {
        const result = await invoke<{ quote: Quote; watchlist: Instrument[] }>(
          "follow_stock",
          { input: code },
        );
        setQuote(result.quote);
        setWorkspace({ ...workspace, watchlist: result.watchlist });
      });
    }
  }

  return (
    <>
      <header className="app-header">
        <div className="app-name">
          <span className="app-mark" aria-hidden="true">
            <i />
            <i />
            <i />
          </span>
          Rust Stock
        </div>
        <form
          className="search"
          onSubmit={(event) => {
            event.preventDefault();
            const input = query.trim();
            if (workspace && !busy && input) loadQuote(input);
          }}
        >
          <input
            aria-label="股票代码或名称"
            value={query}
            onChange={(event) => setQuery(event.currentTarget.value)}
            placeholder={
              instrument
                ? `股票代码或名称，如 ${instrument.symbol}`
                : "股票代码或名称"
            }
            disabled={!workspace}
          />
          <button
            type="submit"
            disabled={!workspace || busy !== null || !query.trim()}
          >
            查询
          </button>
        </form>
      </header>

      <main className="workspace">
        <aside className="watchlist" aria-labelledby="watchlist-title">
          <div className="watchlist-heading">
            <h2 id="watchlist-title">自选</h2>
            {workspace ? (
              <span className="watch-count">
                {workspace.watchlist.length} 只
              </span>
            ) : null}
          </div>
          {workspace?.watchlist.length ? (
            <ul aria-label="自选股票">
              {workspace.watchlist.map((item) => (
                <li key={`${item.market}:${item.kind}:${item.symbol}`}>
                  <button
                    className="watch-item"
                    type="button"
                    disabled={busy !== null}
                    onClick={() => loadQuote(displayCode(item))}
                  >
                    <strong>{item.name}</strong>
                    <span>{displayCode(item)}</span>
                  </button>
                </li>
              ))}
            </ul>
          ) : workspace ? (
            <p className="empty-watchlist">自选列表为空。</p>
          ) : null}
        </aside>

        {instrument ? (
          <section className="quote-card" aria-labelledby="stock-title">
            <div className="stock-heading">
              <div>
                <p className="stock-market">
                  深市 A 股 <span>{code}</span>
                </p>
                <h1 id="stock-title">{quote?.name ?? instrument.name}</h1>
              </div>
              <div className="quote-actions">
                <button
                  className="secondary"
                  type="button"
                  disabled={busy !== null}
                  onClick={() => loadQuote(code)}
                >
                  {busy === "quote"
                    ? "查询中…"
                    : quote
                      ? "刷新报价"
                      : "查询报价"}
                </button>
                <button
                  className={followed ? "secondary" : "primary"}
                  type="button"
                  disabled={busy !== null}
                  onClick={toggleFollow}
                >
                  {busy === "follow"
                    ? "添加中…"
                    : busy === "remove"
                      ? "移除中…"
                      : followed
                        ? "移除自选"
                        : "加入自选"}
                </button>
              </div>
            </div>

            {error ? (
              <p className="error" role="alert">
                {error}
              </p>
            ) : null}
            {quote ? (
              <QuoteDetails quote={quote} />
            ) : (
              <div className="quote-placeholder">
                <p>
                  {busy === "quote" || busy === "follow"
                    ? "正在连接腾讯行情…"
                    : "查询报价后显示现价、涨跌和五档盘口。"}
                </p>
              </div>
            )}
          </section>
        ) : (
          <section className="quote-card startup">
            {startupError ? (
              <>
                <p className="error" role="alert">
                  {startupError}
                </p>
                <button
                  type="button"
                  className="secondary"
                  onClick={() => {
                    setStartupError("");
                    setStartupAttempt((attempt) => attempt + 1);
                  }}
                >
                  重试
                </button>
              </>
            ) : (
              <p role="status">正在打开本地数据库…</p>
            )}
          </section>
        )}
      </main>
    </>
  );
}

export default App;
