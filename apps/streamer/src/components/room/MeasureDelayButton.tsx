import { useEffect, useRef, useState } from "react";

import { cancelMeasureDelay, errorText, measureDelay } from "@/api";
import {
  type MeasureBand,
  type MeasureProgress,
  measureErrorText,
  measureLabel,
  otherAppsText,
  resultText,
} from "@/lib/measure";
import { cn } from "@/lib/utils";
import { useSessionStore } from "@/store/session";

const DISTANCE_HINT = "Keep the speaker within about 1 m of the computer.";

interface Message {
  tone: "result" | "error";
  line: string;
  /** A second line: the programs that can disturb a measurement. */
  detail?: string | null;
  band: MeasureBand | null;
  /** The nudge a measurement set; the result is hidden once the nudge changes. */
  nudgeMs?: number;
}

export function MeasureDelayButton() {
  const nudgeMs = useSessionStore((s) => s.status.nudgeMs);
  const outputFailed = useSessionStore((s) => s.status.message?.startsWith("Audio output failed") ?? false);
  const [running, setRunning] = useState(false);
  const [progress, setProgress] = useState<MeasureProgress | null>(null);
  const [message, setMessage] = useState<Message | null>(null);
  const runningRef = useRef(false);
  const mounted = useRef(true);

  // Leaving the screen cancels a run; the core closes the microphone and unmutes the room.
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      if (runningRef.current) void cancelMeasureDelay().catch(() => {});
    };
  }, []);

  const visible = message && message.nudgeMs !== undefined && message.nudgeMs !== nudgeMs ? null : message;

  const run = async () => {
    if (runningRef.current) {
      void cancelMeasureDelay().catch(() => {});
      return;
    }
    runningRef.current = true;
    setRunning(true);
    setProgress(null);
    setMessage(null);
    let next: Message | null = null;
    try {
      const reply = await measureDelay((p) => {
        if (mounted.current) setProgress(p);
      });
      if (reply.outcome.kind === "done") {
        if (reply.settings) useSessionStore.getState().setSettings(reply.settings);
        next = {
          tone: "result",
          line: resultText(reply.outcome),
          band: reply.outcome.band,
          nudgeMs: reply.outcome.nudgeMs,
        };
      } else {
        const line = measureErrorText(reply.outcome.error);
        next = line ? { tone: "error", line, detail: otherAppsText(reply.otherApps), band: null } : null;
      }
    } catch (error) {
      next = { tone: "error", line: errorText(error), band: null };
    } finally {
      runningRef.current = false;
      if (mounted.current) {
        setRunning(false);
        setProgress(null);
        setMessage(next);
      }
    }
  };

  return (
    <div className="flex flex-col items-start gap-1">
      <button
        type="button"
        title={running ? DISTANCE_HINT : undefined}
        // A run stays cancellable when the output fails during it.
        disabled={outputFailed && !running}
        className="flex cursor-pointer items-center gap-2 rounded-sm p-1 font-mono text-[11px] text-neutral-400 transition-colors hover:bg-neutral-800 hover:text-white disabled:cursor-not-allowed disabled:opacity-50"
        onClick={() => void run()}
      >
        <span aria-hidden="true" className={cn("size-2 rounded-full bg-blue-500", running && "animate-pulse")} />
        {running ? measureLabel(progress ?? { round: 1, band: "audible", played: 0, of: 8 }) : measureLabel(null)}
      </button>
      {/* As wide as the bar's side column at the default window width: longer lines wrap, so
          they do not run over the player. */}
      <div role="status" aria-live="polite" className="max-w-56 px-1 font-mono text-[10px]">
        {running ? (
          <p className="text-neutral-500">{DISTANCE_HINT}</p>
        ) : (
          visible && (
            <>
              <p className={visible.tone === "error" ? "text-red-500/70" : "text-neutral-400"}>{visible.line}</p>
              {visible.detail && <p className="text-neutral-500">{visible.detail}</p>}
              {visible.band && <p className="text-neutral-600">{visible.band}</p>}
            </>
          )
        )}
      </div>
    </div>
  );
}
