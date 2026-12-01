import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef, useState } from "react";
import type { PlanSnapshot } from "../../trading.ts";

export function useOperationPlans(enabled: boolean, focus: (id: number | null) => void) {
  const [data, setData] = useState<PlanSnapshot>();
  const [error, setError] = useState("");
  const requests = useRef(0);
  const focusRef = useRef(focus);
  focusRef.current = focus;
  const reload = useCallback(async () => {
    if (!enabled) return;
    const id = ++requests.current;
    try {
      const snapshot = await invoke<PlanSnapshot>("operation_plans");
      if (id === requests.current) { setData(snapshot); setError(""); }
    } catch (error) {
      if (id === requests.current) setError(String(error));
    }
  }, [enabled]);
  const acknowledge = useCallback(async (id: number | null) => {
    try {
      await invoke("operation_plan_ack", { id });
      await reload();
    } catch (error) { setError(String(error)); }
  }, [reload]);
  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    const stop = [
      listen("operation-plan-status", () => { if (!disposed) void reload(); }),
      listen<{ id: number | null; event: number | null }>("focus-operation-plan", ({ payload }) => {
        if (disposed) return;
        focusRef.current(payload.id);
        if (payload.event !== null) void acknowledge(payload.event);
        else void reload();
      }),
    ];
    void Promise.allSettled(stop).then(() => { if (!disposed) void reload(); });
    return () => {
      disposed = true; requests.current++;
      for (const unsubscribe of stop) void unsubscribe.then((done) => done()).catch(() => {});
    };
  }, [enabled, reload, acknowledge]);
  return { data, error, reload, acknowledge };
}
