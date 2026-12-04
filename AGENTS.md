# AGENTS.md

Windows desktop stock, fund, and market-research workbench built with Tauri 2, React 19, TypeScript, Lightweight Charts v5, and Rust (Edition 2024).

## Verification Commands

Run from the repository root before finishing code changes:

```powershell
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml
npm test
npm run build
git diff --check
```

Live upstream checks are marked `#[ignore]` and run serially when verifying external feeds:

```powershell
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --ignored --nocapture --test-threads=1
```

## Global Invariants

- **Composite instrument identity**: Key every security by `(market, kind, symbol)` and preserve leading zeros (e.g., `SZ:stock:000001` vs `SH:index:000001`).
- **Append-only SQLite migrations**: Add new numbered SQL files (`009_*.sql`) under `src-tauri/migrations/` and register them in `MIGRATIONS` inside `src-tauri/src/watchlist.rs`. Keep shipped migrations `001`–`008` immutable and preserve `removed_at` soft-delete semantics.
- **Offline-first tests**: Keep default `cargo test --locked` and `npm test` deterministic with zero network access using recorded fixtures in `src-tauri/tests/fixtures/`. Tag live network tests `#[ignore]`.
- **Single-source doc sync**: Update the owning doc below in the same change whenever commands, routes, migrations, or invariants change. Keep this file concise; place subsystem detail in the linked Layer 2 docs.

## Context Pointers (Read on Demand)

Read only the document matching the branch you are modifying:

| When working on... | Read |
| --- | --- |
| **Architecture, Tauri IPC, background loops, SQLite, or tray lifecycle** | [docs/architecture/SYSTEM-OVERVIEW.md](docs/architecture/SYSTEM-OVERVIEW.md) |
| **Quotes, K-lines, timeshare, ticks, auctions, funds, timezones, or adjust/pagination guards** | [docs/reference/MARKET-DATA-ROUTING.md](docs/reference/MARKET-DATA-ROUTING.md) |
| **Fixture replay, live spot-checks, or Windows NSIS packaging** | [docs/reference/TESTING-AND-VERIFICATION.md](docs/reference/TESTING-AND-VERIFICATION.md) |
| **Why composite keys, TDX market isolation, or fund NAV fallback work this way** | [docs/adr/README.md](docs/adr/README.md) |
| **Upstream `go-stock` parity rules & source mapping** | [docs/GO-STOCK-REWRITE-SPEC.md](docs/GO-STOCK-REWRITE-SPEC.md) |
| **Phase delivery roadmap & per-phase UI specs/prototypes** | [docs/PHASES.md](docs/PHASES.md) and [docs/design/README.md](docs/design/README.md) |
| **Historical Phase 0–4E verification & installer records** | [docs/verification/PHASE-HISTORY.md](docs/verification/PHASE-HISTORY.md) |

## Environment Sources of Truth

Read directly instead of expecting copies in docs:

- Frontend scripts & dependencies: `package.json`, `tsconfig.json`
- Rust dependencies & release profile: `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`
- Authoritative Tauri IPC command registry & startup wiring: `src-tauri/src/lib.rs`
- Current SQLite schema: `src-tauri/migrations/001_*.sql` through `008_*.sql`
