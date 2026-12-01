import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { instrumentDisplayCode, instrumentKey, marketBadgeInfo } from "../../quotes.ts";
import type { Instrument } from "../../types.ts";
import { numeric, signed, tone } from "../../trading.ts";

export function Dialog({ title, close, wide = false, drawer = false, busy = false, children }: {
  title: string; close: () => void; wide?: boolean; drawer?: boolean; busy?: boolean; children: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const element = ref.current;
    element?.showModal();
    return () => element?.close();
  }, []);
  return <dialog ref={ref} className={"phase4e-dialog" + (wide ? " wide" : "") + (drawer ? " drawer" : "")}
    aria-label={title} onCancel={(event) => { event.preventDefault(); if (!busy) close(); }}
    onClick={(event) => { if (event.currentTarget === event.target && !busy) close(); }}>
    <section>
      <header><h2>{title}</h2><button type="button" aria-label="关闭窗口" disabled={busy} onClick={close}>×</button></header>
      {children}
    </section>
  </dialog>;
}

export function StockLabel({ stock }: { stock: Instrument }) {
  const badge = marketBadgeInfo(stock);
  return <span className="phase4e-stock"><span className={"watch-mkt " + badge.cssClass}>{badge.short}</span>
    <strong>{stock.name}</strong><small>{instrumentDisplayCode(stock)}</small></span>;
}

export function InstrumentPicker({ value, onChange }: { value?: Instrument; onChange: (stock?: Instrument) => void }) {
  const [query, setQuery] = useState("");
  const [matches, setMatches] = useState<{ query: string; rows: Instrument[]; error?: string }>();
  const [focus, setFocus] = useState(false);
  const [highlight, setHighlight] = useState(-1);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    const q = query.trim();
    if (value || !q) return;
    let current = true;
    const task = window.setTimeout(() => {
      void invoke<Instrument[]>("search_instruments", { query: q, limit: 10 }).then((rows) => {
        if (current) setMatches({ query: q, rows });
      }).catch((error: unknown) => {
        if (current) setMatches({ query: q, rows: [], error: String(error) });
      });
    }, 250);
    return () => { current = false; window.clearTimeout(task); };
  }, [query, value]);
  const current = matches?.query === query.trim() ? matches : undefined;
  const rows = current?.rows ?? [];
  const choose = (stock: Instrument) => {
    setFocus(false);
    onChange(stock);
    setQuery("");
  };
  return <div className="phase4e-picker">
    {value ? <div className="phase4e-picker-selected"><StockLabel stock={value} />
      <button type="button" className="phase4e-link" onClick={() => { onChange(undefined); window.requestAnimationFrame(() => input.current?.focus()); }}>更换标的</button>
    </div> : <label>标的 <input ref={input} value={query} placeholder="代码 / 名称 / 拼音" onFocus={() => setFocus(true)}
      onBlur={() => setFocus(false)} onChange={(event) => { setQuery(event.target.value); setHighlight(-1); }}
      aria-autocomplete="list" onKeyDown={(event) => {
        if (event.key === "Escape" && focus && !!query) { event.preventDefault(); setFocus(false); }
        if (!rows.length) return;
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          event.preventDefault();
          setHighlight((i) => event.key === "ArrowDown" ? (i + 1) % rows.length : (i > 0 ? i - 1 : rows.length - 1));
        } else if (event.key === "Enter") {
          event.preventDefault();
          choose(rows[Math.max(0, highlight)]);
        }
      }} /></label>}
    {focus && !value && query.trim() ? <div className="phase4e-picker-options">
      {rows.map((stock, index) => <button className={highlight === index ? "selected" : ""} type="button" key={instrumentKey(stock)}
        onMouseDown={(event) => event.preventDefault()} onClick={() => choose(stock)}><StockLabel stock={stock} /></button>)}
      {!rows.length ? <small>{current?.error ?? (current ? "没有匹配的标的" : "正在搜索…")}</small> : null}
    </div> : null}
  </div>;
}

export function NumberCell({ value, percent = false, sign = false, decimals = 2 }: {
  value: number | null | undefined; percent?: boolean; sign?: boolean; decimals?: number;
}) {
  const display = value == null ? "—" : decimals === 2
    ? (sign ? signed(value) : numeric.format(value))
    : (sign && value > 0 ? "+" : "") + value.toLocaleString("zh-CN", { minimumFractionDigits: decimals, maximumFractionDigits: decimals });
  return <span className={"phase4e-number " + (sign && value != null ? tone(value) : "")}>
    {display}{value != null && percent ? "%" : ""}
  </span>;
}
