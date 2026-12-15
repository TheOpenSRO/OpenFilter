# Building on OpenFilter

OpenFilter is meant to be a platform: another filter, a panel, a bot or a
server's own rules should be able to build on it without forking it. There are
two ways today, and a third proposed.

## 1. Over the API (any language) — BUILT

A separate program uses the REST API (`API.md`): read sessions and counters,
follow `/events/stream`, place and lift bans, kick. That covers dashboards,
Discord bots, alerting, and automatic responses such as "ban an address that
caused ten violations on three accounts".

Give each integration its own token, `read` unless it must act, so its actions
are recorded under its name and it can be removed alone.

## 2. In process (Rust) — BUILT

A rule that must see every frame implements `Inspector` from `openfilter-core`
and is added to the hub. One inspector is made per connection, so it keeps its
state in itself with no locking.

```rust
use std::net::IpAddr;
use std::sync::Arc;

use openfilter_core::inspect::{Decision, Inspector, InspectorFactory, SessionView};
use openfilter_wire::Frame;

/// Refuses an opcode until the connection has logged in and sent ten frames.
struct Warmup {
    seen: u32,
}

impl Inspector for Warmup {
    fn name(&self) -> &'static str {
        "warmup"
    }

    fn on_client_frame(&mut self, session: &SessionView<'_>, frame: &Frame, _now_ms: u64) -> Decision {
        self.seen += 1;
        if frame.opcode() == 0x7021 && (!session.authenticated || self.seen < 10) {
            return Decision::Drop;
        }
        Decision::Forward
    }
}

fn add(hub: &openfilter_proxy::Hub) {
    let factory: Arc<dyn InspectorFactory> =
        Arc::new(|_ip: IpAddr| Box::new(Warmup { seen: 0 }) as Box<dyn Inspector>);
    hub.add_inspector(factory);
}
```

What an inspector gets and may do:

- It sees a client frame only after the built-in rules have let it through, and
  answers `Forward`, `Drop` or `Disconnect`. The first inspector that does not
  forward decides.
- A refusal is reported as a `violation` event with `reason: "inspector"` and
  the inspector's name, counts as a strike, and appears in the counters.
- It sees server frames too, but only to observe them.
- It is given the time (`now_ms`); it should not read a clock, so it can be
  tested with exact times.
- It cannot change a frame. OpenFilter forwards bytes as they were read
  (DECIDED): a filter that rewrites traffic becomes a second implementation of
  the protocol, which is where filters have gone wrong before.

To ship such rules, build your own binary on `openfilter-proxy` (make a `Hub`,
add inspectors, call `serve`), or propose them here. The `openfilter` program
does not load inspectors at run time yet.

## 3. Sandboxed plugins — PROPOSED

Loading rules at run time from WebAssembly modules, so an operator can add a
third party's rule without trusting it with the process. Not built; the
`Inspector` interface is kept small so that it can be offered across that
boundary unchanged.

## Library use

`openfilter-core` does no I/O. Its gate, policy and guard can be embedded in a
different proxy, a test harness or a traffic analyser. `openfilter-wire` is the
frame codec alone.

## What to rely on

- The REST API's version-1 promise is in `API.md`.
- The crates are at version 0.0.x: their Rust interfaces may still change
  between releases, and changes will be noted.
- The configuration refuses unknown keys, so a key that is renamed fails
  loudly instead of being ignored.
