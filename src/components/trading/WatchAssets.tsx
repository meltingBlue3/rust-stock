import { useId, useState, type FormEvent } from "react";
import { instrumentCurrency, instrumentKey, type QuotesStore } from "../../quotes.ts";
import type { Instrument, Quote } from "../../types.ts";
import { numeric } from "../../trading.ts";
import { calculateHolding, type Asset, type ChangeWatch, type Holding, type Label, type LabelKind, type WatchDialog } from "../../watchAssets.ts";
import { Dialog, NumberCell, StockLabel } from "./shared.tsx";

const kindName = { group: "分组", concept: "概念" };
const defaults: Holding = { costPrice: 0, shares: 0, entryPrice: 0, takeProfit: 0, stopLoss: 0, sortOrder: 0, changeAlert: 0, priceAlert: 0, priceBelow: false };

export function WatchBadges({ asset, labels, max }: { asset?: Asset; labels: Label[]; max?: number }) {
  const assigned = labels.filter((label) => asset?.labels.includes(label.id));
  if (!assigned.length) return null;
  return <span className="phase4e-watch-badges">
    {assigned.slice(0, max).map((label) => <span className={"phase4e-tag " + label.kind} key={label.id} title={label.name}>{label.name}</span>)}
    {max !== undefined && assigned.length > max ? <small>+{assigned.length - max}</small> : null}
  </span>;
}

export function WatchMenu({ stock, disabled, actions }: {
  stock: Instrument; disabled: boolean; actions: { label: string; run: () => void; disabled?: boolean; danger?: boolean }[];
}) {
  const id = useId();
  const [position, setPosition] = useState<{ top: number; left: number }>();
  return <>
    <button type="button" className="watch-remove phase4e-more" aria-label={stock.name + " 快捷操作"} disabled={disabled} popoverTarget={id}
      onClick={(event) => {
        const bounds = event.currentTarget.getBoundingClientRect();
        setPosition({ top: Math.min(bounds.bottom + 3, window.innerHeight - 278), left: Math.max(8, bounds.right - 160) });
      }}>⋯</button>
    <div className="phase4e-watch-menu" id={id} popover="auto" style={position} aria-label={stock.name + " 快捷操作"}>
      {actions.map(({ label, run, disabled, danger }) => <button key={label} type="button" disabled={disabled}
        className={danger ? "danger" : ""} popoverTarget={id} popoverTargetAction="hide" onClick={() => {
          const popover = document.getElementById(id);
          if (popover?.matches(":popover-open")) popover.hidePopover();
          run();
        }}>{label}</button>)}
    </div>
  </>;
}

export function HoldingStrip({ holding, quote }: { holding?: Asset; quote: Quote | null }) {
  if (!holding || ![holding.costPrice, holding.shares, holding.entryPrice, holding.takeProfit, holding.stopLoss].some(Boolean)) return null;
  const { mark, value, pnl, rate } = calculateHolding(holding, quote);
  const distance = (target: number) => mark === null ? null : (target / mark - 1) * 100;
  const target = (label: string, price: number, hit: boolean) => <span className={hit ? "phase4e-tag warn" : ""}>
    {label} <NumberCell value={price} /> · 距 <NumberCell value={distance(price)} percent sign />{hit ? " · 已触及" : ""}
  </span>;
  return <div className="phase4e-holding-strip">
    {holding.shares ? <span>持仓 <strong>{holding.shares.toLocaleString("zh-CN")}</strong> 股</span> : null}
    {holding.costPrice ? <span>成本 <NumberCell value={holding.costPrice} /></span> : null}
    {value !== null ? <span>市值 <NumberCell value={value} /></span> : null}
    {pnl !== null ? <span>浮盈 <NumberCell value={pnl} sign />（<NumberCell value={rate} sign percent />）</span> : null}
    {holding.entryPrice ? <span>建仓 <NumberCell value={holding.entryPrice} /></span> : null}
    {holding.takeProfit ? target("止盈", holding.takeProfit, mark !== null && mark >= holding.takeProfit) : null}
    {holding.stopLoss ? target("止损", holding.stopLoss, mark !== null && mark <= holding.stopLoss) : null}
  </div>;
}

type Common = { close: () => void; change: ChangeWatch };
function useChange(change: ChangeWatch) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  async function run(input: Parameters<ChangeWatch>[0], success?: () => void) {
    if (busy) return;
    setBusy(true); setError("");
    try { await change(input); success?.(); }
    catch (error) { setError(String(error)); }
    finally { setBusy(false); }
  }
  return { busy, error, run };
}
const cashFields = [
  ["costPrice", "股票成本价"], ["shares", "持仓数量（股）"], ["entryPrice", "建仓参考价"], ["sortOrder", "排序值"],
  ["takeProfit", "止盈价"], ["stopLoss", "止损价"], ["changeAlert", "涨跌提醒（%）"], ["priceAlert", "股价提醒"],
] as const;

function HoldingEditor({ stock, asset, quote, change, close }: Common & { stock: Instrument; asset?: Asset; quote?: Quote | null }) {
  const [holding, setHolding] = useState<Holding>(() => asset ? { ...asset } : { ...defaults });
  const [updateChangeAlert, setUpdateChangeAlert] = useState(false);
  const [updatePriceAlert, setUpdatePriceAlert] = useState(false);
  const { busy, error, run } = useChange(change);
  const calc = calculateHolding(holding, quote);
  const currency = instrumentCurrency(stock);
  return <Dialog title="成本、持仓与提醒设置" close={close} busy={busy}>
    <form className="phase4e-dialog-form" onSubmit={(event) => {
      event.preventDefault();
      void run({ type: "holding", key: instrumentKey(stock), holding, updateChangeAlert, updatePriceAlert }, close);
    }}>
      <div className="phase4e-dialog-body">
        <StockLabel stock={stock} />
        <div className="phase4e-form-grid two">
          {cashFields.map(([field, label]) => <label key={field}>{label}{["costPrice", "entryPrice", "takeProfit", "stopLoss", "priceAlert"].includes(field) && currency ? " · " + currency : ""}
            <input type="number" min="0" step={["shares", "sortOrder"].includes(field) ? "1" : "any"} value={holding[field] || ""}
              onChange={(event) => {
                const value = Number(event.target.value);
                setHolding((current) => ({ ...current, [field]: value }));
                if (field === "changeAlert") setUpdateChangeAlert(true);
                if (field === "priceAlert") setUpdatePriceAlert(true);
              }} />
          </label>)}
          <label>股价提醒方向<select value={holding.priceBelow ? "below" : "above"} onChange={(event) => {
            const priceBelow = event.target.value === "below";
            setHolding((current) => ({ ...current, priceBelow }));
            setUpdatePriceAlert(true);
          }}>
            <option value="above">现价 ≥ 提醒价</option><option value="below">现价 ≤ 提醒价</option></select></label>
        </div>
        <p className="phase4e-holding-strip">估算市值 <NumberCell value={calc.value} /> {currency} · 估算浮盈 <NumberCell value={calc.pnl} sign />（<NumberCell value={calc.rate} percent sign />）</p>
        <p className="phase4e-muted">留空或填 0 可清除设置。涨跌提醒同时设置涨幅与跌幅，快捷提醒同步到「价位预警」。</p>
        {error ? <p className="phase4e-message warn" role="alert">{error}</p> : null}
      </div>
      <footer><button type="button" className="btn-secondary" disabled={busy} onClick={close}>取消</button>
        <button className="btn-primary" type="submit" disabled={busy}>保存设置</button></footer>
    </form>
  </Dialog>;
}

function LabelEditor({ kind, stock, asset, labels, close, change }: Common & {
  kind: LabelKind; stock?: Instrument; asset?: Asset; labels: Label[];
}) {
  const { busy, error, run } = useChange(change);
  const [name, setName] = useState("");
  const [order, setOrder] = useState("");
  const [edit, setEdit] = useState<number>();
  const [deleting, setDeleting] = useState<number>();
  const choices = labels.filter((label) => label.kind === kind);
  function save(event: FormEvent) {
    event.preventDefault();
    void run({ type: "save_label", id: edit, kind, name, sortOrder: order ? Number(order) : Math.max(0, ...choices.map((l) => l.sortOrder)) + 1,
      attach: stock ? instrumentKey(stock) : undefined }, () => { setName(""); setOrder(""); setEdit(undefined); });
  }
  return <Dialog title={stock ? "设置" + kindName[kind] : "自选" + kindName[kind] + "管理"} close={close} busy={busy}>
    <div className="phase4e-dialog-body">
      {stock ? <StockLabel stock={stock} /> : null}
      {kind === "concept" ? <p className="phase4e-muted">概念用于独立筛选，单个标的可设置多个概念。</p> : null}
      {!choices.length ? <p className="phase4e-muted">暂无{kindName[kind]}。</p> : null}
      <div className="phase4e-label-list">{choices.map((label, index) => <div key={label.id}>
        {stock ? <label className="inline"><input type="checkbox" disabled={busy} checked={asset?.labels.includes(label.id) ?? false} onChange={(event) =>
          void run({ type: "assign_label", keys: [instrumentKey(stock)], id: label.id, checked: event.target.checked })} />
          <span className={"phase4e-tag " + label.kind}>{label.name}</span></label> : <>
          <span className={"phase4e-tag " + label.kind}>{label.name}</span><small>排序 {label.sortOrder}</small>
          <button type="button" className="phase4e-link" disabled={busy || index === 0} onClick={() => void run({ type: "move_label", id: label.id, offset: -1 })}>上移</button>
          <button type="button" className="phase4e-link" disabled={busy || index === choices.length - 1} onClick={() => void run({ type: "move_label", id: label.id, offset: 1 })}>下移</button>
          <button type="button" className="phase4e-link" disabled={busy} onClick={() => { setEdit(label.id); setName(label.name); setOrder(String(label.sortOrder)); }}>重命名 / 排序</button>
          <button type="button" className="phase4e-link danger" disabled={busy} onClick={() => setDeleting(label.id)}>删除</button>
        </>}
      </div>)}</div>
      {deleting !== undefined ? <div className="phase4e-message warn">
        删除「{choices.find((l) => l.id === deleting)?.name}」并解除相关标的归属？
        <button type="button" className="phase4e-link danger" disabled={busy} onClick={() => void run({ type: "delete_label", id: deleting }, () => {
          if (edit === deleting) { setEdit(undefined); setName(""); setOrder(""); } setDeleting(undefined);
        })}>确认删除</button>
        <button type="button" className="phase4e-link" disabled={busy} onClick={() => setDeleting(undefined)}>取消</button>
      </div> : null}
      <form className="phase4e-label-add" onSubmit={save}>
        <label>{edit !== undefined ? "修改名称" : "新建" + kindName[kind]}<input required maxLength={64} value={name} onChange={(event) => setName(event.target.value)} /></label>
        <label>排序值<input type="number" min={0} step={1} value={order} onChange={(event) => setOrder(event.target.value)} /></label>
        <button type="submit" className="btn-primary" disabled={busy}>{stock ? "新增并绑定" : edit !== undefined ? "保存修改" : "添加"}</button>
        {edit !== undefined ? <button type="button" className="phase4e-link" onClick={() => { setEdit(undefined); setName(""); setOrder(""); }}>取消修改</button> : null}
      </form>
      {error ? <p className="phase4e-message warn" role="alert">{error}</p> : null}
    </div>
    <footer><button className="btn-secondary" type="button" disabled={busy} onClick={close}>完成</button></footer>
  </Dialog>;
}

function Overview({ stocks, assets, labels, quotes, alertKeys, close, change, onStock, onHolding }: Common & {
  stocks: Instrument[]; assets: Map<string, Asset>; labels: Label[]; quotes: QuotesStore; alertKeys: ReadonlyMap<string, number>;
  onStock: (stock: Instrument) => void; onHolding: (stock: Instrument) => void;
}) {
  const [checked, setChecked] = useState<Set<string>>(new Set());
  const [labelId, setLabelId] = useState("");
  const { busy, error, run } = useChange(change);
  const selectedKeys = stocks.map(instrumentKey).filter((key) => checked.has(key));
  return <Dialog title="自选持仓与分组概念全览" close={close} busy={busy} wide drawer>
    <div className="phase4e-dialog-body">
      <div className="phase4e-filters phase4e-overview-toolbar">
        <span>已选 {selectedKeys.length} 项</span>
        <select value={labelId} onChange={(event) => setLabelId(event.target.value)} aria-label="批量管理标签"><option value="">选择分组或概念</option>
          {labels.map((label) => <option key={label.id} value={label.id}>{kindName[label.kind]} · {label.name}</option>)}</select>
        {[true, false].map((checked) => <button type="button" key={String(checked)} className="btn-secondary"
          disabled={!labelId || !selectedKeys.length || busy} onClick={() => void run({ type: "assign_label", keys: selectedKeys, id: Number(labelId), checked })}>
          {checked ? "批量绑定" : "批量解绑"}</button>)}
      </div>
      {error ? <p className="phase4e-message warn" role="alert">{error}</p> : null}
      <div className="phase4e-table-wrap"><table className="phase4e-table"><thead><tr><th><input type="checkbox" aria-label="选择全部自选"
        disabled={!stocks.length} checked={stocks.length > 0 && selectedKeys.length === stocks.length} onChange={(event) =>
        setChecked(event.target.checked ? new Set(stocks.map(instrumentKey)) : new Set())} /></th>
        {["标的", "分组 / 概念", "现价", "涨跌", "成本 × 持仓", "浮盈额 / 率", "止盈 / 止损", "价位预警", "操作"].map((x) => <th key={x}>{x}</th>)}</tr></thead>
        <tbody>{stocks.map((stock) => {
          const key = instrumentKey(stock), asset = assets.get(key), entry = quotes.byKey[key], q = entry?.quote;
          const calc = calculateHolding(asset, q);
          return <tr key={key}>
            <td><input type="checkbox" aria-label={"选择 " + stock.name} checked={checked.has(key)} onChange={(event) => {
              const active = event.target.checked;
              setChecked((previous) => { const next = new Set(previous); if (active) next.add(key); else next.delete(key); return next; });
            }} /></td>
            <td><button type="button" className="phase4e-link" onClick={() => { onStock(stock); close(); }}><StockLabel stock={stock} /></button></td>
            <td><WatchBadges asset={asset} labels={labels} /></td>
            <td><NumberCell value={calc.mark} /> {entry?.staleError ? <span className="phase4e-tag warn">旧</span> : null}</td>
            <td><NumberCell value={q?.changePercent} percent sign /></td>
            <td>{asset?.costPrice || asset?.shares ? <>{numeric.format(asset?.costPrice ?? 0)} × {asset?.shares ?? 0}</> : "—"}</td>
            <td><NumberCell value={calc.pnl} sign /> / <NumberCell value={calc.rate} percent sign /></td>
            <td><NumberCell value={asset?.takeProfit || null} /> / <NumberCell value={asset?.stopLoss || null} /></td>
            <td>{alertKeys.has(key) ? "启用" : "—"}</td>
            <td><button type="button" className="phase4e-link" onClick={() => onHolding(stock)}>设置</button></td>
          </tr>;
        })}</tbody></table></div>
      {!stocks.length ? <p className="phase4e-muted">当前筛选下暂无自选标的。</p> : null}
    </div>
    <footer><button type="button" className="btn-secondary" disabled={busy} onClick={close}>关闭全览</button></footer>
  </Dialog>;
}

export function WatchAssetDialogs({ dialog, assets, labels, stocks, quotes, alertKeys, onStock, onDialog, change }: {
  dialog: WatchDialog; assets: Map<string, Asset>; labels: Label[]; stocks: Instrument[]; quotes: QuotesStore; alertKeys: ReadonlyMap<string, number>;
  onStock: (stock: Instrument) => void; onDialog: (dialog: WatchDialog | null) => void; change: ChangeWatch;
}) {
  const close = () => onDialog(null);
  if (dialog.type === "holding") {
    const key = instrumentKey(dialog.stock);
    return <HoldingEditor key={key} stock={dialog.stock} asset={assets.get(key)} quote={quotes.byKey[key]?.quote} change={change} close={close} />;
  }
  if (dialog.type === "overview") return <Overview assets={assets} labels={labels} stocks={stocks} quotes={quotes} alertKeys={alertKeys} close={close}
    change={change} onStock={onStock} onHolding={(stock) => onDialog({ type: "holding", stock })} />;
  const stock = dialog.type === "membership" ? dialog.stock : undefined;
  return <LabelEditor key={dialog.kind + (stock ? instrumentKey(stock) : "")} kind={dialog.kind} stock={stock}
    asset={stock ? assets.get(instrumentKey(stock)) : undefined} labels={labels} change={change} close={close} />;
}
