import { useEffect, useMemo, useRef, useState } from "react";
import { directionClass, formatSignedPercent } from "../kline.ts";
import {
  WATCHLIST_FILTERS,
  instrumentKey,
  matchesWatchlistFilter,
  type QuotesStore,
  type WatchlistFilter,
} from "../quotes.ts";
import type { Instrument } from "../types.ts";
import type { Asset, Label, LabelKind, WatchDialog } from "../watchAssets.ts";
import "./WatchlistFilterPanel.css";

type WatchlistFilterPanelProps = {
  workspaceReady: boolean;
  watchlist: Instrument[];
  filteredWatchlist: Instrument[];
  watchLabels: Label[];
  assetsByKey: ReadonlyMap<string, Asset>;
  quotesStore: QuotesStore;
  watchlistFilter: WatchlistFilter;
  watchGroup: number | null;
  watchConcept: number | null;
  watchAssetError: string | null;
  onSelectMarket: (filter: WatchlistFilter) => void;
  onSelectGroup: (id: number | null) => void;
  onSelectConcept: (id: number | null) => void;
  onResetFilters: () => void;
  onOpenDialog: (dialog: WatchDialog) => void;
  onRetryAssets: () => void;
};

type LabelStat = {
  label: Label;
  count: number;
  up: number;
  down: number;
};

function FolderIcon() {
  return (
    <svg className="wf-icon" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path
        d="M2.25 4.25A1.25 1.25 0 0 1 3.5 3h2.62c.38 0 .74.17.98.47l.72.88c.19.23.47.37.77.37h3.91a1.25 1.25 0 0 1 1.25 1.25v5.78A1.25 1.25 0 0 1 12.5 13h-9a1.25 1.25 0 0 1-1.25-1.25V4.25Z"
        stroke="currentColor"
        strokeWidth="1.35"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function TagIcon() {
  return (
    <svg className="wf-icon" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path
        d="M2.5 8.17V3.75A1.25 1.25 0 0 1 3.75 2.5h4.42c.33 0 .65.13.88.37l4.08 4.08a1.25 1.25 0 0 1 0 1.77l-4.41 4.41a1.25 1.25 0 0 1-1.77 0L2.87 9.05a1.25 1.25 0 0 1-.37-.88Z"
        stroke="currentColor"
        strokeWidth="1.35"
        strokeLinejoin="round"
      />
      <circle cx="5.75" cy="5.75" r="0.95" fill="currentColor" />
    </svg>
  );
}

function GridIcon() {
  return (
    <svg className="wf-icon" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <rect x="2.25" y="2.25" width="4.75" height="4.75" rx="1.1" stroke="currentColor" strokeWidth="1.35" />
      <rect x="9" y="2.25" width="4.75" height="4.75" rx="1.1" stroke="currentColor" strokeWidth="1.35" />
      <rect x="2.25" y="9" width="4.75" height="4.75" rx="1.1" stroke="currentColor" strokeWidth="1.35" />
      <rect x="9" y="9" width="4.75" height="4.75" rx="1.1" stroke="currentColor" strokeWidth="1.35" />
    </svg>
  );
}

function ChevronIcon({ open }: { open: boolean }) {
  return (
    <svg
      className={`wf-chevron ${open ? "open" : ""}`}
      viewBox="0 0 12 12"
      fill="none"
      aria-hidden="true"
    >
      <path
        d="M3.25 4.75 6 7.5l2.75-2.75"
        stroke="currentColor"
        strokeWidth="1.4"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function SlidersIcon() {
  return (
    <svg className="wf-icon" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path
        d="M2.5 4.5h7m3 0h1m-11 7h2m3 0h6"
        stroke="currentColor"
        strokeWidth="1.35"
        strokeLinecap="round"
      />
      <circle cx="11" cy="4.5" r="1.5" stroke="currentColor" strokeWidth="1.35" />
      <circle cx="6" cy="11.5" r="1.5" stroke="currentColor" strokeWidth="1.35" />
    </svg>
  );
}

function CheckIcon() {
  return (
    <svg className="wf-check" viewBox="0 0 14 14" fill="none" aria-hidden="true">
      <path
        d="M3 7.2 5.8 10 11 4.2"
        stroke="currentColor"
        strokeWidth="1.6"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

export function WatchlistFilterPanel({
  workspaceReady,
  watchlist,
  filteredWatchlist,
  watchLabels,
  assetsByKey,
  quotesStore,
  watchlistFilter,
  watchGroup,
  watchConcept,
  watchAssetError,
  onSelectMarket,
  onSelectGroup,
  onSelectConcept,
  onResetFilters,
  onOpenDialog,
  onRetryAssets,
}: WatchlistFilterPanelProps) {
  const [openMenu, setOpenMenu] = useState<LabelKind | null>(null);
  const controlsRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!openMenu) return;
    const handlePointerDown = (event: MouseEvent) => {
      if (controlsRef.current && !controlsRef.current.contains(event.target as Node)) {
        setOpenMenu(null);
      }
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setOpenMenu(null);
      }
    };
    document.addEventListener("mousedown", handlePointerDown);
    window.addEventListener("keydown", handleKeyDown);
    return () => {
      document.removeEventListener("mousedown", handlePointerDown);
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [openMenu]);

  const groups = useMemo(
    () => watchLabels.filter((label) => label.kind === "group"),
    [watchLabels],
  );
  const concepts = useMemo(
    () => watchLabels.filter((label) => label.kind === "concept"),
    [watchLabels],
  );

  const selectedGroup = useMemo(
    () => (watchGroup === null ? null : groups.find((g) => g.id === watchGroup) ?? null),
    [groups, watchGroup],
  );
  const selectedConcept = useMemo(
    () => (watchConcept === null ? null : concepts.find((c) => c.id === watchConcept) ?? null),
    [concepts, watchConcept],
  );

  // Per-market counts respecting current group & concept filters (excluding market itself).
  const marketCounts = useMemo(() => {
    const counts = new Map<WatchlistFilter, number>();
    for (const f of WATCHLIST_FILTERS) counts.set(f.value, 0);
    for (const stock of watchlist) {
      const labels = assetsByKey.get(instrumentKey(stock))?.labels;
      if (watchGroup !== null && !labels?.includes(watchGroup)) continue;
      if (watchConcept !== null && !labels?.includes(watchConcept)) continue;
      for (const f of WATCHLIST_FILTERS) {
        if (matchesWatchlistFilter(stock, f.value)) {
          counts.set(f.value, (counts.get(f.value) ?? 0) + 1);
        }
      }
    }
    return counts;
  }, [watchlist, assetsByKey, watchGroup, watchConcept]);

  // Per-label visual stats (count + up/down breakdown) for the open popover.
  const labelStats = useMemo(() => {
    const map = new Map<number, { count: number; up: number; down: number }>();
    for (const stock of watchlist) {
      const key = instrumentKey(stock);
      const labels = assetsByKey.get(key)?.labels;
      if (!labels?.length) continue;
      const pct = quotesStore.byKey[key]?.quote?.changePercent ?? null;
      for (const labelId of labels) {
        const entry = map.get(labelId) ?? { count: 0, up: 0, down: 0 };
        entry.count++;
        if (pct !== null && pct > 0) entry.up++;
        else if (pct !== null && pct < 0) entry.down++;
        map.set(labelId, entry);
      }
    }
    const build = (list: Label[]): LabelStat[] =>
      list.map((label) => {
        const stat = map.get(label.id);
        return {
          label,
          count: stat?.count ?? 0,
          up: stat?.up ?? 0,
          down: stat?.down ?? 0,
        };
      });
    return {
      group: build(groups),
      concept: build(concepts),
    };
  }, [watchlist, assetsByKey, quotesStore, groups, concepts]);

  // Live rise/flat/fall breadth stats for currently visible filteredWatchlist.
  const breadth = useMemo(() => {
    let up = 0;
    let down = 0;
    let flat = 0;
    let unquoted = 0;
    let sumPct = 0;
    let quoted = 0;
    for (const stock of filteredWatchlist) {
      const quote = quotesStore.byKey[instrumentKey(stock)]?.quote;
      const pct = quote?.changePercent;
      if (pct === undefined || pct === null || !Number.isFinite(pct)) {
        unquoted++;
        continue;
      }
      quoted++;
      sumPct += pct;
      if (pct > 0) up++;
      else if (pct < 0) down++;
      else flat++;
    }
    const total = filteredWatchlist.length;
    const avgChange = quoted > 0 ? sumPct / quoted : null;
    const neutral = flat + unquoted;
    return { total, up, down, flat, unquoted, neutral, quoted, avgChange };
  }, [filteredWatchlist, quotesStore]);

  const hasActiveFilter =
    watchlistFilter !== "ALL" || watchGroup !== null || watchConcept !== null;

  if (!workspaceReady && watchlist.length === 0) {
    return null;
  }

  const activePopoverItems = openMenu ? labelStats[openMenu] : [];
  const activePopoverSelection = openMenu === "group" ? watchGroup : watchConcept;
  const maxLabelCount = Math.max(1, watchlist.length);

  const breadthTooltip =
    breadth.total === 0
      ? "当前筛选条件下无匹配标的"
      : breadth.quoted === 0
        ? `当前共 ${breadth.total} 只标的，等待实时行情刷新`
        : `当前 ${breadth.total} 只：上涨 ${breadth.up} · 平盘 ${breadth.flat} · 下跌 ${breadth.down}${
            breadth.avgChange !== null
              ? ` · 均涨跌 ${formatSignedPercent(breadth.avgChange, 2)}`
              : ""
          }`;

  return (
    <div className="wf-panel">
      {watchlist.length > 0 ? (
        <div
          className="wf-market-track"
          role="tablist"
          aria-label="自选市场筛选"
        >
          {WATCHLIST_FILTERS.map((filter) => {
            const count = marketCounts.get(filter.value) ?? 0;
            const active = watchlistFilter === filter.value;
            const empty = filter.value !== "ALL" && count === 0;
            return (
              <button
                key={filter.value}
                type="button"
                role="tab"
                aria-selected={active}
                className={`wf-market-tab ${active ? "active" : ""} ${empty ? "is-empty" : ""}`}
                title={`${filter.label} · ${count} 只`}
                onClick={() => onSelectMarket(filter.value)}
              >
                {filter.label}
              </button>
            );
          })}
        </div>
      ) : null}

      {workspaceReady ? (
        <div className="wf-controls-row" ref={controlsRef}>
          {/* Group selector pill */}
          <div
            className={`wf-pill group ${selectedGroup ? "active" : ""} ${openMenu === "group" ? "open" : ""}`}
          >
            <button
              type="button"
              className="wf-pill-trigger"
              aria-expanded={openMenu === "group"}
              aria-haspopup="listbox"
              title={selectedGroup ? `当前分组：${selectedGroup.name}` : "按分组筛选或管理分组"}
              onClick={() => setOpenMenu((cur) => (cur === "group" ? null : "group"))}
            >
              <FolderIcon />
              <span className="wf-pill-label">
                {selectedGroup ? selectedGroup.name : "分组"}
              </span>
              {!selectedGroup && groups.length > 0 ? (
                <span className="wf-pill-count num">{groups.length}</span>
              ) : null}
              {!selectedGroup ? <ChevronIcon open={openMenu === "group"} /> : null}
            </button>
            {selectedGroup ? (
              <button
                type="button"
                className="wf-pill-clear"
                aria-label="清除分组筛选"
                title="清除分组筛选"
                onClick={() => {
                  onSelectGroup(null);
                  setOpenMenu(null);
                }}
              >
                ×
              </button>
            ) : null}
          </div>

          {/* Concept selector pill */}
          <div
            className={`wf-pill concept ${selectedConcept ? "active" : ""} ${openMenu === "concept" ? "open" : ""}`}
          >
            <button
              type="button"
              className="wf-pill-trigger"
              aria-expanded={openMenu === "concept"}
              aria-haspopup="listbox"
              title={selectedConcept ? `当前概念：${selectedConcept.name}` : "按概念筛选或管理概念"}
              onClick={() => setOpenMenu((cur) => (cur === "concept" ? null : "concept"))}
            >
              <TagIcon />
              <span className="wf-pill-label">
                {selectedConcept ? selectedConcept.name : "概念"}
              </span>
              {!selectedConcept && concepts.length > 0 ? (
                <span className="wf-pill-count num">{concepts.length}</span>
              ) : null}
              {!selectedConcept ? <ChevronIcon open={openMenu === "concept"} /> : null}
            </button>
            {selectedConcept ? (
              <button
                type="button"
                className="wf-pill-clear"
                aria-label="清除概念筛选"
                title="清除概念筛选"
                onClick={() => {
                  onSelectConcept(null);
                  setOpenMenu(null);
                }}
              >
                ×
              </button>
            ) : null}
          </div>

          {/* Overview drawer trigger */}
          <button
            type="button"
            className="wf-overview-btn"
            disabled={!watchlist.length}
            title="打开自选持仓与分组概念全览"
            onClick={() => {
              setOpenMenu(null);
              onOpenDialog({ type: "overview" });
            }}
          >
            <GridIcon />
            <span>全览</span>
          </button>

          {/* Visual Popover Menu for Group / Concept */}
          {openMenu ? (
            <div
              className={`wf-popover ${openMenu}`}
              role="listbox"
              aria-label={openMenu === "group" ? "自选分组筛选" : "概念标签筛选"}
            >
              <div className="wf-popover-head">
                <span>{openMenu === "group" ? "自选分组" : "概念标签"}</span>
                <span className="num">{activePopoverItems.length} 项</span>
              </div>
              <div className="wf-popover-list">
                <button
                  type="button"
                  role="option"
                  aria-selected={activePopoverSelection === null}
                  className={`wf-popover-item ${activePopoverSelection === null ? "selected" : ""}`}
                  onClick={() => {
                    if (openMenu === "group") onSelectGroup(null);
                    else onSelectConcept(null);
                    setOpenMenu(null);
                  }}
                >
                  <span className="wf-item-main">
                    <span className="wf-item-dot all" />
                    <span className="wf-item-name">
                      {openMenu === "group" ? "全部分组" : "全部概念"}
                    </span>
                  </span>
                  <span className="wf-item-meta num">
                    <span>{watchlist.length}</span>
                    {activePopoverSelection === null ? <CheckIcon /> : null}
                  </span>
                </button>

                {activePopoverItems.length > 0 ? (
                  activePopoverItems.map(({ label, count, up, down }) => {
                    const selected = activePopoverSelection === label.id;
                    const sharePct = Math.round((count / maxLabelCount) * 100);
                    return (
                      <button
                        key={label.id}
                        type="button"
                        role="option"
                        aria-selected={selected}
                        className={`wf-popover-item ${selected ? "selected" : ""}`}
                        onClick={() => {
                          if (openMenu === "group") onSelectGroup(label.id);
                          else onSelectConcept(label.id);
                          setOpenMenu(null);
                        }}
                      >
                        <span
                          className={`wf-item-meter ${openMenu}`}
                          style={{ width: `${sharePct}%` }}
                          aria-hidden="true"
                        />
                        <span className="wf-item-main">
                          <span className={`wf-item-dot ${openMenu}`} />
                          <span className="wf-item-name" title={label.name}>
                            {label.name}
                          </span>
                        </span>
                        <span className="wf-item-meta num">
                          {up > 0 || down > 0 ? (
                            <span className="wf-item-pulse">
                              {up > 0 ? <em className="up">{up}↑</em> : null}
                              {down > 0 ? <em className="down">{down}↓</em> : null}
                            </span>
                          ) : null}
                          <span className="wf-item-count">{count}</span>
                          {selected ? <CheckIcon /> : null}
                        </span>
                      </button>
                    );
                  })
                ) : (
                  <div className="wf-popover-empty">
                    暂无自定义{openMenu === "group" ? "分组" : "概念"}
                  </div>
                )}
              </div>
              <div className="wf-popover-foot">
                <button
                  type="button"
                  className="wf-manage-btn"
                  onClick={() => {
                    const kind = openMenu;
                    setOpenMenu(null);
                    onOpenDialog({ type: "management", kind });
                  }}
                >
                  <SlidersIcon />
                  <span>
                    {activePopoverItems.length > 0
                      ? `管理${openMenu === "group" ? "分组" : "概念"}`
                      : `新建 / 管理${openMenu === "group" ? "分组" : "概念"}`}
                  </span>
                </button>
              </div>
            </div>
          ) : null}
        </div>
      ) : null}

      {watchlist.length > 0 ? (
        <div className="wf-breadth" title={breadthTooltip}>
          <div className="wf-breadth-meta">
            <div className="wf-breadth-stats num">
              {breadth.total === 0 ? (
                <span className="wf-stat muted">无匹配标的</span>
              ) : breadth.quoted === 0 ? (
                <span className="wf-stat muted">共 {breadth.total} 只 · 等待行情</span>
              ) : (
                <>
                  <span className="wf-stat up">
                    <i />涨 {breadth.up}
                  </span>
                  {breadth.flat > 0 ? (
                    <span className="wf-stat flat">
                      <i />平 {breadth.flat}
                    </span>
                  ) : null}
                  <span className="wf-stat down">
                    <i />跌 {breadth.down}
                  </span>
                </>
              )}
            </div>
            <div className="wf-breadth-right num">
              {hasActiveFilter ? (
                <>
                  <span className="wf-filter-ratio">
                    {filteredWatchlist.length}/{watchlist.length}
                  </span>
                  <button
                    type="button"
                    className="wf-reset-btn"
                    onClick={onResetFilters}
                  >
                    重置
                  </button>
                </>
              ) : breadth.avgChange !== null ? (
                <span
                  className={`wf-avg ${directionClass(breadth.avgChange)}`}
                  title="当前自选平均涨跌幅"
                >
                  均 {formatSignedPercent(breadth.avgChange, 2)}
                </span>
              ) : null}
            </div>
          </div>

          <div className="wf-breadth-bar" aria-hidden="true">
            {breadth.total > 0 && breadth.quoted > 0 ? (
              <>
                {breadth.up > 0 ? (
                  <span
                    className="wf-seg up"
                    style={{ width: `${(breadth.up / breadth.total) * 100}%` }}
                  />
                ) : null}
                {breadth.neutral > 0 ? (
                  <span
                    className="wf-seg flat"
                    style={{ width: `${(breadth.neutral / breadth.total) * 100}%` }}
                  />
                ) : null}
                {breadth.down > 0 ? (
                  <span
                    className="wf-seg down"
                    style={{ width: `${(breadth.down / breadth.total) * 100}%` }}
                  />
                ) : null}
              </>
            ) : (
              <span className="wf-seg empty" />
            )}
          </div>
        </div>
      ) : null}

      {watchAssetError ? (
        <div className="wf-error" role="alert">
          <span>{watchAssetError}</span>
          <button type="button" onClick={onRetryAssets}>
            重试
          </button>
        </div>
      ) : null}
    </div>
  );
}
