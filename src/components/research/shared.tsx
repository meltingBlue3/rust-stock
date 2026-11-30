import { useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { Instrument } from "../../types.ts";
import { marketTime, openUrl, useResearch, type OpenStock } from "../../research.ts";

export function Segments<T extends string>({ options, value, set, label }: {
  options: readonly (readonly [T, string])[]; value: T; set: (value: T) => void; label: string;
}) {
  return <div className="research-segments" role="group" aria-label={label}>
    {options.map(([id, text]) => <button type="button" key={id} aria-pressed={value === id} onClick={() => set(id)}>{text}</button>)}
  </div>;
}

export function Provenance({ children, fetchedAt, warning = false, live = false }: {
  children: ReactNode; fetchedAt?: number; warning?: boolean; live?: boolean;
}) {
  return <span className={`mb-provenance ${warning ? "warning" : live ? "live" : ""}`}>
    <i />{children}{fetchedAt ? ` · ${marketTime(fetchedAt)} CST` : ""}
  </span>;
}

export function Refresh({ busy, run, label = "刷新" }: { busy?: boolean; run: () => void; label?: string }) {
  return <button type="button" className="mb-action primary" onClick={run} disabled={busy}>{busy ? "正在读取…" : label}</button>;
}

export function Feedback({ busy, error, hasData, empty = "暂无数据", retry, children }: {
  busy?: boolean; error?: string; hasData: boolean; empty?: string; retry?: () => void; children?: ReactNode;
}) {
  return <>{error ? <div className="research-warning" role="alert">{error} {retry ? <button className="mb-link" type="button" onClick={retry}>重试</button> : null}</div> : null}
    {!hasData && busy ? <div className="research-skeleton" role="status" aria-label="正在加载"><i/><i/><i/></div> : null}
    {!hasData && !busy && !error ? <div className="research-empty" role="status"><p>{empty}</p>{children}</div> : null}</>;
}

export function External({ url, children = "原文 ↗" }: { url: string; children?: ReactNode }) {
  const [error, setError] = useState("");
  if (!url) return null;
  return <><a className="mb-link" href={url} target="_blank" rel="noopener noreferrer" onClick={(event) => {
    if (!("__TAURI_INTERNALS__" in window)) return;
    event.preventDefault();
    setError("");
    void openUrl(url).catch((error: unknown) => setError(String(error)));
  }}>{children}</a>{error ? <small className="research-error" role="alert">{error}</small> : null}</>;
}

export function Stock({ instrument, context, open }: { instrument: Instrument; context: string; open: OpenStock }) {
  return <button className="mb-link research-stock" type="button" onClick={() => open(instrument.market, instrument.symbol, context)}>
    <span className="research-tag">{instrument.market}</span> <b>{instrument.name}</b> <small>{instrument.symbol}</small>
  </button>;
}

export function TextInput({ value, set, label, ...rest }: {
  value: string; set: (value: string) => void; label: string; type?: string; placeholder?: string;
  step?: string;
}) {
  return <input className="mb-input" aria-label={label} title={label} value={value} onChange={(event) => set(event.currentTarget.value)} {...rest} />;
}

export function Drawer({ title, subtitle, close, children }: { title: string; subtitle?: string; close: () => void; children: ReactNode }) {
  const dialog = useRef<HTMLElement>(null);
  useEffect(() => {
    dialog.current?.focus({ preventScroll: true });
  }, []);
  return <aside className="research-drawer mb-card" role="dialog" aria-modal="false" aria-label={title} tabIndex={-1} ref={dialog} onKeyDown={(event) => {
    if (event.key === "Escape") { event.stopPropagation(); close(); }
  }}>
    <header className="mb-card-head"><div><h2>{title}</h2>{subtitle ? <small>{subtitle}</small> : null}</div><button type="button" className="mb-action" onClick={close}>关闭</button></header>
    <div className="research-drawer-body">{children}</div>
  </aside>;
}

export function ArticleDrawer({ title, subtitle, url, department, close }: { title: string; subtitle: string; url: string; department?: string; close: () => void }) {
  const content = useResearch(JSON.stringify([url, department]), () => invoke<string>("research_article", { url, department: department ?? null }));
  return <Drawer title={title} subtitle={subtitle} close={close}>
    <External url={url} />
    <Feedback busy={content.busy} error={content.error} hasData={!!content.data} retry={content.reload} />
    {content.data ? <div className="research-article">{content.data}</div> : null}
  </Drawer>;
}

export function Table({ headers, children, sticky = false }: { headers: string[]; children: ReactNode; sticky?: boolean }) {
  return <div className="research-table-wrap"><table className={`mb-table research-table ${sticky ? "research-sticky" : ""}`}>
    <thead><tr>{headers.map((header) => <th key={header} scope="col">{header}</th>)}</tr></thead><tbody>{children}</tbody>
  </table></div>;
}
