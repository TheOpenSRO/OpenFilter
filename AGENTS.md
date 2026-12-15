# Rules for contributors

These hold for people and for AI agents alike.

## What may not enter the repository

- **No game data.** No archives (`.pk2`, `.pk3`), no extracted assets, no
  tables, no captures of real traffic. Tests build their own bytes.
- **No code from other filters or from the game.** Not copied, not decompiled,
  not translated. A feature is designed from what it should do, as publicly
  described, and from OpenSRO's own published protocol documents.
- **No secrets.** No tokens, passwords, keys, addresses of real servers or
  names of real accounts, in code, tests, documents or commit messages.

## How claims are made

- Never present a guess as fact. In documents, mark statements **BUILT** (in
  the code and tested), **DECIDED** (chosen, with the reason), **PROPOSED** (an
  idea, not built) or **OPEN** (not known).
- What OpenFilter says about OpenSRO's wire or settings must come from OpenSRO's
  source or documents, and say where. If OpenSRO changes, OpenFilter follows;
  it does not fork the protocol.
- A limit's default is a starting point unless it was measured; say which.

## Code

- No `unsafe` (the workspace forbids it).
- A password or token is never logged, never put in an event, never returned by
  the API. A login is recorded by its account name only.
- Frames are forwarded exactly as they were read. The filter does not rewrite
  what it forwards.
- `openfilter-core` does no I/O and reads no clock: time is passed in, so every
  rule can be tested exactly.
- Configuration tables refuse unknown keys.
- Everything public is documented (`missing_docs` is on).

## Before a change is proposed

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

A behaviour change comes with a test that fails without it. Report results as
they are: a failing test is reported as failing.

## Scope

OpenFilter is optional. Nothing here may make the game server depend on it, and
nothing in OpenSRO is changed from this repository: what the filter needs from
the server is written down in `docs/OPENSRO_INTEGRATION.md` as a proposal.
