import { invoke } from "@tauri-apps/api/core";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import type { Instrument } from "./types.ts";

export type Feed<T> = { data: T; fetchedAt: number };
export type OpenStock = (market: string, code: string, context: string, timeshare?: boolean) => void;
export type ResearchTab = "news" | "policy" | "documents" | "boards" | "unusual";
export type EventRow = {
  date: string; time: string; market: string; code: string; name: string; typeName: string;
  typeCode: number; value: string; direction: number; volume: number | null; price: number | null;
  changePercent: number | null; amount: number | null; industry: string; concepts: string[];
};
export type TdxStatus = {
  enabled: boolean; trading: boolean; date: string;
  markets: { next: number; ready: boolean; error: string | null }[];
};
export type Article = {
  id: string; title: string; text: string; url: string; publishedAt: number;
  urgent: boolean; tags: string[]; stocks: Instrument[]; sentiment: number;
};

type Remote<T> = { data?: T; error?: string; busy: boolean; loadedAt?: number };
const pending = { busy: true };

export function useResearch<T>(key: string, load: () => Promise<T>, enabled = true, staleTime = 0) {
  const [cache, setCache] = useState<Record<string, Remote<T>>>({});
  const [attempt, setAttempt] = useState(0);
  const lastAttempt = useRef(0);
  const fetch = useEffectEvent(load);
  const fresh = useEffectEvent(() => Date.now() - (cache[key]?.loadedAt ?? 0) < staleTime);
  useEffect(() => {
    if (!enabled) return;
    if (lastAttempt.current === attempt && fresh()) return;
    lastAttempt.current = attempt;
    let active = true;
    setCache((previous) => ({ ...previous, [key]: { data: previous[key]?.data, busy: true } }));
    fetch().then((data) => {
      if (active) setCache((previous) => ({ ...previous, [key]: { data, busy: false, loadedAt: Date.now() } }));
    }).catch((error: unknown) => {
      if (active) setCache((previous) => ({
        ...previous, [key]: { data: previous[key]?.data, busy: false, error: String(error) },
      }));
    });
    return () => { active = false; };
  }, [key, attempt, enabled, staleTime]);
  return { ...(cache[key] ?? pending) as Remote<T>, reload: () => setAttempt((value) => value + 1) };
}

const dateFormat = new Intl.DateTimeFormat("sv-SE", { timeZone: "Asia/Shanghai", dateStyle: "short" });
export const marketDate = (timestamp = Date.now()) => dateFormat.format(timestamp);

const clock = new Intl.DateTimeFormat("en-GB", {
  timeZone: "Asia/Shanghai", hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23",
});
export const marketTime = (seconds: number) => clock.format(seconds * 1000);

export function openUrl(url: string) {
  return invoke<void>("research_open_url", { url });
}

const decimal = new Intl.NumberFormat("zh-CN", { maximumFractionDigits: 2 });
export function fmt(value?: number | null, unit = "") {
  return value == null ? "—" : `${decimal.format(value)}${unit}`;
}

export function yuan(value?: number | null) {
  if (value == null) return "—";
  if (Math.abs(value) >= 1e8) return fmt(value / 1e8, " 亿");
  if (Math.abs(value) >= 1e4) return fmt(value / 1e4, " 万");
  return fmt(value, " 元");
}

export function tone(value?: number | null) {
  return (value ?? 0) > 0 ? "bull" : (value ?? 0) < 0 ? "bear" : "neutral";
}

export function eventKey(row: EventRow) {
  return `${row.date}:${row.time}:${row.market}:${row.code}:${row.typeName}:${row.value}`;
}
