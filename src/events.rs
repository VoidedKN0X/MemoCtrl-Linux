// SPDX-License-Identifier: GPL-3.0-only
//! Changes that screens follow (Android's flows): the memos on the phone, the signed-in session, the
//! sync status and the server's live events. Sent from any thread, delivered on the GTK main loop.

use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Event {
    /// Memos or attachments on the phone changed.
    Db,
    /// The accounts or the active session changed.
    Session,
    /// The sync status (syncing, waiting changes, last error) changed.
    Sync,
    /// A text written on another device became a second memo.
    Second,
    /// The server said something changed (live updates).
    Live,
    /// The memo ZIP export or import moved on.
    Zip,
}

static TX: OnceLock<async_channel::Sender<Event>> = OnceLock::new();
static RX: OnceLock<async_channel::Receiver<Event>> = OnceLock::new();

fn init() -> &'static async_channel::Sender<Event> {
    TX.get_or_init(|| {
        let (tx, rx) = async_channel::unbounded();
        let _ = RX.set(rx);
        tx
    })
}

pub fn send(e: Event) {
    let _ = init().try_send(e);
}

/// The receiving end, for the main loop (see ui::window).
pub fn receiver() -> async_channel::Receiver<Event> {
    init();
    RX.get().unwrap().clone()
}
