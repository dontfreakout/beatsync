"use client";

import { audioContextManager } from "@/lib/audioContextManager";
import { calibrateMicrophone, measureAndSetNudge, type MeasureError } from "@/lib/delayMeasurement/measure";
import { calibrationText, errorMessage, resultText } from "@/lib/delayMeasurement/messages";
import { createWebAudioIo } from "@/lib/delayMeasurement/webAudioIo";
import { cn } from "@/lib/utils";
import { getFilteredOutputLatencyMs, useGlobalStore } from "@/store/global";
import { useEffect, useRef, useState } from "react";

type Layout = "desktop" | "mobile";
type Mode = "measure" | "calibrate";

interface Message {
  tone: "result" | "error";
  line: string;
  note: string | null;
  round: string | null;
  /** The nudge a measurement set; the result is hidden once the nudge changes. */
  nudgeMs?: number;
}

const DISTANCE_HINT = "Keep the speaker within about 1 m of the computer.";

export const MeasureDelayButton = ({ layout }: { layout: Layout }) => {
  const [mode, setMode] = useState<Mode | null>(null);
  const [progress, setProgress] = useState(0);
  const [message, setMessage] = useState<Message | null>(null);
  const controllerRef = useRef<AbortController | null>(null);
  const mobile = layout === "mobile";
  const running = mode !== null;
  const nudgeOffsetMs = useGlobalStore((s) => s.nudgeOffsetMs);
  const visibleMessage = message && message.nudgeMs !== undefined && message.nudgeMs !== nudgeOffsetMs ? null : message;

  // Leaving the page aborts a run; the io closes the microphone and unmutes the room.
  useEffect(() => () => controllerRef.current?.abort(), []);

  const showError = (error: MeasureError) => {
    const line = errorMessage(error);
    setMessage(line ? { tone: "error", line, note: null, round: null } : null);
  };

  const run = async (next: Mode) => {
    if (controllerRef.current) {
      controllerRef.current.abort();
      return;
    }
    const controller = new AbortController();
    controllerRef.current = controller;
    setMode(next);
    setProgress(0);
    setMessage(null);
    try {
      const io = createWebAudioIo();
      const opts = { random: Math.random, signal: controller.signal, onProgress: setProgress };
      if (next === "measure") {
        const result = await measureAndSetNudge(
          io,
          {
            outputLatencyMs: getFilteredOutputLatencyMs,
            currentNudgeMs: () => useGlobalStore.getState().nudgeOffsetMs,
            applyNudgeDelta: (amountMs) => useGlobalStore.getState().nudge({ amountMs }),
          },
          opts
        );
        if (result.ok) {
          const text = resultText(result);
          setMessage({
            tone: "result",
            line: text.line,
            note: text.note,
            round: result.band,
            // The stored value: adding the delta can differ from `result.nudgeMs` by a rounding error
            nudgeMs: useGlobalStore.getState().nudgeOffsetMs,
          });
        } else {
          showError(result.error);
        }
      } else {
        const result = await calibrateMicrophone(
          io,
          {
            // NaN when the browser does not report it: the calibration is then refused
            rawOutputLatencyMs: () => (audioContextManager.getContext().outputLatency ?? Number.NaN) * 1000,
            baseLatencyMs: () => (audioContextManager.getContext().baseLatency ?? 0) * 1000,
          },
          opts
        );
        if (result.ok)
          setMessage({ tone: "result", line: calibrationText(result.micDelayMs), note: null, round: null });
        else showError(result.error);
      }
    } catch (error) {
      console.error("Delay measurement failed", error);
      setMessage({ tone: "error", line: "Measurement failed. Try again.", note: null, round: null });
    } finally {
      controllerRef.current = null;
      setMode(null);
    }
  };

  const label = running ? `Measuring ${progress}/8` : "Measure delay";

  return (
    <div className={cn("flex flex-col gap-1", mobile ? "gap-1.5" : "items-start")}>
      <div className={cn("flex items-center", mobile ? "gap-3" : "gap-2")}>
        <button
          type="button"
          title={running ? DISTANCE_HINT : undefined}
          className={cn(
            "flex items-center gap-2 font-mono text-neutral-400 transition-colors",
            mobile
              ? "text-sm px-2 py-2 rounded-md active:text-white active:bg-neutral-800"
              : "text-[11px] p-1 rounded-sm hover:text-white hover:bg-neutral-800"
          )}
          onClick={() => void run(mode ?? "measure")}
        >
          <span aria-hidden="true" className={cn("size-2 rounded-full bg-blue-500", running && "animate-pulse")} />
          {label}
        </button>
        {!running && (
          <button
            type="button"
            className={cn(
              "font-mono text-neutral-500 transition-colors",
              mobile
                ? "text-xs px-2 py-2 rounded-md active:text-neutral-300 active:bg-neutral-800"
                : "text-[10px] p-1 rounded-sm hover:text-neutral-300 hover:bg-neutral-800"
            )}
            onClick={() => void run("calibrate")}
          >
            Calibrate microphone
          </button>
        )}
      </div>
      <div role="status" aria-live="polite" className={cn("font-mono", mobile ? "px-2 text-xs" : "px-1 text-[10px]")}>
        {running ? (
          <p className="text-neutral-500">{DISTANCE_HINT}</p>
        ) : (
          visibleMessage && (
            <>
              <p className={visibleMessage.tone === "error" ? "text-red-500/70" : "text-neutral-400"}>
                {visibleMessage.line}
              </p>
              {visibleMessage.note && <p className="text-neutral-500">{visibleMessage.note}</p>}
              {visibleMessage.round && <p className="text-neutral-600">{visibleMessage.round}</p>}
            </>
          )
        )}
      </div>
    </div>
  );
};
