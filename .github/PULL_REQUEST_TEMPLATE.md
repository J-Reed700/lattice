## Summary

<!-- One or two sentences describing the problem or goal. -->

## What changed and why

<!-- Bullet points covering the behavioral or architectural changes and the reasoning behind them. -->

- 

## Verification

Check the gates that apply to the layers you touched (see `CONTRIBUTING.md` for details):

- [ ] Frontend static checks: `npm run type-check`, `npm run type-check:e2e`, `npm run lint`
- [ ] Targeted frontend tests: `npx vitest run <touched-tests> --maxWorkers=2`
- [ ] Frontend bundle budget (if startup path or dependencies changed): `npx vite build && node scripts/check-initial-js-budget.mjs dist`
- [ ] IPC and contract checks (if commands, schemas, or SQL changed): `npm run contracts:check`, `npm run contracts:commands`, `npm run contracts:sql`, `npm run test:sql`, `npm run bindings:check`
- [ ] Rust formatting and targeted tests: `cargo fmt --all -- --check`, `cargo test --locked -p <crate> --lib <filter> -j 2 -- --test-threads=2`
- [ ] Rust architecture and layer boundaries (if Rust changed): `bash scripts/check-repository-barrier.sh`, `bash scripts/check-rust-layer-boundaries.sh`
- [ ] Targeted Playwright smoke test (if UI routes or flows changed): `npx playwright test <spec> --project=web-smoke --workers=1`

<!-- Note any manual verification or follow-ups here. -->
