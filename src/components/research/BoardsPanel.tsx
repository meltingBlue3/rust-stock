import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { fmt, marketDate, tone, useResearch, yuan, type OpenStock } from "../../research.ts";
import type { Instrument, Quote } from "../../types.ts";
import { Drawer, Feedback, Provenance, Refresh, Segments, Stock, Table, TextInput } from "./shared.tsx";

type Dated<T> = { date: string; fallback: boolean; data: T; fetchedAt: number };
type Rank = { instrument: Instrument; reason: string; price: number | null; change: number | null; net: number | null; buy: number | null; sell: number | null; turnover: number | null; amount: number | null; capitalization: number | null };
type Seat = { branch: string; narrative: string; buy: number; sell: number; net: number; buyRatio: number | null; sellRatio: number | null };
type Seats = { buy: Seat[]; sell: Seat[] };
type SeatStock = Pick<Rank, "instrument" | "change"> & Partial<Pick<Rank, "price" | "reason">>;
type Motion = SeatStock & { seats: Seats };
type Motions = { rows: Motion[]; errors: string[] };
type HotMoney = { name: string; real_name: string; tier: string; style: string; risk_level: string; seats: { branch: string; primary: boolean }[] };
type Directory = {
  meta: { disclaimer: string }; remoteUrl: string; hot_money_list: HotMoney[];
  special_seats: { retail_cluster: { seats: string[] }; quant_seats: { seats: { branch: string; type: string }[] } };
};
type LadderRow = { instrument: Instrument; boardType: string; time: string; description: string; height: number; seal: number | null; sealRatio: number | null; amount: number | null; concepts: string[]; heat: number | null };
type Plate = { name: string; code: string; heat: number | null; rows: LadderRow[]; broken: LadderRow[] };
type Ladder = { rows: LadderRow[]; broken: LadderRow[]; plates: Plate[]; hot: LadderRow[]; limitCount: number; maxHeight: number };
const views = [["rank", "龙虎榜明细"], ["motions", "游资 · 机构动向"], ["ladder", "涨停梯队"]] as const;
const ladders = [["height", "涨停高度"], ["plates", "板块热度"], ["stock", "个股热度"], ["broken", "炸板股"]] as const;
const motionTabs = [["hot", "游资动向"], ["fund", "机构动向"]] as const;
const defaultDisclaimer = "游资花名与席位映射为社区推断，席位可能迁移或复用。";

function normalize(branch: string) { return branch.replace(/证券|股份有限公司|有限责任公司|有限公司|营业部|[（(][^）)]*[）)]|\s/g, ""); }

function classify(branch: string, directory?: Directory) {
  const text = normalize(branch);
  const matches = (source: string) => {
    const candidate = normalize(source);
    return candidate.length >= 4 && (text.includes(candidate) || (text.length >= 4 && candidate.includes(text)));
  };
  if (branch.includes("机构专用")) return { category: "机构", name: "", profile: "" };
  if (/沪股通专用|深股通专用/.test(branch)) return { category: "北向", name: "", profile: "" };
  const special = directory?.special_seats;
  const quant = special?.quant_seats.seats.find((seat) => matches(seat.branch));
  if (quant) return { category: "量化", name: quant.type, profile: "" };
  if (special?.retail_cluster.seats.some(matches)) return { category: "散户", name: "拉萨天团", profile: "" };
  const candidates = directory?.hot_money_list.flatMap((person) => person.seats.filter((seat) => matches(seat.branch)).map((seat) => ({ person, seat })));
  const person = candidates?.sort((a, b) => Number(b.seat.primary) - Number(a.seat.primary) || b.seat.branch.length - a.seat.branch.length)[0]?.person;
  if (person) return { category: "游资", name: person.name, profile: [person.tier, person.style, person.risk_level ? `风险 ${person.risk_level}` : ""].filter(Boolean).join(" · ") };
  return { category: "营业部", name: "", profile: "" };
}

export function BoardsPanel({ open }: { open: OpenStock }) {
  const [view, setView] = useState<typeof views[number][0]>("rank");
  const [selected, setSelected] = useState("");
  const [keyword, setKeyword] = useState("");
  const [reason, setReason] = useState("");
  const [seat, setSeat] = useState<{ row: SeatStock; date: string } | null>(null);
  const [directoryEditor, setDirectoryEditor] = useState(false);
  const [directoryOverride, setDirectoryOverride] = useState<Directory>();
  const [plate, setPlate] = useState<Plate | null>(null);
  const [ladderView, setLadderView] = useState<typeof ladders[number][0]>("height");
  const [motionView, setMotionView] = useState<typeof motionTabs[number][0]>("hot");
  const rank = useResearch(selected, () => invoke<Dated<Rank[]>>("research_board", { board: "rank", date: selected || null }), view !== "ladder");
  const ladder = useResearch(selected, () => invoke<Dated<Ladder>>("research_board", { board: "ladder", date: selected || null }), view === "ladder");
  const ladderData = ladder.data?.data;
  const quoteInputs = [...new Set([...(ladderData?.rows ?? []), ...(ladderData?.hot ?? []), ...(ladderData?.broken ?? [])]
    .map(({ instrument }) => `${instrument.market}:stock:${instrument.symbol}`))];
  const liveQuotes = useResearch(quoteInputs.join(","), () => invoke<Quote[]>("quote_batch", { inputs: quoteInputs }), view === "ladder" && !!quoteInputs.length);
  const ladderQuotes = new Map((liveQuotes.data ?? []).map((quote) => [quote.symbol, quote]));
  const date = (view === "ladder" ? ladder.data : rank.data)?.date;
  const motions = useResearch(date ?? "", () => invoke<Motions>("research_motions", { date }), view === "motions" && !!date && !!rank.data?.data.length);
  const directoryRemote = useResearch("seat-directory", () => invoke<Directory>("research_seat_directory", { action: "read", url: null, value: null }), view !== "ladder");
  const directory = directoryOverride ?? directoryRemote.data;
  const current = view === "ladder" ? ladder : rank;
  const context = `${views.find(([option]) => option === view)?.[1]}${date ? `（${date}）` : ""}`;
  const ranks = rank.data?.data ?? [];
  const query = keyword.trim();
  const rows = ranks.filter((row) => (!reason || row.reason === reason) && (!query || row.instrument.symbol.includes(query) || row.instrument.name.includes(query)));
  const exactEmpty = !!selected && !current.busy && !current.error && (view === "ladder" ? !(ladder.data?.data.limitCount || ladder.data?.data.broken.length) : !ranks.length);
  const selectView = (next: typeof view) => { setView(next); setSeat(null); setPlate(null); setDirectoryEditor(false); };
  const selectDate = (date: string) => { setSelected(date); setSeat(null); setPlate(null); };
  return <section className="research-view" aria-label="龙虎榜与涨停">
    <div className="mb-toolbar research-toolbar">
      <Segments options={views} value={view} set={selectView} label="龙虎榜与涨停视图" />
      <label className="research-inline">交易日 <TextInput type="date" value={selected} set={selectDate} label="交易日" /></label>
      <button className="mb-action" type="button" aria-pressed={!selected} onClick={() => selectDate("")}>最近已发布日</button>
      <Provenance fetchedAt={current.data?.fetchedAt} warning={!!current.error || current.data?.fallback || exactEmpty}>
        {view === "ladder" ? "自在复盘" : "东方财富"}{date ? current.data?.fallback ? ` · 自动回退至最近交易日 ${date}` : ` · ${date}` : ""}
      </Provenance>
      {view !== "ladder" ? <button className="mb-action" type="button" onClick={() => setDirectoryEditor(true)}>游资名录维护</button> : null}
      <Refresh run={() => { current.reload(); if (view === "motions") motions.reload(); if (view === "ladder") liveQuotes.reload(); }} busy={current.busy || (view === "motions" && !!ranks.length && motions.busy)} />
    </div>
    <div className="research-body">
      <Feedback busy={current.busy} error={current.error} hasData={!!current.data && !exactEmpty} retry={current.reload} empty={view !== "ladder" && selected === marketDate() ? "所选交易日龙虎榜尚未发布（通常于 17:00 后发布）" : "所选交易日没有已发布的数据"}>
        <button className="mb-action primary" type="button" onClick={() => selectDate("")}>切换至最近已发布交易日</button>
      </Feedback>
      {view === "rank" && ranks.length ? <section className="mb-card">
        <header className="mb-card-head"><h2>龙虎榜明细</h2><div className="research-inline">
          <label>上榜原因 <select className="mb-input" value={reason} onChange={(event) => setReason(event.currentTarget.value)}><option value="">全部原因</option>
            {[...new Set(ranks.map((row) => row.reason).filter(Boolean))].map((reason) => <option key={reason}>{reason}</option>)}
          </select></label>
          <TextInput label="股票快筛" placeholder="股票代码或名称" value={keyword} set={setKeyword} />
        </div></header>
        <Feedback hasData={!!rows.length} empty="没有符合筛选的龙虎榜数据" />
        {rows.length ? <Table sticky headers={["标的", "收盘价", "涨跌幅", "龙虎榜净买额", "买入额", "卖出额", "成交额", "换手率 ↓", "流通市值", "上榜原因", "操作"]}>
          {rows.map((row, index) => <tr key={`${row.instrument.symbol}:${row.reason}:${index}`}>
            <td><Stock instrument={row.instrument} context={context} open={open} /></td><td>{fmt(row.price)}</td><td className={tone(row.change)}>{fmt(row.change, "%")}</td>
            <td className={tone(row.net)}>{yuan(row.net)}</td><td>{yuan(row.buy)}</td><td>{yuan(row.sell)}</td><td>{yuan(row.amount)}</td>
            <td>{fmt(row.turnover, "%")}</td><td>{yuan(row.capitalization)}</td><td>{row.reason}</td>
            <td className="research-actions"><button type="button" className="mb-link" onClick={() => date && setSeat({ row, date })}>席位明细</button><button type="button" className="mb-link" onClick={() => open(row.instrument.market, row.instrument.symbol, context)}>看盘 ↗</button></td>
          </tr>)}
        </Table> : null}
      </section> : null}
      {view === "motions" && !!ranks.length ? <section className="mb-card">
        <header className="mb-card-head"><Segments options={motionTabs} value={motionView} set={setMotionView} label="动向类型" /><span>全榜席位汇总 · 缓存 10 分钟</span></header>
        <Feedback busy={motions.busy} error={motions.error ?? directoryRemote.error} hasData={!!motions.data?.rows.length} retry={() => { motions.reload(); directoryRemote.reload(); }} empty="该交易日暂无匹配席位" />
        {motions.data?.errors.length ? <div className="research-warning">{motions.data.errors.length} 只股票的席位暂时无法读取。<button className="mb-link" type="button" onClick={motions.reload}>重试</button></div> : null}
        {motions.data && directory ? <MotionTable rows={motions.data.rows} mode={motionView} directory={directory} open={open} context={context} seats={(row) => date && setSeat({ row, date })} /> : null}
      </section> : null}
      {view === "ladder" && ladder.data && !exactEmpty ? <LadderView ladder={ladder.data.data} date={ladder.data.date} view={ladderView} setView={setLadderView} open={open} context={context} selectPlate={setPlate} quotes={ladderQuotes} /> : null}
      {!current.busy && current.data && !exactEmpty && view !== "ladder" && !ranks.length ? <Feedback hasData={false} empty="暂无已发布的龙虎榜" /> : null}
    </div>
    {seat ? <SeatDrawer key={`${seat.date}:${seat.row.instrument.symbol}`} row={seat.row} date={seat.date} directory={directory} open={open} context={context} close={() => setSeat(null)} edit={() => setDirectoryEditor(true)} /> : null}
    {plate ? <Drawer title={`${plate.name} · 涨停 / 炸板成分`} subtitle={`${date ?? ""} · 现价来自腾讯行情`} close={() => setPlate(null)}>
      <LadderRows rows={plate.rows} open={open} context={context} quotes={ladderQuotes} /><h3>炸板股</h3><LadderRows rows={plate.broken} open={open} context={context} quotes={ladderQuotes} />
    </Drawer> : null}
    {directoryEditor ? <DirectoryDrawer value={directory} close={() => setDirectoryEditor(false)} save={(value) => { setDirectoryOverride(value); setDirectoryEditor(false); }} /> : null}
  </section>;
}

function uniqueSeats(seats: Seats) {
  const unique = new Map<string, Seat>();
  for (const seat of [...seats.buy, ...seats.sell]) {
    const old = unique.get(seat.branch);
    if (!old || seat.buy + seat.sell > old.buy + old.sell) unique.set(seat.branch, seat);
  }
  return [...unique.values()];
}

function SeatDrawer({ row, date, directory, open, context, close, edit }: {
  row: SeatStock; date: string; directory?: Directory; open: OpenStock; context: string; close: () => void; edit: () => void;
}) {
  const data = useResearch(row.instrument.symbol, () => invoke<Seats>("research_seats", { date, code: row.instrument.symbol }));
  const stock = row.instrument;
  const buys = data.data?.buy.slice(0, 5) ?? [];
  const sells = data.data?.sell.slice(0, 5) ?? [];
  const buy = buys.reduce((sum, row) => sum + row.buy, 0);
  const sell = sells.reduce((sum, row) => sum + row.sell, 0);
  return <Drawer title={`${stock.name} · 席位明细`} subtitle={`${stock.market}:${stock.symbol} · ${date} · ${fmt(row.price)} · ${fmt(row.change, "%")}`} close={close}>
    <div className="research-inline"><button className="mb-action primary" type="button" onClick={() => open(stock.market, stock.symbol, context)}>在看盘工作台打开 ↗</button><Refresh busy={data.busy} run={data.reload} /></div>
    {row.reason ? <p>{row.reason}</p> : null}
    <p>同一标的多个上榜原因的重复营业部按成交额去重。</p>
    <Feedback busy={data.busy} error={data.error} hasData={!!(buys.length || sells.length)} retry={data.reload} empty="暂无席位明细" />
    {data.data && (buys.length || sells.length) ? <>
      <div className="research-inline"><span className="bull">买入 {yuan(buy)}</span><span className="bear">卖出 {yuan(sell)}</span><b className={tone(buy - sell)}>净额 {yuan(buy - sell)}</b></div>
      {buy + sell > 0 ? <div className="research-split" role="img" aria-label={`买入占比 ${fmt(buy / (buy + sell) * 100, "%")}`}><i style={{ width: `${buy / (buy + sell) * 100}%` }}/></div> : null}
      {([["买入前 5 席位", buys], ["卖出前 5 席位", sells]] as const).map(([name, rows]) => <section key={name}><h3>{name}</h3><Table headers={["营业部 / 归属", "买入", "卖出", "净额", "买 / 卖占比"]}>
        {rows.map((seat) => { const identity = classify(seat.branch, directory); return <tr key={seat.branch}>
          <th scope="row">{seat.branch}<small><span className="research-tag" data-seat={identity.category}>{identity.category} {identity.name}</span> {identity.profile}</small></th>
          <td>{yuan(seat.buy)}</td><td>{yuan(seat.sell)}</td><td className={tone(seat.net)}>{yuan(seat.net)}</td><td>{fmt(seat.buyRatio, "%")} / {fmt(seat.sellRatio, "%")}</td>
        </tr>; })}
      </Table></section>)}
    </> : null}
    <p>{directory?.meta?.disclaimer || defaultDisclaimer}</p><button className="mb-action" type="button" onClick={edit}>维护游资名录</button>
  </Drawer>;
}

function MotionTable({ rows, mode, directory, open, context, seats }: {
  rows: Motion[]; mode: "hot" | "fund"; directory: Directory; open: OpenStock; context: string; seats: (row: Motion) => void;
}) {
  if (mode === "fund") {
    const stocks = rows.map((row) => {
      const institution = (seat: Seat) => classify(seat.branch, directory).category === "机构";
      const active = uniqueSeats(row.seats).filter(institution);
      const buy = active.reduce((sum, seat) => sum + seat.buy, 0);
      const sell = active.reduce((sum, seat) => sum + seat.sell, 0);
      return { row, buy, sell, buyers: row.seats.buy.filter(institution).length, sellers: row.seats.sell.filter(institution).length };
    }).filter(({ buyers, sellers }) => buyers + sellers > 0).sort((a, b) => b.buy - b.sell - (a.buy - a.sell));
    return stocks.length ? <Table sticky headers={["标的", "涨跌幅", "买方机构", "卖方机构", "机构买入", "机构卖出", "机构净额", "操作"]}>
      {stocks.map(({ row, buy, sell, buyers, sellers }) => <tr key={row.instrument.symbol}><td><Stock instrument={row.instrument} context={context} open={open} /></td><td className={tone(row.change)}>{fmt(row.change, "%")}</td><td>{buyers}</td><td>{sellers}</td><td>{yuan(buy)}</td><td>{yuan(sell)}</td><td className={tone(buy - sell)}>{yuan(buy - sell)}</td>
        <td><button type="button" className="mb-link" onClick={() => seats(row)}>席位</button><button type="button" className="mb-link" onClick={() => open(row.instrument.market, row.instrument.symbol, context)}>看盘 ↗</button></td></tr>)}
    </Table> : <Feedback hasData={false} empty="该交易日暂无机构席位" />;
  }
  type Operation = { row: Motion; buy: number; sell: number };
  const people = new Map<string, { name: string; profile: string; ops: Map<string, Operation>; buy: number; sell: number }>();
  for (const row of rows) for (const seat of uniqueSeats(row.seats)) {
    const identity = classify(seat.branch, directory);
    if (identity.category !== "游资") continue;
    const person = people.get(identity.name) ?? { ...identity, ops: new Map(), buy: 0, sell: 0 };
    const op = person.ops.get(row.instrument.symbol) ?? { row, buy: 0, sell: 0 };
    person.buy += seat.buy; person.sell += seat.sell; op.buy += seat.buy; op.sell += seat.sell;
    person.ops.set(row.instrument.symbol, op); people.set(identity.name, person);
  }
  return people.size ? <Table headers={["游资", "操作个股", "合计买入", "合计卖出", "净额"]}>
    {[...people.values()].sort((a, b) => b.buy + b.sell - a.buy - a.sell).map((person) => <tr key={person.name}>
      <th scope="row"><span className="research-tag bull">{person.name}</span><small>{person.profile}</small></th>
      <td><div className="research-inline">{[...person.ops.values()].map(({ row, buy, sell }) => <span className="research-trade-chip" key={row.instrument.symbol}><Stock instrument={row.instrument} context={context} open={open} /> <b className={tone(row.change)}>{fmt(row.change, "%")}</b> 买 {yuan(buy)} · 卖 {yuan(sell)}</span>)}</div></td>
      <td>{yuan(person.buy)}</td><td>{yuan(person.sell)}</td><td className={tone(person.buy - person.sell)}>{yuan(person.buy - person.sell)}</td>
    </tr>)}
  </Table> : <Feedback hasData={false} empty="该交易日暂无匹配的游资席位" />;
}

function LadderView({ ladder, date, view, setView, open, context, selectPlate, quotes }: {
  ladder: Ladder; date: string; view: typeof ladders[number][0]; setView: (value: typeof ladders[number][0]) => void; open: OpenStock; context: string; selectPlate: (plate: Plate) => void; quotes: Map<string, Quote>;
}) {
  const heights = new Map<number, LadderRow[]>();
  for (const row of ladder.rows) {
    if (row.height > 0) {
      const group = heights.get(row.height) ?? [];
      group.push(row);
      heights.set(row.height, group);
    }
  }
  const sealed = ladder.limitCount + ladder.broken.length;
  return <>
    <div className="research-kpis four">
      {[["涨停家数", ladder.limitCount], ["最高连板高度", ladder.maxHeight], ["炸板家数 / 封板率", `${ladder.broken.length} / ${sealed ? fmt(ladder.limitCount / sealed * 100, "%") : "—"}`], ["最强主线板块", ladder.plates[0]?.name ?? "—"]].map(([label, value]) => <div className="mb-card" key={label}><span>{label}</span><strong>{value}</strong></div>)}
    </div>
    <section className="mb-card">
      <header className="mb-card-head"><Segments options={ladders} value={view} set={setView} label="涨停梯队视图" /><span>现价 · 腾讯最新行情</span></header>
      {view === "height" ? <div className="research-card-pad">
        <Feedback hasData={!!heights.size} empty="暂无连板数据" />
        {[...heights].sort(([a], [b]) => b - a).map(([height, rows], index) => <details className="research-height" key={`${date}:${height}`} open={index < 3 || undefined}>
          <summary>{height} 连板 <small>{rows.length} 只</small></summary>
          <div className="research-ladder-grid">{rows.map((row) => {
            const quote = quotes.get(row.instrument.symbol);
            return <article className="research-ladder-card" key={row.instrument.symbol} data-board-type={row.boardType}>
              <div className="research-inline"><Stock instrument={row.instrument} context={context} open={open} /><span className="research-tag">{row.boardType}</span><b>{row.description}</b></div>
              <p>{fmt(quote?.price)} <span className={tone(quote?.changePercent)}>{fmt(quote?.changePercent, "%")}</span> · 首封 {row.time || "—"}</p>
              <small>封单比 {fmt(row.sealRatio, "%")} · 封单 {fmt(row.seal, " 亿")} · 成交额 {fmt(row.amount, " 亿")}</small>
              <div className="research-inline">{row.concepts.map((concept) => {
                const plate = ladder.plates.find((item) => item.name === concept);
                return plate ? <button type="button" className="mb-link" key={concept} onClick={() => selectPlate(plate)}>{concept}</button> : <span className="research-tag" key={concept}>{concept}</span>;
              })}</div>
            </article>;
          })}</div>
        </details>)}
      </div> : null}
      {view === "plates" ? <Table headers={["板块", "热度", "涨停家数", "炸板家数", "操作"]}>{ladder.plates.map((plate) => <tr key={plate.code}>
        <th scope="row">{plate.name}</th><td>{fmt(plate.heat)}</td><td>{plate.rows.length}</td><td>{plate.broken.length}</td><td><button className="mb-link" type="button" onClick={() => selectPlate(plate)}>查看成分</button></td>
      </tr>)}</Table> : null}
      {view === "stock" ? <LadderRows rows={ladder.hot} open={open} context={context} heat quotes={quotes} /> : null}
      {view === "broken" ? <LadderRows rows={ladder.broken} open={open} context={context} quotes={quotes} /> : null}
    </section>
  </>;
}

function LadderRows({ rows, open, context, heat, quotes }: { rows: LadderRow[]; open: OpenStock; context: string; heat?: boolean; quotes?: Map<string, Quote> }) {
  return rows.length ? <Table headers={["标的", "板型", "价格 / 涨跌幅", "首次封板", "概念", heat ? "热度" : "收盘封单"]}>
    {rows.map((row) => { const quote = quotes?.get(row.instrument.symbol); return <tr key={row.instrument.symbol}>
      <td><Stock instrument={row.instrument} context={context} open={open} /></td><td>{row.boardType || "—"}</td><td>{fmt(quote?.price)} / {fmt(quote?.changePercent, "%")}</td>
      <td>{row.time || "—"}</td><td>{row.concepts.join(" · ") || "—"}</td><td>{heat ? fmt(row.heat) : fmt(row.seal, " 亿")}</td>
    </tr>; })}
  </Table> : <Feedback hasData={false} empty="暂无成分股" />;
}

const seatLines = (text: string) => text.split("\n").map((line) => line.trim()).filter(Boolean);

function directoryDraft(directory: Directory) {
  return {
    directory,
    people: directory.hot_money_list.map((person) => ({
      id: crypto.randomUUID(),
      person,
      seats: person.seats.map((seat) => `${seat.primary ? "* " : ""}${seat.branch}`).join("\n"),
    })),
    retail: directory.special_seats.retail_cluster.seats.join("\n"),
    quant: directory.special_seats.quant_seats.seats.map((seat) => `${seat.branch} | ${seat.type}`).join("\n"),
  };
}

function serializeDirectory(draft: ReturnType<typeof directoryDraft>, remoteUrl: string): Directory {
  const special = draft.directory.special_seats;
  return {
    ...draft.directory,
    remoteUrl,
    hot_money_list: draft.people.map(({ person, seats }) => ({
      ...person,
      seats: seatLines(seats).map((line) => ({ branch: line.replace(/^\*\s*/, ""), primary: line.startsWith("*") })),
    })),
    special_seats: {
      ...special,
      retail_cluster: { ...special.retail_cluster, seats: seatLines(draft.retail) },
      quant_seats: {
        ...special.quant_seats,
        seats: seatLines(draft.quant).map((line) => line.split("|", 2).map((field) => field.trim()))
          .filter(([branch]) => !!branch).map(([branch, type]) => ({ branch, type: type ?? "量化" })),
      },
    },
  };
}

function DirectoryDrawer({ value, close, save }: { value?: Directory; close: () => void; save: (value: Directory) => void }) {
  const [draft, setDraft] = useState(() => value ? directoryDraft(value) : undefined);
  const [query, setQuery] = useState("");
  const [url, setUrl] = useState(value?.remoteUrl ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const action = (action: "read" | "pull" | "default" | "save") => {
    setBusy(true); setError(""); setNotice("");
    void invoke<Directory>("research_seat_directory", { action, value: action === "save" && draft ? serializeDirectory(draft, url) : null, url: action === "pull" ? url : null }).then((data) => {
      if (action === "save") save(data);
      else { setDraft(directoryDraft(data)); setUrl(data.remoteUrl ?? ""); if (action !== "read") setNotice("已载入，保存后生效"); }
    }).catch((error: unknown) => setError(String(error))).finally(() => setBusy(false));
  };
  return <Drawer title="游资名录维护" subtitle="核心席位用 * 标记" close={close}>
    <div className="research-inline"><TextInput value={query} set={setQuery} label="游资筛选" placeholder="花名、真名或席位" /><TextInput value={url} set={setUrl} label="远程 HTTPS 名录 URL" placeholder="远程 HTTPS 名录 URL" />
      <button type="button" className="mb-action" disabled={busy || !url} onClick={() => action("pull")}>拉取</button></div>
    <Feedback hasData={!!draft} busy={busy} error={error} empty="没有读取到席位名录"><button type="button" className="mb-action" onClick={() => action("read")}>读取名录</button></Feedback>
    {notice ? <div className="research-info" role="status">{notice}</div> : null}
    {draft ? <>
      {draft.people.filter(({ person, seats }) => `${person.name} ${person.real_name} ${seats}`.includes(query)).map((entry) => <details className="research-height" key={entry.id}>
        <summary>{entry.person.name || "新游资"} <small>{entry.person.tier} · {seatLines(entry.seats).length} 个席位</small></summary>
        <div className="research-inline">{([["name", "花名"], ["real_name", "真名"], ["tier", "梯队"], ["risk_level", "风险"], ["style", "风格"]] as const).map(([key, label]) => <label key={key}>{label} <TextInput label={label} value={entry.person[key] ?? ""} set={(text) => setDraft({ ...draft, people: draft.people.map((row) => row.id === entry.id ? { ...row, person: { ...row.person, [key]: text } } : row) })} /></label>)}</div>
        <label className="research-field">席位（每行一个）<textarea className="mb-input" rows={Math.max(3, entry.person.seats.length)} value={entry.seats} onChange={(event) => {
          const seats = event.currentTarget.value;
          setDraft({ ...draft, people: draft.people.map((row) => row.id === entry.id ? { ...row, seats } : row) });
        }} /></label>
        <button type="button" className="mb-action" onClick={() => setDraft({ ...draft, people: draft.people.filter((row) => row.id !== entry.id) })}>移除此条</button>
      </details>)}
      <button type="button" className="mb-action" onClick={() => {
        const person = { name: "", real_name: "", tier: "", risk_level: "", style: "", seats: [] };
        setQuery("");
        setDraft({ ...draft, people: [...draft.people, { id: crypto.randomUUID(), person, seats: "" }] });
      }}>新增游资</button>
      <label className="research-field">散户集中营（每行一个席位）<textarea className="mb-input" rows={4} value={draft.retail}
        onChange={(event) => setDraft({ ...draft, retail: event.currentTarget.value })} /></label>
      <label className="research-field">量化席位（每行使用「营业部 | 类型」）<textarea className="mb-input" rows={4} value={draft.quant}
        onChange={(event) => setDraft({ ...draft, quant: event.currentTarget.value })} /></label>
    </> : null}
    <div className="research-inline"><button type="button" className="mb-action" disabled={busy} onClick={() => action("default")}>恢复内置默认</button>
      <button type="button" className="mb-action primary" disabled={busy || !draft} onClick={() => action("save")}>保存即时生效</button></div>
  </Drawer>;
}
