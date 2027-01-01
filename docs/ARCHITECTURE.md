# Architecture

Statements are marked **BUILT**, **DECIDED**, **PROPOSED** or **OPEN**.

## The shape

```
players ──► openfilter ──► TrueSRO game server
              │  ▲
   REST API ──┘  ├── packs (HTTP) ──► players' clients
   web panel     └── releases (HTTPS or HTTP) ──► players' launchers
```

OpenFilter is a TCP proxy (BUILT). A player's client connects to the filter;
the filter connects to the server on the player's behalf and passes frames
between them. Everything the filter does is one of: not letting a connection
in, not forwarding a frame, ending a connection, or answering a pre-login
question itself.

It is not a patch to the server and not a library inside it (DECIDED). That is
what lets the server run without it, lets an operator restart either one
alone, and keeps a fault in a rule from taking the game down with it.

## Crates

- **`openfilter-wire`** (BUILT). The frame: a 6-byte header (`size` u16 LE,
  `opcode` u16 LE, two security bytes) and up to 32,767 bytes of payload. A
  size with the top bit set marks an encrypted frame, which the filter cannot
  read and refuses. A `Frame` keeps the bytes exactly as they arrived,
  security bytes included, because the filter forwards and does not rewrite.
- **`openfilter-core`** (BUILT). The rules, with no sockets and no clock:
  - `gate`: who is let in (caps, connect rate, allow / deny, bans).
  - `accounts`: which logins are sent on (account bans, accounts tied to
    addresses, logins per account and per address, wrong passwords).
  - `chat`: which chat lines are sent on (mutes, blocked words, length) and
    which are kept for the chat log.
  - `gm`: which GM console lines are sent on (accounts, blocked commands,
    accounts held to a list).
  - `policy`: the limits, as data.
  - `guard`: one connection's state; given a frame and the time, it returns a
    verdict (forward, ignore, drop, disconnect, reply).
  - `inspect`: the trait other filters' rules implement.
  - `truesro`: the pre-login messages the filter understands (login, login
    result, theme, packs).
  - `event`: what is reported.
- **`openfilter-proxy`** (BUILT). Tokio. A `Hub` holds the gate, the policy,
  the sessions, the counters and the events; `serve` runs a listener.
- **`openfilter`** (BUILT). The program: TOML configuration, the REST API and
  the panel (axum), the pack host, the events file.

Time is an argument to every rule (DECIDED), so a rate limit or a timeout is
tested with exact numbers instead of sleeps.

## One connection

1. **Accept.** The gate decides from the address alone: deny list and block
   list files (held as sorted ranges, so a long list costs a binary search),
   ban, capacity, per-address cap, connect rate. A refused connection is closed
   without a byte being read. Allow-listed addresses skip the per-address
   limits, the deny list and bans; they still count toward capacity.
2. **Read.** Bytes are assembled into frames. A header that announces a payload
   larger than allowed is refused at the header, before the payload is read.
3. **Decide**, in this order: session rates, largest payload, the pre-login
   opcode list and frame count, the opcode's own rule (action, rate, size),
   questions the filter answers itself, login tracking, then any added
   inspectors.
4. **A login** that passed those is put to the account rules before it is
   sent on: is the account banned, may it log in from this address, is the
   filter in maintenance and the account not staff, is it already logged in on as many connections as allowed, has the address as
   many accounts as allowed. A refused login is not forwarded: the filter
   answers it as TrueSRO's server answers the same outcome, so the client
   shows its own message, and ends the connection (BUILT).
5. **Forward.** The server is connected to only when the first frame is to be
   forwarded (DECIDED): a connection that only asks a pre-login question the
   filter answers, or that is refused, never costs the server a socket.
6. **Server frames** are forwarded unchanged and counted. The login result is
   read to learn that the connection is now logged in, or that the server
   refused a wrong password: those are counted per address, and an address
   that reaches the configured limit is banned.

The account rules know an account by the name in its login and nothing else
(DECIDED): the filter has no access to the server's account store, so a ban
placed here is the filter's own and holds only for clients that come through
it.

A violation is counted, reported as an event, and counts as strikes. Enough
strikes inside the window end the connection and, if configured, ban the
address. When other accounts are logged in from that address (a household, an
internet cafe, a carrier's shared address), the ban goes to the account the
connection is logged in as instead, and a connection that has not logged in is
only ended (BUILT, v0.3.8).

## Answering at the edge

TrueSRO's client asks two things before login that depend on the server's
branding, not on its state: the front-end theme and the list of asset packs.
When the filter is configured with a theme or a pack folder it answers those
itself (BUILT), in TrueSRO's own formats, and the server is not asked. As the
server does, it answers each once per connection and ends a connection that
asked without being logged in.

## Reload

`POST /api/v1/reload` reads the file again. The gate, session limits, strikes,
account rules, opcode rules and theme take effect at once, for open
connections too (a login the old account rules allowed stays logged in). Listener
addresses, the admin section, the pack set and the state folder need a restart,
and the answer says which of those differ (BUILT). A file with a mistake
changes nothing.

## What the filter cannot see

- **Encrypted or retail-framed streams.** TrueSRO also has listeners that
  speak the original client's handshake. The filter does not implement that
  handshake, so it cannot read those frames (OPEN whether it should). An
  `opaque` listener relays such a stream unread and applies only the gate
  (BUILT).
- **TLS to the game server.** If the game port itself uses TLS, the filter
  would have to terminate it. Not built (PROPOSED).
- **The game's meaning.** Beyond the pre-login messages, the filter knows
  opcodes and sizes, not what a frame means. Rules that need meaning are added
  as inspectors as TrueSRO's protocol documents cover them.

## What only the server can do

A character's level, a notice on every screen, a ban that holds however the
player connects: these are the game server's. With `[control]` the filter
passes an operator's request on to TrueSRO's control API (`control` in the
`openfilter` crate) and keeps no copy of what the server holds (BUILT). The
filter still writes nothing into a game stream.

## Shared links to the server

With `shared_links` on a listener whose server is behind a Unix socket, the
filter keeps that many connections to the server and carries every player's
stream over one of them (BUILT, off by default; `link.rs`). The protocol is
TrueSRO's, `docs/protocol/proxy_link.md` in its repository. Each player has a
window of 256 KB in each direction, so a slow client stops only its own stream.
Bytes are forwarded exactly as read; only the wrapping between the filter and
the server differs, and the server's end takes it off again.

## The server sees the filter's address

Behind any proxy, the server sees the proxy's address for every player. The
server's own per-address features (accounts per address, address in its logs)
then see one address. To prevent that the filter sends a PROXY protocol v2
header carrying the player's address (BUILT, `proxy_header`, off by default),
and TrueSRO's gateway reads it from the addresses its `-proxy-trusted` setting
names (BUILT in TrueSRO, round 901). The two are switched on together; see
`TRUESRO_INTEGRATION.md`. Without them, apply per-address limits in the filter
(`[gate] max_per_ip`), which always sees the real address.
