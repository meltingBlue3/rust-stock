## Summary

<!-- Briefly describe what changed and why. -->

## Verification

- [ ] `cargo fmt --manifest-path src-tauri/Cargo.toml --check`
- [ ] `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings`
- [ ] `cargo test --locked --manifest-path src-tauri/Cargo.toml`
- [ ] `npm test`
- [ ] `npm run build`
- [ ] Live upstream spot-check (`-- --ignored --test-threads=1`) — *if upstream adapters changed*

## Documentation & Invariants

- [ ] Updated affected docs (`docs/architecture/`, `docs/reference/`, `CHANGELOG.md`, or `AGENTS.md`) — or N/A
- [ ] Added offline fixtures under `src-tauri/tests/fixtures/` for any new parser/adapter — or N/A
- [ ] SQLite schema changes added as a new append-only migration in `src-tauri/migrations/` — or N/A
