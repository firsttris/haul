//! The clipboard under Wayland through data-control, the protocol clipboard managers use:
//! `ext-data-control-v1` where the desktop offers it, else `wlr-data-control-unstable-v1`.
//! Both send an event on each new copy, also to a program without a window. GNOME offers
//! neither; there the X11 watcher reads the clipboard through Xwayland.

use std::os::fd::AsFd;

use wayland_client::Connection;

use super::read::{from_pipe, pick_type};
use super::{wanted, Sink};

enum Failure {
    /// The desktop has no such protocol.
    Missing,
    Broken(String),
}

/// The two protocols differ only in their names: one body, written once.
macro_rules! data_control {
    () => {
        use std::collections::HashMap;

        use wayland_client::backend::ObjectId;
        use wayland_client::globals::{registry_queue_init, GlobalListContents};
        use wayland_client::protocol::{wl_registry, wl_seat::WlSeat};
        use wayland_client::{event_created_child, Connection, Dispatch, Proxy, QueueHandle};

        use super::{receive, Failure};
        use crate::desktop::clipboard::Sink;

        #[derive(Default)]
        pub(super) struct State {
            /// MIME types of each offer the compositor announced.
            types: HashMap<ObjectId, Vec<String>>,
            /// The latest selection event: `Some(None)` when the clipboard became empty.
            selection: Option<Option<Offer>>,
            finished: bool,
        }

        impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
            fn event(
                _: &mut Self,
                _: &wl_registry::WlRegistry,
                _: wl_registry::Event,
                _: &GlobalListContents,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }

        impl Dispatch<WlSeat, ()> for State {
            fn event(_: &mut Self, _: &WlSeat, _: <WlSeat as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }

        impl Dispatch<Manager, ()> for State {
            fn event(_: &mut Self, _: &Manager, _: manager::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }

        impl Dispatch<Device, ()> for State {
            fn event(
                state: &mut Self,
                _: &Device,
                event: device::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match event {
                    device::Event::DataOffer { id } => {
                        state.types.insert(id.id(), Vec::new());
                    }
                    device::Event::Selection { id } => {
                        if let Some(Some(older)) = state.selection.replace(id) {
                            state.types.remove(&older.id());
                            older.destroy();
                        }
                    }
                    device::Event::PrimarySelection { id: Some(offer) } => {
                        state.types.remove(&offer.id());
                        offer.destroy();
                    }
                    device::Event::Finished => state.finished = true,
                    _ => {}
                }
            }

            event_created_child!(State, Device, [device::EVT_DATA_OFFER_OPCODE => (Offer, ())]);
        }

        impl Dispatch<Offer, ()> for State {
            fn event(
                state: &mut Self,
                offer: &Offer,
                event: offer::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let offer::Event::Offer { mime_type } = event {
                    if let Some(types) = state.types.get_mut(&offer.id()) {
                        types.push(mime_type);
                    }
                }
            }
        }

        /// Follows the clipboard until the compositor ends the device or the connection.
        pub(super) fn run(conn: &Connection, tx: &Sink, ready: &dyn Fn()) -> Result<(), Failure> {
            let broken = |e: &dyn std::fmt::Display| Failure::Broken(e.to_string());
            let (globals, mut queue) = registry_queue_init::<State>(conn).map_err(|e| broken(&e))?;
            let qh = queue.handle();
            let manager: Manager = globals.bind(&qh, VERSIONS, ()).map_err(|_| Failure::Missing)?;
            let seat: WlSeat = globals.bind(&qh, 1..=1, ()).map_err(|e| broken(&e))?;
            let _device = manager.get_data_device(&seat, &qh, ());
            ready();
            let mut state = State::default();
            // The first selection is what was copied before Haul started: not taken.
            let mut first = true;
            while !state.finished {
                queue.blocking_dispatch(&mut state).map_err(|e| broken(&e))?;
                let Some(selection) = state.selection.take() else { continue };
                let Some(offer) = selection else {
                    first = false;
                    continue;
                };
                let types = state.types.remove(&offer.id()).unwrap_or_default();
                if !std::mem::take(&mut first) {
                    receive(conn, tx, &types, |t, fd| offer.receive(t, fd));
                }
                offer.destroy();
            }
            Ok(())
        }
    };
}

mod ext {
    use wayland_protocols::ext::data_control::v1::client::{
        ext_data_control_device_v1::{self as device, ExtDataControlDeviceV1 as Device},
        ext_data_control_manager_v1::{self as manager, ExtDataControlManagerV1 as Manager},
        ext_data_control_offer_v1::{self as offer, ExtDataControlOfferV1 as Offer},
    };
    const VERSIONS: std::ops::RangeInclusive<u32> = 1..=1;
    data_control!();
}

mod wlr {
    use wayland_protocols_wlr::data_control::v1::client::{
        zwlr_data_control_device_v1::{self as device, ZwlrDataControlDeviceV1 as Device},
        zwlr_data_control_manager_v1::{self as manager, ZwlrDataControlManagerV1 as Manager},
        zwlr_data_control_offer_v1::{self as offer, ZwlrDataControlOfferV1 as Offer},
    };
    const VERSIONS: std::ops::RangeInclusive<u32> = 1..=2;
    data_control!();
}

/// Fetches one copy of a text type and hands it on; a copy of anything else, one marked as a
/// password, or any copy while the setting is off is not read.
fn receive(
    conn: &Connection,
    tx: &Sink,
    types: &[String],
    ask: impl FnOnce(String, std::os::fd::BorrowedFd<'_>),
) {
    if !wanted() {
        return;
    }
    let Some(kind) = pick_type(types) else { return };
    let Ok((reader, writer)) = std::io::pipe() else {
        return;
    };
    ask(kind.to_string(), writer.as_fd());
    // Our end must close, or the reader never sees the end of the text
    drop(writer);
    if conn.flush().is_err() {
        return;
    }
    if let Some(text) = from_pipe(reader) {
        let _ = tx.blocking_send(text);
    }
}

/// Follows the clipboard through data-control; `Err` at once when the desktop has none, or
/// later when the connection fails. `Ok` when the compositor ends it.
pub fn watch(tx: &Sink, ready: &dyn Fn()) -> Result<(), String> {
    let conn = Connection::connect_to_env().map_err(|e| e.to_string())?;
    let result = match ext::run(&conn, tx, ready) {
        Err(Failure::Missing) => wlr::run(&conn, tx, ready),
        other => other,
    };
    result.map_err(|e| match e {
        Failure::Missing => "no data-control protocol (GNOME, Weston)".to_string(),
        Failure::Broken(e) => e,
    })
}
