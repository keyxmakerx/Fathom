import { fileURLToPath, URL } from 'node:url'

import react from '@vitejs/plugin-react'
import { defineConfig, searchForWorkspaceRoot } from 'vite'

// The repository root, one level up from `client/`. `design/tokens.css`
// lives there, and `index.css` imports it in place rather than copying it
// (see src/index.css). Vite's dev server refuses to read files outside its
// detected workspace root unless told to, so that root is added to the
// allow list explicitly rather than assumed.
const repoRoot = fileURLToPath(new URL('..', import.meta.url))

// Where the Rust server listens. Read from `crates/fathom-server/src/config.rs`
// (`FATHOM_BIND`, default `127.0.0.1:8080`) and confirmed against
// `deploy/compose.yaml`, which publishes the same port. Overridable so a
// developer running the server on a different port does not have to edit
// this file.
const apiTarget = process.env.FATHOM_API_PROXY_TARGET ?? 'http://127.0.0.1:8080'

// https://vite.dev/config/
export default defineConfig({
  plugins: [react()],
  build: {
    rollupOptions: {
      // Only the app ships; `ports.html` (UI-SPEC "Ports") is served by `npm run dev` alone.
      input: {
        main: fileURLToPath(new URL('index.html', import.meta.url)),
      },
    },
  },
  server: {
    fs: {
      allow: [searchForWorkspaceRoot(process.cwd()), repoRoot],
    },
    // Only the routes `crates/fathom-server/src/api.rs` actually serves.
    // Widen this list as later slices add routes; a wildcard proxy here
    // would silently forward requests to endpoints that do not exist yet.
    proxy: {
      '/session': { target: apiTarget, changeOrigin: true },
      '/organisations': { target: apiTarget, changeOrigin: true },
      '/enrolment': { target: apiTarget, changeOrigin: true },
      '/admin': { target: apiTarget, changeOrigin: true },
      '/catalogue': { target: apiTarget, changeOrigin: true },
      // ADR-0055 stream (c): the unauthenticated console-host flag
      // (`GET /placement/flag`). It is deliberately NOT under `/admin` --
      // the answer a client needs on a host that is not the console host is
      // "no", and `/admin` is answered 404 exactly there -- so it needs its
      // own entry here. Without it the dev server answers 404 itself and the
      // failure looks like a missing route on the server.
      '/placement': { target: apiTarget, changeOrigin: true },
      // ADR-0056 decision 1: `GET /setup/state`, unauthenticated, asked at
      // boot before any door is drawn. It is not under `/enrolment` because
      // it is a read about the deployment and not an enrolment act, so it
      // needs its own entry here; without it the dev server answers its own
      // 404 and the failure looks like a missing route on the server. (The
      // check route, `POST /enrolment/operator/setup/check`, is already
      // covered by the `/enrolment` entry above.) 2026-09-22.
      '/setup': { target: apiTarget, changeOrigin: true },
      // ADR-0055 client (a): the credential plane —
      // `/credentials/password`, `/credentials/key`,
      // `/credentials/totp/*` and `/credentials/reset*`
      // (`api.rs`'s `credential_router`). `/enrolment/operator/setup` is
      // already covered by the `/enrolment` entry above. Without this line
      // the dev server answers 404 itself and the failure looks like a
      // missing route on the server.
      // `/credentials/*` -- the password, the app code and this browser's
      // key. They are account-plane and answer on every host, exactly like
      // `/session`, so they need an entry of their own here; without it the
      // dev server answers its own 404 and the failure looks like a missing
      // route on the server.
      '/credentials': { target: apiTarget, changeOrigin: true },
      // ADR-0045: the firmware image upload (`POST /firmware/uploads/{image}`, unsigned, a
      // single-use token) is not under `/organisations`, so it needs its own entry here.
      '/firmware': { target: apiTarget, changeOrigin: true },
      // ADR-0106: a person's mail address and choices, and the one-click unsubscribe.
      '/mail': { target: apiTarget, changeOrigin: true },
      // Card r135: "About this Fathom" asks `GET /about` and `GET /health`, both at the root. Exact matches, so a page such as `/about-x.html` stays the dev server's own.
      '^/about$': { target: apiTarget, changeOrigin: true },
      '^/health$': { target: apiTarget, changeOrigin: true },
      // #50: a view link's open (`POST /view-links/open`, unsigned) is at the root, not under `/organisations`.
      '/view-links': { target: apiTarget, changeOrigin: true },
    },
  },
})
