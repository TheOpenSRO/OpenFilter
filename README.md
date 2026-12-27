# OpenFilter

The official, optional filter for [OpenSRO](https://github.com/TheOpenSRO) game
servers: a proxy that stands between players and the server, an API and a web
panel to run it, and the place a server's own branding and assets are served
from.

Private servers have long put a closed, paid "filter" in front of the game
server to stop floods and exploits and to add limits and management. OpenFilter
is that role done in the open: MIT-licensed, written in Rust, documented, with a
REST API and extension points so that other filters and tools can build on it
instead of around it.

**The game server does not need it.** OpenSRO runs without a filter, and every
setting OpenFilter manages is one the server already has. The filter is shipped
alongside the server so that an operator gets protection and a panel by default,
and can take it away without changing the server.

## Releases

[Download OpenFilter](https://github.com/TheOpenSRO/OpenFilter/releases/latest) · [Changelog and compatibility](CHANGELOG.md)

The panel and `openfilter version` show the installed OpenFilter version. Game server settings appear when the connected OpenSRO server supports them.

## Status

This is an early version. What is listed as built is built and tested; nothing
else is claimed. Each document marks its statements **BUILT**, **DECIDED**,
**PROPOSED** or **OPEN**.

| Area | State |
| --- | --- |
| Proxy for OpenSRO's own wire: frames forwarded byte for byte | BUILT |
| Gate: connection cap, per-address cap, connect rate, allow / deny lists, bans (addresses and ranges, timed or until lifted, kept across restarts) | BUILT |
| Per-connection limits: frame and byte rates, largest payload, idle and pre-login timeouts, pre-login opcode list | BUILT |
| Per-opcode rules: forward / drop / disconnect, rate, payload size range, whitelist mode | BUILT |
| Strikes: repeated violations end the connection and ban the address | BUILT |
| Login tracking: account name per connection (never the password) | BUILT |
| Account rules: account bans (timed or until lifted, shown to the player), accounts tied to addresses (GM whitelist), logins per account, accounts per address, bans for repeated wrong passwords | BUILT |
| Chat: a chat log (public, and private if asked), a word filter, a length limit, mutes by account or character | BUILT |
| Character names per connection; kick by character | BUILT |
| GM console: a log of every command, accounts that may use it, blocked commands, helpers held to a list of commands | BUILT |
| Maintenance mode: players kept out with the game's own message, staff let in, no server restart | BUILT |
| Block lists from files (`deny_files`) | BUILT |
| Stats: counters, per-opcode counts, live session and account lists, event history, an events file, Prometheus metrics | BUILT |
| REST API with tokens, roles, address allowlist, lockout; event stream (SSE) | BUILT |
| Event register in the game | BUILT | Browse upcoming chat games, see live prompts and prizes, and join a lottery from the menu |
| Unique kill history | BUILT | 100 recent deaths in the game, the panel and the website feed |
| [Character inspection](docs/OPERATOR_GUIDE.md#character-and-storage-inspection) with a rotating 3D preview, item tooltips, bags, pets and storage | BUILT |
| Web panel (embedded, no external resources) | BUILT |
| Branding: the front-end theme answered by the filter | BUILT |
| Client assets: packs named to every client and served by the filter (resumable downloads) | BUILT |
| Server settings in one file (`[server]`: rates, capacity, per-address accounts, ...) written out for the server | BUILT (applied at server start) |
| In-process extension point (`Inspector`) for other filters' rules | BUILT |
| Opaque relay for a listener whose stream cannot be read (gate only) | BUILT |
| The player's real address reaching the server (PROXY protocol v2) | BUILT (`proxy_header` here, `-proxy-trusted` in OpenSRO's server) |
| HWID / PC limit, PC bans | in OpenSRO's server (`max_accounts_per_device`; a ban by PC from the panel); the filter shows each connection's device tag | 
| The game server from the panel (`[control]`): change its rules while it runs, send and schedule notices, ban, mute and kick by character, account or PC | BUILT (passed on to OpenSRO's control API) |
| Gameplay rules that need the game's meaning (job, fortress, trade, chat, ...) | PROPOSED, see [docs/FEATURES.md](docs/FEATURES.md) |
| Built-in TLS for the panel | DECIDED: not built in; use a tunnel, VPN or reverse proxy |
| Sandboxed (WASM) plugins | PROPOSED |
| Pack building from the panel (edit items, icons, art) | PROPOSED; today packs are built with OpenSRO's `pk3pack` |

## Quick start

```sh
cargo build --release
cp openfilter.example.toml openfilter.toml     # then edit it
./target/release/openfilter token              # prints a token and its config lines
./target/release/openfilter check              # says what the file means
./target/release/openfilter run
```

Move the game server to an address only the filter can reach (for example
`-addr 127.0.0.1:15778`), let the filter listen where players connect
(`0.0.0.0:15779`), and open the panel at `http://127.0.0.1:15790/`.

To reach the panel from another machine, tunnel to it
(`ssh -L 15790:127.0.0.1:15790 your-server`) rather than exposing it. See
[docs/SECURITY.md](docs/SECURITY.md).

## Documents

- [docs/OPERATOR_GUIDE.md](docs/OPERATOR_GUIDE.md): for the person running a server: setting up, each page of the panel, and the usual jobs.
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): how it is put together and why.
- [docs/FEATURES.md](docs/FEATURES.md): what filters commonly offer, and where each stands here.
- [docs/API.md](docs/API.md): the REST API.
- [docs/EXTENDING.md](docs/EXTENDING.md): building on OpenFilter, in process or over the API.
- [docs/SECURITY.md](docs/SECURITY.md): how the panel and API are protected, and what is not protected.
- [docs/OPENSRO_INTEGRATION.md](docs/OPENSRO_INTEGRATION.md): running it with the server, branding, packs, server settings, and what OpenSRO would need to change for more.
- [AGENTS.md](AGENTS.md): the rules for contributing, for people and for AI agents.

## Workspace

| Crate | What it is |
| --- | --- |
| `openfilter-wire` | The frame codec. Keeps a frame's bytes exactly as read. |
| `openfilter-core` | The rules as a library with no I/O: gate, policy, per-connection guard, events, OpenSRO's pre-login messages. |
| `openfilter-proxy` | The runtime: listeners, sessions, the hub that state and events go through. |
| `openfilter` | The program: configuration, REST API, web panel, pack host. |

## Licence

MIT, the same as OpenSRO. See [LICENSE](LICENSE).

OpenFilter contains no game data and no code from any other filter or from the
game. Do not contribute either.
