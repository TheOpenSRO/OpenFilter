# OpenFilter

OpenFilter is an optional proxy and web panel for [TrueSRO](https://github.com/TrueSRO/TrueSRO)
servers. Players connect through the proxy. You use the panel to see who’s online,
manage access, and change server settings while the game is running.

**[Download OpenFilter](https://github.com/TrueSRO/OpenFilter/releases/latest)** ·
[Operator guide](docs/OPERATOR_GUIDE.md) ·
[Features](docs/FEATURES.md) ·
[Changelog](CHANGELOG.md)

## What you can do

- **Manage connections.** Limit logins and traffic, review rule violations, and
  enable maintenance mode while staff stay connected.
- **Help players.** Find a character, rotate their 3D preview, and inspect equipped
  items, inventory, pet bags, and personal or guild storage.
- **Run your world.** Adjust rates, schedule notices, run chat games, and track
  unique monster kills.
- **Ship your game.** Publish signed releases, and design and build a launcher of your
  own that installs them and keeps itself up to date.

The proxy can enforce connection rules on its own. Connect
[TrueSRO’s control API](docs/TRUESRO_INTEGRATION.md#the-servers-control-api) for
character data and live server settings. The [map](docs/OPERATOR_GUIDE.md#world-map) and
[3D previews](docs/OPERATOR_GUIDE.md#character-and-storage-inspection) use your own
game archives. Without them, the panel still shows item tables.

## Set up on one machine

[Download the ZIP](https://github.com/TrueSRO/OpenFilter/releases/latest) for
Windows, macOS, or Linux on x64 or ARM64. Extract it and open a terminal in that folder.
The web panel is built into the executable.

| Service | Example address |
| --- | --- |
| Public game proxy | `0.0.0.0:15779` |
| Private game server | `127.0.0.1:15778` |
| Panel and REST API | `127.0.0.1:15790` |

1. **Start the game server** with
   `-addr 127.0.0.1:15778`. Players keep using your public address on port `15779`.
2. **Create your configuration.** Copy [`openfilter.example.toml`](openfilter.example.toml)
   to `openfilter.toml`. It uses the addresses above.
3. **Run `./openfilter token owner`.** Store the token privately. Paste only
   the printed `[[admin.token]]` block, which contains the hash, into `openfilter.toml`.
4. **Run `./openfilter check`.** Confirm it lists your listener and one token,
   then start the proxy with `./openfilter run`.
5. **Open the panel** at `http://127.0.0.1:15790/` on the server machine and sign in
   with your token.

**Keep the panel private.** To manage it remotely, use an
[SSH tunnel or VPN](docs/SECURITY.md). For player IP addresses in logs and per-address
limits, [enable PROXY protocol](docs/TRUESRO_INTEGRATION.md#1-read-proxy-protocol-v2-on-the-gateway--built-truesro-round-901)
on both sides together. Enabling it on only one side blocks logins.

## Check a download

Every release from v0.5.0 on has `SHA3-384SUMS`, the hash of each package, and
`SHA3-384SUMS.asc`, its signature with the TrueSRO key
(`EBE6 DBA1 9FFA 2E65 DFCA BEE6 8137 272D 52E3 BB04`), which is in `keys/`:

```sh
gpg --import keys/truesro.asc
gpg --verify SHA3-384SUMS.asc SHA3-384SUMS
openssl dgst -sha3-384 openfilter-v0.5.0-linux-x64.zip      # has to be the hash in SHA3-384SUMS
```

## Build and extend

To build from source with Rust installed through `rustup`, run these commands
from the repository root.

```sh
cargo build --release
cargo test --workspace
```

The executable is in `target/release/`. Use the [REST API](docs/API.md) to connect
your own tools or [add a rule in Rust](docs/EXTENDING.md). See the
[architecture](docs/ARCHITECTURE.md) and [contribution guide](AGENTS.md) for
how the proxy, rules, and panel fit together.

OpenFilter is released under the [MIT license](LICENSE). Please keep game files
and code from other filters out of contributions.
