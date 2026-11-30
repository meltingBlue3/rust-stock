import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import type { PeriodCode } from "../types.ts";
import type { SignalEvent, SignalPool, SignalSettings, SignalSnapshot, SignalStatus } from "../chartStudies.ts";

export function useSignalMonitor(enabled: boolean, onFocus: (event: SignalEvent) => void) {
  const [settings, setSettings] = useState<SignalSettings>();
  const [pool, setPool] = useState<SignalPool[]>([]);
  const [status, setStatus] = useState<SignalStatus>();
  const [recent, setRecent] = useState<SignalEvent[]>([]);
  const [banner, setBanner] = useState<SignalEvent[]>([]);
  const [testBanner, setTestBanner] = useState(false);
  const [unread, setUnread] = useState(0);
  const [open, setOpenState] = useState(false);
  const [opened, setOpened] = useState(false);
  const [version, setVersion] = useState(0);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const mutating = useRef(false);
  const drawerOpen = useRef(false);
  const handleFocus = useEffectEvent(onFocus);

  function setOpen(value: boolean) {
    drawerOpen.current = value;
    if (value) { setOpened(true); setUnread(0); }
    setOpenState(value);
  }

  useEffect(() => {
    if (!enabled) return;
    let current = true;
    let liveStatus = false;
    const unlistenStatus = listen<SignalStatus>("signal-status", ({ payload }) => {
      if (current) { liveStatus = true; setStatus(payload); }
    });
    const addRows = (rows: SignalEvent[], alreadySaved = false) => {
      setRecent((previous) => {
        const map = new Map((alreadySaved ? rows : previous).map((event) => [event.id, event]));
        for (const event of alreadySaved ? previous : rows) map.set(event.id, event);
        return [...map.values()].sort((a, b) => b.id - a.id).slice(0, 120);
      });
      setVersion((v) => v + 1);
    };
    const unlistenEvents = listen<{ events: SignalEvent[]; banner: boolean }>("signal-events", ({ payload }) => {
      if (!current) return;
      addRows(payload.events);
      if (!drawerOpen.current) setUnread((count) => count + payload.events.length);
      if (payload.banner) setBanner((previous) => [...payload.events, ...previous].sort((a, b) => b.id - a.id).slice(0, 8));
    });
    const unlistenDelivery = listen<SignalEvent[]>("signal-delivery", ({ payload }) => { if (current) addRows(payload); });
    const unlistenFocus = listen<SignalEvent>("signal-focus", ({ payload }) => { if (current) handleFocus(payload); });
    const unlistenTest = listen("signal-test", () => { if (current) setTestBanner(true); });
    const listeners = [unlistenStatus, unlistenEvents, unlistenDelivery, unlistenFocus, unlistenTest];
    void Promise.all(listeners).then(() => invoke<SignalSnapshot>("signal_snapshot")).then((snapshot) => {
      if (current) {
        setSettings(snapshot.settings); setPool(snapshot.pool);
        addRows(snapshot.recent ?? [], true);
        if (!liveStatus) setStatus(snapshot.status);
      }
    }).catch((reason: unknown) => { if (current) setError(String(reason)); });
    return () => {
      current = false;
      for (const listener of listeners) void listener.then((unlisten) => unlisten()).catch(() => {});
    };
  }, [enabled]);

  useEffect(() => {
    if (!banner.length) return;
    const timer = window.setTimeout(() => setBanner([]), 12_000);
    return () => window.clearTimeout(timer);
  }, [banner]);
  useEffect(() => {
    if (!testBanner) return;
    const timer = window.setTimeout(() => setTestBanner(false), 6000);
    return () => window.clearTimeout(timer);
  }, [testBanner]);

  async function mutate<T>(operation: () => Promise<T>, apply: (value: T) => void) {
    if (mutating.current) return false;
    mutating.current = true;
    setBusy(true); setError("");
    try { apply(await operation()); return true; }
    catch (reason: unknown) { setError(String(reason)); return false; }
    finally { mutating.current = false; setBusy(false); }
  }
  return {
    settings, pool, status, open, opened, setOpen, unread, recent, banner, setBanner, testBanner, setTestBanner, version, error, busy,
    saveSettings: (settings: SignalSettings) => mutate(() => invoke<SignalSettings>("signal_settings", { settings }), setSettings),
    changePool: (instrumentKey: string, periods: PeriodCode[] | null) =>
      mutate(() => invoke<SignalPool[]>("signal_pool_change", { instrumentKey, periods }), setPool),
    scan: () => mutate(() => invoke("signal_scan_now"), () => {}),
  };
}
