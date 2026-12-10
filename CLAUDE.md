# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

Beatsync is a high-precision web audio player for multi-device synchronized playback. Turborepo monorepo with three packages:

- **`apps/client`**: Next.js 15 (App Router, React 19, Tailwind v4, Shadcn/ui)
- **`apps/server`**: Bun HTTP + WebSocket server (native `Bun.serve`, not Hono routing)
- **`packages/shared`**: Zod schemas shared across client/server (`@beatsync/shared`)

## Commands

```bash
bun install              # Install all dependencies (run from root)
bun dev                  # Start both client and server (Turborepo)
bun client               # Client only (port 3000)
bun server               # Server only (port 8080)
bun build                # Build all packages

bun run test             # Run all test suites via Turborepo (do NOT use bare `bun test` at root — per-app bunfig preloads won't load)

# Server-specific (run from apps/server/)
bun test                 # Run tests (Bun test runner)
bun test --watch         # Watch mode
bun run cleanup          # Dry-run orphaned R2 room cleanup
bun run cleanup:live     # Delete orphaned R2 rooms
bun run type-check       # tsc --noEmit

# Client-specific (run from apps/client/)
bun test                 # Run tests (happy-dom + @testing-library/react, preloaded via bunfig.toml)
bun lint                 # next lint
```

## Architecture

### Server Manager Hierarchy

The server uses a manager pattern with in-memory state (no database):

- **`GlobalManager`** (singleton): Manages all rooms. Accessed via `GlobalManager.rooms`. Caches active user count with dirty flag.
- **`RoomManager`** (per-room): Owns clients, audio sources, playback state, spatial audio config, chat. Handles audio loading coordination and synchronized play scheduling.
- **`ChatManager`** (per-room, owned by RoomManager): Message history with incremental IDs.
- **`BackupManager`** (singleton): Periodic state backup/restore to R2 (every 60s). Restores on startup.
- **`MusicProviderManager`**: External music search and streaming integration.

### WebSocket Protocol

All WebSocket messages are validated with Zod discriminated unions. The flow:

1. Client connects → `handleOpen()` subscribes to room topic, sends initial room state
2. Incoming messages validated against `WSRequestSchema` → dispatched via `WebsocketRegistry` (type-safe handler map in `apps/server/src/websocket/registry.ts`)
3. Each handler is a separate file in `apps/server/src/websocket/handlers/`
4. Server responses are three categories defined in `packages/shared/types/`:
   - **`WSBroadcast`**: Sent to all room clients (room events, scheduled actions, stream updates)
   - **`WSUnicast`**: Sent to a single client (NTP responses, search results)
   - **`WSResponse`**: Union of broadcast + unicast

Adding a new WebSocket message type requires: adding to `ClientActionEnum` in `packages/shared/types/WSRequest.ts`, creating a schema, adding a handler file, and registering it in the registry.

The client mirrors this pattern for server→client messages: an exhaustive registry over `ServerActionEnum` in `apps/client/src/websocket/registry.ts`, dispatched from `WebSocketManager`'s `onmessage`. Adding a server→client message type requires registering it there too.

### Time Synchronization

NTP-inspired protocol for millisecond-accurate cross-device playback:
- Client sends `NTP_REQUEST` with `t0` → server stamps `t1`/`t2` → client receives at `t3`
- Exponential moving average smoothing (α=0.2) for RTT estimation
- Minimum 10 measurements before "synced" state
- Play/pause commands are **scheduled actions**: server broadcasts `serverTimeToExecute` and clients execute at that synchronized moment, using max client RTT to calculate delay

### Audio Pipeline

Three-step upload flow (client uploads directly to R2, no server bandwidth used):
1. `POST /upload/get-presigned-url` → server generates presigned R2 PUT URL
2. Client PUTs file directly to R2
3. `POST /upload/complete` → server adds to room's audio sources, broadcasts update

R2 key structure: `room-{roomId}/{sanitized-name}☆{timestamp}.{ext}`

Utilities: `apps/server/src/lib/r2.ts` (presigned URLs, public URLs, batch delete, orphan cleanup), `apps/server/src/utils/responses.ts` (CORS headers, error/success response helpers).

### Client State Management

Three Zustand stores in `apps/client/src/store/`:
- **`global.tsx`**: Main store (~1500 lines). Audio sources, WebSocket connection, NTP sync state, spatial audio, playback state, volume, search results, stream jobs. Uses LRU buffer cache (max 3 audio buffers).
- **`room.tsx`**: Room metadata (roomId, username, loading state)
- **`chat.tsx`**: Chat messages

HTTP data fetching uses Axios + TanStack React Query. WebSocket message utilities in `apps/client/src/utils/ws.ts`.

### Audio Loading Coordination

When play is requested, the server doesn't immediately schedule playback. Instead:
1. Server broadcasts `LOAD_AUDIO_SOURCE` to all clients
2. Clients load/decode the audio and respond with `AUDIO_SOURCE_LOADED`
3. Server waits for all clients (or 3s timeout) then schedules synchronized play

### Spatial Audio

Grid-based positioning system where clients are placed on a grid. A "listening source" position determines gain per client using distance calculations. Server broadcasts spatial gain config at 100ms intervals. Client applies: `effectiveGain = globalVolume × spatialGain`.

## Environment Setup

`apps/client/.env`:
```
NEXT_PUBLIC_API_URL=http://localhost:8080
NEXT_PUBLIC_WS_URL=ws://localhost:8080/ws
```

`apps/server/.env`:
```
S3_BUCKET_NAME=
S3_PUBLIC_URL=
S3_ENDPOINT=
S3_ACCESS_KEY_ID=
S3_SECRET_ACCESS_KEY=
```

### Local TLS (optional)

The server serves HTTPS/WSS when `apps/server/certs/cert.pem` and `apps/server/certs/key.pem` exist (`certs` is gitignored and can be a symlink to a shared certificate directory), or when `TLS_CERT_FILE` / `TLS_KEY_FILE` point at the files. Without them it serves plain HTTP. With TLS on, the port answers HTTPS only. The certificate is read at startup; restart the server after a renewal.

The client's `bun run dev:https` (in `apps/client`) serves `next dev` over HTTPS with the same files (`../server/certs`). Set `NEXT_PUBLIC_SERVER_PORT=<server port>` instead of `NEXT_PUBLIC_API_URL` / `NEXT_PUBLIC_WS_URL`: the client then uses the page's own hostname and protocol with that port (`apps/client/src/lib/urls.ts`), so one client works under every hostname of the certificate. An HTTPS page cannot load audio from an HTTP `S3_PUBLIC_URL` (mixed content), so the storage needs HTTPS too.

`S3_FORCE_PATH_STYLE=1` makes the server use path-style S3 URLs (`https://host/bucket/key`). An S3 server on a plain hostname without per-bucket DNS names, for example a local MinIO, needs it.

## Deployment

- **Docker**: Multi-stage build with `oven/bun:1`. Exposes port 8080. Entry: `bun start`.
- **PM2**: Config in `pm2.config.js`. Process name: `beatsync-server`.
- Server has graceful shutdown (SIGTERM/SIGINT) that backs up state to R2 before exit.
- **Streamer Linux bundles** (`apps/streamer`): build bundles for other people with `bun run app:build:linux` (Ubuntu 24.04 container, runs on glibc 2.39+, output in `target/linux-release/`). A host `bun run app:build` bundles the host's GTK/WebKit libraries, and the AppImage then fails on older distributions with "version `GLIBC_2.xx' not found".
- `bun run core:test:ubuntu24` runs the streamer-core unit tests and the PipeWire integration tests against PipeWire 1.0.5 and WirePlumber 0.4.17 in a container.
- `bun run app:check:mint [IMAGE]` starts the container-built AppImage in an official Linux Mint image (default `docker.io/linuxmintd/mint22.3-amd64`, also `mint23-amd64`) and needs "audio backend ready". Run `app:build:linux` first.

## Development Notes

- Both apps use `bun test`: server with sinon fake timers for stubs, client with happy-dom + `@testing-library/react` (preloads in `apps/client/bunfig.toml`)
- Only test non-obvious behavior whose failure would be silent in dev and expensive in prod — no trivial/"doesn't crash" tests
- Server uses native `Bun.serve()` with URL pathname switch routing (not Hono's router)
- Room IDs are 6-digit codes
- Room cleanup: 60s after last client disconnects, room is deleted (including its R2 uploads — intentional)
- Admin auto-promotion: if last admin leaves, the most recently seen client is promoted
- Client liveness: server sends `LIVENESS_PING` after 15s of silence; clients reply `LIVENESS_PONG` from `onmessage` (immune to background-tab timer throttling); silent for 60s → terminated and removed
