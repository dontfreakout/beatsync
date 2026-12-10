import { motion } from "motion/react";

import { isStreaming } from "@/api";
import { liveBarMode } from "@/lib/liveBar";
import { useRoomStore } from "@/store/room";
import { useSessionStore } from "@/store/session";

import { GlobalVolumeControl } from "./GlobalVolumeControl";
import { LiveBar } from "./LiveBar";
import { NudgeControl } from "./NudgeControl";
import { Player } from "./Player";

export function Bottom() {
  const clientId = useSessionStore((s) => s.settings.clientId);
  const streamingHere = useSessionStore((s) => isStreaming(s.status.phase));
  const stream = useRoomStore((s) => s.liveStream);
  // As the web: the live bar replaces the player (and its Space shortcut) while a stream exists.
  const live = liveBarMode(streamingHere, stream, clientId) !== "none";

  return (
    <motion.div className="relative z-10 flex-shrink-0 border-t border-neutral-800/50 bg-neutral-900/10 p-4 shadow-[0_-5px_15px_rgba(0,0,0,0.1)] backdrop-blur-lg">
      {/* The side blocks are grid items, not absolute boxes: the bar then grows with them (the
          status lines of a delay measurement pushed the metronome button out of the window). The
          side columns ignore the width of their content, so a wide block still lies over the
          player's margin and does not squeeze the player. */}
      <div className="grid grid-cols-[minmax(0,1fr)_minmax(0,48rem)_minmax(0,1fr)] items-center">
        <div className="relative z-10 w-max justify-self-start pl-2">
          <NudgeControl />
        </div>
        <div className="min-w-0">{live ? <LiveBar /> : <Player />}</div>
        <div className="relative z-10 w-max justify-self-end pr-2">
          <GlobalVolumeControl />
        </div>
      </div>
    </motion.div>
  );
}
