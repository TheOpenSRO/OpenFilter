//! The seam for rules that are not built in.
//!
//! An [`Inspector`] sees every frame of one connection after the built-in
//! rules have let it through, and may drop it or end the connection. Another
//! filter's logic (a game rule, an exploit signature, a rule that follows an
//! exchange across several packets) is written as an inspector and added to
//! the proxy when it is built; it needs no change to this crate.
//!
//! One inspector is made per connection by an [`InspectorFactory`], so an
//! inspector keeps its per-connection state in itself and needs no locking.

use std::net::IpAddr;

use openfilter_wire::Frame;

/// What an inspector knows about the connection a frame belongs to.
#[derive(Clone, Copy, Debug)]
pub struct SessionView<'a> {
    /// The filter's own number for the connection.
    pub id: u64,
    /// The client's address.
    pub ip: IpAddr,
    /// Whether the server has accepted a login on this connection.
    pub authenticated: bool,
    /// The account's user name, once the server has accepted its login.
    pub username: Option<&'a str>,
}

/// An inspector's decision about one client frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Let it through (to the next inspector, then to the server).
    Forward,
    /// Discard the frame; the connection stays open.
    Drop,
    /// Discard the frame and end the connection.
    Disconnect,
}

/// One connection's instance of an added rule.
pub trait Inspector: Send {
    /// A short, fixed name: it is what events and counters call a violation
    /// this inspector reports.
    fn name(&self) -> &'static str;

    /// A frame from the client, which the built-in rules have let through.
    /// The first inspector that does not answer [`Decision::Forward`] decides.
    fn on_client_frame(
        &mut self,
        session: &SessionView<'_>,
        frame: &Frame,
        now_ms: u64,
    ) -> Decision {
        let _ = (session, frame, now_ms);
        Decision::Forward
    }

    /// A frame from the server, on its way to the client. Server frames are
    /// observed, not decided on.
    fn on_server_frame(&mut self, session: &SessionView<'_>, frame: &Frame, now_ms: u64) {
        let _ = (session, frame, now_ms);
    }
}

/// Makes one [`Inspector`] for each connection.
pub trait InspectorFactory: Send + Sync {
    /// The inspector for a new connection from `ip`.
    fn create(&self, ip: IpAddr) -> Box<dyn Inspector>;
}

impl<F> InspectorFactory for F
where
    F: Fn(IpAddr) -> Box<dyn Inspector> + Send + Sync,
{
    fn create(&self, ip: IpAddr) -> Box<dyn Inspector> {
        self(ip)
    }
}
