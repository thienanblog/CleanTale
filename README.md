# CleanTale

Free macOS and Windows app that finds app caches and logs that are safe to remove and moves them
to the Trash. Distributed through the Mac App Store and Microsoft Store. See [docs/PLAN.md](docs/PLAN.md).

License: [MIT](LICENSE). Contributors (people and coding agents) start with [AGENTS.md](AGENTS.md): architecture, safety rules, workflow and privacy rules.

## Layout

- `crates/cleantale-core`: scan and clean engine (Rust), rule catalog in `rules.toml`, safety tests.
- `src-tauri`: Tauri 2 shell. The webview sends group ids only, never paths.
- `src`: React, TypeScript, Tailwind and Radix primitives with our own components.

## Develop

```sh
pnpm install
pnpm tauri dev                                         # run the app
cargo test -p cleantale-core                           # engine and safety tests
cargo run -p cleantale-core --example scan --release   # read-only scan of this machine
git config core.hooksPath .githooks                    # enable the privacy pre-commit hook
```
