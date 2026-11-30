import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { marketDate, marketTime, tone, useResearch, type Article, type Feed, type OpenStock } from "../../research.ts";
import type { Instrument } from "../../types.ts";
import { ArticleDrawer, Drawer, External, Feedback, Provenance, Refresh, Segments, Stock, Table, TextInput } from "./shared.tsx";

const sources = [["all", "双栏全景"], ["cls", "财联社"], ["sina", "新浪财经"], ["bloomberg", "彭博 RSS"]] as const;
const sourceNames = { cls: "财联社电报", sina: "新浪财经", bloomberg: "Bloomberg Markets RSS" };
type NewsSource = keyof typeof sourceNames;
type News = Article & { source: NewsSource; origins: { source: NewsSource; url: string }[] };
const canonical = (text: string) => text.normalize("NFKC").toLowerCase().replace(/[\p{P}\p{Z}\s]/gu, "");

function mergeNews(feeds: readonly (readonly [NewsSource, Article[]])[]) {
  const sorted: News[] = feeds.flatMap(([source, rows]) => rows.map((row) => ({ ...row, source, origins: [{ source, url: row.url }] })))
    .sort((a, b) => b.publishedAt - a.publishedAt);
  const seen = new Map<string, News>();
  const rows: News[] = [];
  for (const row of sorted) {
    const date = marketDate(row.publishedAt * 1000);
    const keys = [row.url, row.title, row.text].map(canonical).filter(Boolean).map((key) => `${date}:${key}`);
    const existing = keys.map((key) => seen.get(key)).find(Boolean);
    if (existing) {
      existing.urgent ||= row.urgent;
      existing.tags = [...new Set([...existing.tags, ...row.tags])];
      existing.stocks = [...new Map([...existing.stocks, ...row.stocks].map((stock) => [`${stock.market}:${stock.symbol}`, stock])).values()];
      if (!existing.origins.some((origin) => origin.source === row.source && origin.url === row.url)) existing.origins.push(...row.origins);
      for (const key of keys) seen.set(key, existing);
    } else {
      rows.push(row);
      for (const key of keys) seen.set(key, row);
    }
  }
  return { rows, merged: sorted.length - rows.length };
}

export function NewsPanel({ open }: { open: OpenStock }) {
  const [source, setSource] = useState<typeof sources[number][0]>("all");
  const [urgent, setUrgent] = useState(false);
  const [keyword, setKeyword] = useState("");
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set());
  const cls = useResearch("cls", () => invoke<Feed<Article[]>>("research_news", { source: "cls" }), source === "all" || source === "cls");
  const sina = useResearch("sina", () => invoke<Feed<Article[]>>("research_news", { source: "sina" }), source === "all" || source === "sina");
  const bloomberg = useResearch("bloomberg", () => invoke<Feed<Article[]>>("research_news", { source: "bloomberg" }), source === "all" || source === "bloomberg");
  const domestic = [["cls", cls], ["sina", sina]] as const;
  const selected = domestic.filter(([id]) => source === "all" || source === id);
  const { rows, merged } = mergeNews(selected.map(([id, feed]) => [id, feed.data?.data ?? []]));
  const query = keyword.trim().toLowerCase();
  const matches = (row: Article) => `${row.title} ${row.text} ${row.tags.join(" ")} ${row.stocks.map((stock) => `${stock.symbol} ${stock.name}`).join(" ")}`.toLowerCase().includes(query);
  const domesticRows = rows.filter((row) => (!urgent || row.urgent) && matches(row));
  const international = (bloomberg.data?.data ?? []).filter(matches);
  const toggle = (key: string) => setExpanded((before) => {
    const next = new Set(before);
    if (next.has(key)) next.delete(key); else next.add(key);
    return next;
  });
  return <section className="research-view" aria-label="快讯与彭博">
    <div className="mb-toolbar research-toolbar">
      <Segments options={sources} value={source} set={setSource} label="快讯来源" />
      {source !== "bloomberg" ? <label className="research-check"><input type="checkbox" checked={urgent} onChange={(event) => setUrgent(event.currentTarget.checked)} />仅看标红加急</label> : null}
      <TextInput value={keyword} set={setKeyword} label="过滤快讯" placeholder="过滤标题、正文、股票" />
      {selected.length ? <span className="research-tag">已合并去重 {merged} 条</span> : null}
      <Refresh busy={selected.some(([, feed]) => feed.busy) || (source !== "bloomberg" ? source === "all" && bloomberg.busy : bloomberg.busy)} run={() => {
        for (const [, feed] of selected) feed.reload();
        if (source === "all" || source === "bloomberg") bloomberg.reload();
      }} />
    </div>
    <div className={`research-body research-news ${source === "all" ? "dual" : ""}`}>
      {selected.length ? <section className="mb-card">
        <header className="mb-card-head"><h2>国内 7×24 快讯</h2><div className="research-inline">
          {selected.map(([id, feed]) => <Provenance key={id} fetchedAt={feed.data?.fetchedAt} warning={!!feed.error} live={!!feed.data}>{sourceNames[id]}</Provenance>)}
        </div></header>
        {selected.map(([id, feed]) => feed.error ? <Feedback key={id} hasData={true} error={`${sourceNames[id]} · ${feed.error}`} retry={feed.reload} /> : null)}
        <Feedback busy={selected.some(([, feed]) => feed.busy)} hasData={!!domesticRows.length || selected.every(([, feed]) => !!feed.error)} empty="没有符合筛选的国内快讯" />
        <div className="research-timeline">{domesticRows.map((row, index) => {
          const date = marketDate(row.publishedAt * 1000);
          const newDay = index === 0 || marketDate(domesticRows[index - 1].publishedAt * 1000) !== date;
          const key = `${row.source}:${row.id}`;
          return <div key={key}>{newDay ? <div className="research-date-divider">{date} CST</div> : null}<article className={`research-news-row ${row.urgent ? "urgent" : ""}`}>
            <time className="mono">{marketTime(row.publishedAt)}</time>
            <div>
              {row.title ? <button onClick={() => toggle(key)} type="button" className="research-headline" aria-expanded={expanded.has(key)}>{row.title}</button> : null}
              <p className={row.title && !expanded.has(key) ? "research-summary compact" : "research-summary"}>{row.text}</p>
              <div className="research-inline">
                {row.urgent ? <span className="research-tag bull">加急</span> : null}
                {row.origins.map((origin) => origin.url ? <External key={`${origin.source}:${origin.url}`} url={origin.url}>{sourceNames[origin.source]} · 原文 ↗</External> : <span key={origin.source} className="research-tag">{sourceNames[origin.source]}</span>)}
                {row.tags.map((tag) => <span key={tag} className="research-tag">{tag}</span>)}
                <span className={`research-tag ${tone(row.sentiment)}`}>{row.sentiment > 0 ? "看涨" : row.sentiment < 0 ? "看跌" : "中性"}</span>
                {row.stocks.map((stock) => <Stock key={`${stock.market}:${stock.symbol}`} instrument={stock} context="快讯 · 彭博" open={open} />)}
              </div>
            </div>
          </article></div>;
        })}</div>
      </section> : null}
      {source === "all" || source === "bloomberg" ? <section className="mb-card">
        <header className="mb-card-head"><div><h2>Bloomberg Markets RSS</h2><small>北京时间 · 原文可能需要订阅</small></div><Refresh busy={bloomberg.busy} run={bloomberg.reload} /></header>
        {bloomberg.data ? <div className="research-card-pad"><Provenance fetchedAt={bloomberg.data.fetchedAt} warning={!!bloomberg.error}>上次更新</Provenance></div> : null}
        <Feedback busy={bloomberg.busy} error={bloomberg.error ? `彭博刷新失败，请检查网络或海外 HTTP 代理配置。${bloomberg.error}` : undefined} retry={bloomberg.reload} hasData={!!international.length} empty="没有符合筛选的彭博快讯" />
        {international.map((row) => <article className="research-rss-row" key={row.id}>
          <time className="research-tag mono">{marketDate(row.publishedAt * 1000)} {marketTime(row.publishedAt).slice(0, 5)} CST</time>
          <h3><External url={row.url}>{row.title} ↗</External></h3><p className="research-summary">{row.text}</p>
        </article>)}
      </section> : null}
    </div>
  </section>;
}

type Department = { name: string; url: string };
type Directory = { departments: Department[]; defaultFocus: string[]; focus: string[] };
type Policy = { department: string; published: string; title: string; url: string };
type Policies = { rows: Policy[]; warnings: string[]; counts: Record<string, number> };

export function PolicyPanel() {
  const [department, setDepartment] = useState("");
  const [draft, setDraft] = useState("");
  const [keyword, setKeyword] = useState("");
  const [article, setArticle] = useState<Policy | null>(null);
  const [directoryOverride, setDirectoryOverride] = useState<Directory>();
  const [focusDraft, setFocusDraft] = useState<string[] | null>(null);
  const [focusSearch, setFocusSearch] = useState("");
  const [directorySearch, setDirectorySearch] = useState("");
  const [preferenceError, setPreferenceError] = useState("");
  const [saving, setSaving] = useState(false);
  const directoryRemote = useResearch("policy-directory", () => invoke<Directory>("research_policy_directory", { focus: null }));
  const directory = directoryOverride ?? directoryRemote.data;
  const key = JSON.stringify([department, keyword]);
  const load = (refresh: boolean) => invoke<Feed<Policies>>("research_policies", { department, keyword, refresh });
  const local = useResearch(key, () => load(false));
  const remote = useResearch(key, () => load(true), true, 30 * 60 * 1000);
  const current = remote.data ?? local.data;
  const currentDepartment = directory?.departments.find((item) => item.name === department);
  const focus = directory?.focus ?? [];
  const rows = current?.data.rows ?? [];
  const restricted = current?.data.warnings.includes(department);
  const saveFocus = (next: string[]) => {
    setSaving(true);
    setPreferenceError("");
    void invoke<Directory>("research_policy_directory", { focus: next }).then((value) => {
      setDirectoryOverride(value); setFocusDraft(null);
    }).catch((error: unknown) => setPreferenceError(String(error))).finally(() => setSaving(false));
  };
  const toggleFocus = (list: string[], name: string) => list.includes(name) ? list.filter((item) => item !== name) : [...list, name];
  return <section className="research-view" aria-label="部委政策">
    <div className="research-policy research-body">
      <aside className="mb-card research-departments">
        <button className="mb-action" aria-pressed={!department} type="button" onClick={() => setDepartment("")}>全部部门（聚合）{current ? ` · ${Object.values(current.data.counts).reduce((sum, count) => sum + count, 0)}` : ""}</button>
        <h3>重点部门</h3>
        <Feedback busy={directoryRemote.busy} error={directoryRemote.error} retry={directoryRemote.reload} hasData={!!directory} />
        {focus.map((name) => <div className="research-department" key={name}>
          <button type="button" aria-pressed={name === department} onClick={() => setDepartment(name)}>{name}<small>{current?.data.counts[name] ?? ""}</small></button>
          <button type="button" className="research-remove" aria-label={`移除重点部门 ${name}`} onClick={() => saveFocus(toggleFocus(focus, name))} disabled={saving}>×</button>
        </div>)}
        <button className="mb-action" type="button" disabled={!directory} onClick={() => { setFocusSearch(""); setFocusDraft(focus); }}>自定义重点部门</button>
        <TextInput value={directorySearch} set={setDirectorySearch} label="搜索全部部门" placeholder="搜索全部部门" />
        <select className="mb-input" aria-label="选择部门" value={department} onChange={(event) => { setDepartment(event.currentTarget.value); setDirectorySearch(""); }}>
          <option value="">选择部门（{directory?.departments.length ?? "…"}）</option>{directory?.departments.filter((item) => item.name === department || item.name.includes(directorySearch.trim())).map((item) => <option key={item.name}>{item.name}</option>)}
        </select>
      </aside>
      <section className="mb-card">
        <div className="mb-card-head"><div><h2>{department || "全部部门（聚合）"}</h2><small>{current ? `${rows.length} 条` : ""}</small></div><External url={currentDepartment?.url ?? "https://www.gov.cn/home/2023-03/29/content_5748953.htm"}>官网 ↗</External></div>
        <form className="research-inline research-card-pad" onSubmit={(event) => { event.preventDefault(); if (keyword === draft.trim()) remote.reload(); else setKeyword(draft.trim()); }}>
          {department ? <button type="button" className="mb-action" disabled={saving} onClick={() => saveFocus(toggleFocus(focus, department))}>{focus.includes(department) ? "★ 已重点" : "☆ 加重点"}</button> : null}
          <TextInput label="历史政策检索" placeholder="历史政策关键词" value={draft} set={setDraft} />
          <button type="submit" className="mb-action">检索</button>
          <Provenance fetchedAt={remote.data?.fetchedAt} warning={!!remote.error || !!remote.data?.data.warnings.length}>政府部门官网</Provenance>
          <Refresh busy={remote.busy} run={remote.reload} />
        </form>
        {keyword ? <div className="research-info">历史政策检索「{keyword}」 <button className="mb-link" type="button" onClick={() => { setDraft(""); setKeyword(""); }}>退出搜索</button></div> : null}
        {preferenceError ? <div className="research-warning" role="alert">{preferenceError}</div> : null}
        {!!remote.data?.data.warnings.length ? <div className="research-warning">以下部门本次未返回可读取的列表，站点可能需要动态渲染或限制访问。{remote.data.data.warnings.join("、")}</div> : null}
        <Feedback busy={remote.busy || local.busy} error={remote.error ?? local.error} retry={remote.reload} hasData={!!rows.length}
          empty={restricted ? "官网本次未返回可读取的新闻列表" : keyword ? "已收录的历史政策中没有匹配条目" : "暂无可展示的政策条目"}>
          <External url={currentDepartment?.url ?? ""}>直接访问官网 ↗</External>
        </Feedback>
        {rows.length ? <Table headers={["日期", "部门", "标题", "操作"]}>{rows.map((row) => <tr key={row.url}>
          <td className="mono">{row.published}</td><td><button type="button" className="mb-link" onClick={() => setDepartment(row.department)}>{row.department}</button></td>
          <th scope="row">{row.title}</th><td className="research-actions"><button type="button" className="mb-link" onClick={() => setArticle(row)}>站内阅读</button><External url={row.url} /></td>
        </tr>)}</Table> : null}
      </section>
    </div>
    {focusDraft !== null ? <Drawer title="自定义重点部门" subtitle="选择要出现在快捷栏的部门" close={() => setFocusDraft(null)}>
      <div className="research-inline"><TextInput label="筛选部门" value={focusSearch} set={setFocusSearch} />
        <button className="mb-action" type="button" onClick={() => setFocusDraft(directory?.defaultFocus ?? [])}>恢复默认</button>
        <button className="mb-action primary" type="button" disabled={saving} onClick={() => saveFocus(focusDraft)}>保存</button></div>
      {preferenceError ? <p className="research-warning" role="alert">{preferenceError}</p> : null}
      <div className="research-checkbox-list">{directory?.departments.filter((item) => item.name.includes(focusSearch)).map((item) => <label className="research-check" key={item.name}>
        <input type="checkbox" checked={focusDraft.includes(item.name)} onChange={() => setFocusDraft(toggleFocus(focusDraft, item.name))} />{item.name}
      </label>)}</div>
    </Drawer> : null}
    {article ? <ArticleDrawer title={article.title} subtitle={`${article.department} · ${article.published}`} url={article.url} department={article.department} close={() => setArticle(null)} /> : null}
  </section>;
}

const kinds = [["notice", "公司公告"], ["stock", "个股研报"], ["industry", "行业研报"]] as const;
type Document = {
  id: string; title: string; date: string; stocks: Instrument[]; industry: string; category: string;
  rating: string; ratingChange: string; institutionRating: string; institution: string; analyst: string; pdf: string; article: string;
};
function risk(row: Document) {
  const text = `${row.category}${row.title}`;
  if (/质押|冻结|解冻|解禁|减持|异常|重大|风险|停牌|复牌|退市|季度报告|年度报告|破产|清算/.test(text)) return "高关注";
  if (/回购|重组|诉讼|收购|调研|仲裁|转让|募集/.test(text)) return "资本运作";
  return "常规公告";
}

export function DocumentPanel({ open }: { open: OpenStock }) {
  const [kind, setKind] = useState<typeof kinds[number][0]>("notice");
  const [inputs, setInputs] = useState({ notice: "", stock: "", industry: "" });
  const [queries, setQueries] = useState(inputs);
  const [watchOnly, setWatchOnly] = useState(false);
  const [riskFilter, setRiskFilter] = useState("");
  const [article, setArticle] = useState<Document | null>(null);
  const notice = kind === "notice";
  const industry = kind === "industry";
  const context = kinds.find(([id]) => id === kind)![1];
  const filterWatch = !industry && watchOnly;
  const query = queries[kind];
  const data = useResearch(JSON.stringify([kind, query, filterWatch]), () => invoke<Feed<Document[]>>("research_documents", { kind, query, watchOnly: filterWatch }));
  const rows = (data.data?.data ?? []).filter((row) => !notice || !riskFilter || risk(row) === riskFilter);
  return <section className="research-view" aria-label="公告与研报">
    <form className="mb-toolbar research-toolbar" onSubmit={(event) => {
      event.preventDefault(); const value = inputs[kind].trim();
      if (query === value) data.reload(); else setQueries({ ...queries, [kind]: value });
    }}>
      <Segments options={kinds} value={kind} set={setKind} label="资讯类型" />
      <TextInput label={industry ? "行业名称或代码" : "股票代码或名称"} placeholder={industry ? "行业名称或代码" : "股票代码或名称"} value={inputs[kind]} set={(value) => setInputs({ ...inputs, [kind]: value })} />
      <button type="submit" className="mb-action">检索</button>
      {!industry ? <label className="research-check"><input type="checkbox" checked={watchOnly} onChange={(event) => setWatchOnly(event.currentTarget.checked)} />仅看自选股</label> : null}
      {notice ? <select className="mb-input" aria-label="公告风险分级" value={riskFilter} onChange={(event) => setRiskFilter(event.currentTarget.value)}>
        <option value="">全部风险级别</option>{["高关注", "资本运作", "常规公告"].map((item) => <option key={item}>{item}</option>)}
      </select> : null}
      <Provenance fetchedAt={data.data?.fetchedAt} warning={!!data.error}>东方财富</Provenance><Refresh busy={data.busy} run={data.reload} />
    </form>
    <div className="research-body"><section className="mb-card">
      <header className="mb-card-head"><h2>{context}</h2><small>{data.data ? `${rows.length} 条` : ""}</small></header>
      <Feedback busy={data.busy} error={data.error} hasData={!!rows.length} retry={data.reload} empty="没有符合筛选的公告或研报" />
      {rows.length ? <Table headers={notice ? ["股票", "公告标题", "公告分类", "公告日期", "操作"] : industry ? ["行业", "研报标题", "东财评级", "评级变动", "机构评级", "机构 · 分析师", "日期", "操作"] : ["股票", "行业", "研报标题", "东财评级", "评级变动", "机构评级", "机构 · 分析师", "日期", "操作"]} sticky={!industry}>
        {rows.map((row) => <tr key={row.id}>
          {industry ? null : <td>{row.stocks.map((stock) => <Stock key={`${stock.market}:${stock.symbol}`} instrument={stock} context={context} open={open} />)}</td>}
          {!notice ? <td>{row.industry || row.stocks[0]?.industry || "—"}</td> : null}
          <th scope="row" className={notice ? risk(row) === "高关注" ? "bull" : risk(row) === "资本运作" ? "warning" : "" : ""}>{row.title}</th>
          {notice ? <td><span className={`research-tag ${risk(row) === "高关注" ? "bull" : risk(row) === "资本运作" ? "warning" : ""}`}>{risk(row)}</span> {row.category}</td> : <>
            <td>{row.rating || "—"}</td><td className={row.ratingChange === "调高" ? "bull" : row.ratingChange === "调低" ? "bear" : ""}>{row.ratingChange || "—"}</td>
            <td>{row.institutionRating || "—"}</td><td>{[row.institution, row.analyst].filter(Boolean).join(" · ") || "—"}</td>
          </>}
          <td className="mono">{row.date}</td><td className="research-actions">
            {row.article ? <button className="mb-link" type="button" onClick={() => setArticle(row)}>正文预览</button> : null}
            <External url={row.pdf}>PDF ↗</External>
            {row.stocks.length === 1 ? <button type="button" className="mb-link" onClick={() => open(row.stocks[0].market, row.stocks[0].symbol, context)}>看盘 ↗</button> : null}
          </td>
        </tr>)}
      </Table> : null}
    </section></div>
    {article ? <ArticleDrawer title={article.title} subtitle={`${article.industry} · ${article.date}`} url={article.article} close={() => setArticle(null)} /> : null}
  </section>;
}
