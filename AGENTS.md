# Instructions for coding agents and contributors

hoi4-imagegen is an MCP server and a command-line tool that make Hearts of Iron IV image assets at the size, name and format the game expects. Start with the [README](README.md), the [reference](docs/reference.md) and the [test layers](docs/testing.md).

## Layout

- `crates/imagegen-core`: families, processing chains, validation, style references, the DDS writer, the ledger and the install gate.
- `crates/imagegen-mcp`: the MCP stdio server and its integration tests (`tests/`).
- `crates/imagegen-cli`: the `hoi4-imagegen` command.
- `crates/imagegen-providers`: the API image providers. `crates/provider-chatgpt-login`: the ChatGPT sign-in route.
- `skill/hoi4-imagegen`: the agent skill. `scripts/`: gallery and release helpers.

## Rules

- Evidence kinds stay separate, as `docs/testing.md` lists them. Synthetic fixtures are never provider evidence. Faults are injected only into recorded real responses. A layer that could not run is listed as unavailable with the reason.
- Tests never send a request to a real provider and never read a real sign-in. The ChatGPT login tests use the recorded replay and loopback servers.
- Never read, print or copy tokens, API keys or the stored ChatGPT sign-in.
- Game files are read only from the installed game and never committed. Templates in tests are drawn by the tests.
- A family's sizes and pixel rules come from `crates/imagegen-core/data/vanilla-measurement.json`. Change them only with a new measurement, never by hand.
- The upstream project and its licence are described in `UPSTREAM.md` and `NOTICE`. Keep both.
- Add a line to `CHANGELOG.md` under the unreleased version for every change a user would notice.

## Checks

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --no-fail-fast --locked
```

The kit parity tests (`cargo test -p imagegen-core --locked --test kit_parity --test recipe_parity`) need Python with Pillow, numpy and OpenCV and a checkout of the kit. They print `SKIPPED` without them, unless `IMAGEGEN_REQUIRE_PARITY=1` is set, as in CI.
