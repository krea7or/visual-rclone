import { useEffect, useRef } from "react";

/** Runs `fn` now and then every `ms` milliseconds while mounted (and `enabled`). */
export function usePoll(fn: () => void | Promise<void>, ms: number, enabled = true) {
  const ref = useRef(fn);
  ref.current = fn;
  useEffect(() => {
    if (!enabled) return;
    let stopped = false;
    let timer: number | undefined;
    const tick = async () => {
      try {
        await ref.current();
      } catch {
        /* the callback reports its own errors */
      }
      if (!stopped) timer = window.setTimeout(tick, ms);
    };
    tick();
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
  }, [ms, enabled]);
}
