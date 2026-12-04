# Contributing to Rust Stock

Thanks for your interest in contributing! This project uses a Docs-as-Code workflow and offline-first testing so changes stay fast, verifiable, and easy to review.

## Prerequisites

- **Windows**: Rust MSVC toolchain (Edition 2024 / Rust 1.85+), Microsoft C++ Build Tools, WebView2 Runtime, and Node.js 24+.
- See [Tauri Windows prerequisites](https://v2.tauri.app/start/prerequisites/#windows) for setup details.

## Development Workflow

```powershell
npm ci
npm run tauri dev
```

Before opening a pull request, run the full offline verification suite from the repository root:

```powershell
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml
npm test
npm run build
git diff --check
```

If you modified an upstream market-data adapter, also run the relevant `#[ignore]` live spot-check serially (`--test-threads=1`) and record offline fixtures under `src-tauri/tests/fixtures/`. Details live in [docs/reference/TESTING-AND-VERIFICATION.md](docs/reference/TESTING-AND-VERIFICATION.md).

## Engineering & Documentation Guidelines

- **Offline-first tests**: Default `cargo test --locked` and `npm test` must never touch the network. Keep transport separate from parsing so fixtures replay deterministically.
- **SQLite migrations**: Never edit shipped migrations (`001`–`008`). Append a new numbered file in `src-tauri/migrations/` and register it in `src-tauri/src/watchlist.rs`.
- **Update docs with code**: When changing routes, invariants, commands, or persistence behavior, update the corresponding Layer 2 doc in the same PR:
  - Architecture / IPC / background tasks → [docs/architecture/SYSTEM-OVERVIEW.md](docs/architecture/SYSTEM-OVERVIEW.md)
  - Market routing / protocol rules → [docs/reference/MARKET-DATA-ROUTING.md](docs/reference/MARKET-DATA-ROUTING.md)
  - User-visible changes → `[Unreleased]` in [CHANGELOG.md](CHANGELOG.md)
- **ADRs**: Add a short record under [docs/adr/](docs/adr/README.md) only when a decision is hard to reverse, surprising without context, and involves a genuine trade-off.
- **Using AI coding assistants**: Point your tool at [AGENTS.md](AGENTS.md) so it loads only the relevant Layer 2 context for your task.
