//! The clipboard under X11 through XFixes: the X server sends an event when another program
//! takes the clipboard over, and Haul then asks that program for the text. Also through
//! Xwayland, where a Wayland desktop (GNOME) offers no data-control.

use x11rb::connection::Connection;
use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, Timestamp, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::{COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, NONE};

use super::links::MAX_TEXT;
use super::read::{pick_type, SECRET_HINT, TEXT_TYPES};
use super::{wanted, Sink};

/// What Haul asked the clipboard's owner for last.
enum Asked {
    Nothing,
    Targets(Timestamp),
    Text,
}

struct Atoms {
    clipboard: Atom,
    targets: Atom,
    incr: Atom,
    /// Where the owner puts its answer, on Haul's own window.
    property: Atom,
    /// `TEXT_TYPES` and the password hint, by name.
    named: Vec<(Atom, &'static str)>,
}

fn intern(conn: &RustConnection, name: &str) -> Result<Atom, String> {
    conn.intern_atom(false, name.as_bytes())
        .map_err(|e| e.to_string())?
        .reply()
        .map(|r| r.atom)
        .map_err(|e| e.to_string())
}

/// Follows the clipboard until the X server goes away; `Err` at once when there is none or
/// it lacks XFixes.
pub fn watch(tx: &Sink, ready: &dyn Fn()) -> Result<(), String> {
    let err = |e: &dyn std::fmt::Display| e.to_string();
    let (conn, screen) = x11rb::connect(None).map_err(|e| err(&e))?;
    conn.xfixes_query_version(5, 0)
        .map_err(|e| err(&e))?
        .reply()
        .map_err(|e| err(&e))?;
    let root = conn.setup().roots[screen].root;
    let window = conn.generate_id().map_err(|e| err(&e))?;
    conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        window,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        COPY_FROM_PARENT,
        &CreateWindowAux::new(),
    )
    .map_err(|e| err(&e))?;
    let mut named = Vec::new();
    for name in TEXT_TYPES.iter().copied().chain([SECRET_HINT]) {
        named.push((intern(&conn, name)?, name));
    }
    let atoms = Atoms {
        clipboard: intern(&conn, "CLIPBOARD")?,
        targets: intern(&conn, "TARGETS")?,
        incr: intern(&conn, "INCR")?,
        property: intern(&conn, "HAUL_CLIPBOARD")?,
        named,
    };
    conn.xfixes_select_selection_input(
        window,
        atoms.clipboard,
        SelectionEventMask::SET_SELECTION_OWNER,
    )
    .map_err(|e| err(&e))?;
    conn.flush().map_err(|e| err(&e))?;
    ready();
    let mut asked = Asked::Nothing;
    loop {
        let Ok(event) = conn.wait_for_event() else {
            return Ok(()); // the X server closed
        };
        if let Err(e) = step(&conn, window, &atoms, &mut asked, &event, tx) {
            tracing::debug!("clipboard: X11: {e}");
            asked = Asked::Nothing;
        }
    }
}

/// One event: a new owner is asked for its types, then for the text in the best of them.
fn step(
    conn: &RustConnection,
    window: u32,
    atoms: &Atoms,
    asked: &mut Asked,
    event: &Event,
    tx: &Sink,
) -> Result<(), String> {
    let err = |e: &dyn std::fmt::Display| e.to_string();
    match event {
        Event::XfixesSelectionNotify(ev) if ev.selection == atoms.clipboard => {
            if ev.owner == NONE || !wanted() {
                return Ok(());
            }
            conn.convert_selection(
                window,
                atoms.clipboard,
                atoms.targets,
                atoms.property,
                ev.selection_timestamp,
            )
            .map_err(|e| err(&e))?;
            conn.flush().map_err(|e| err(&e))?;
            *asked = Asked::Targets(ev.selection_timestamp);
        }
        Event::SelectionNotify(ev) if ev.selection == atoms.clipboard => {
            let was = std::mem::replace(asked, Asked::Nothing);
            if ev.property == NONE {
                return Ok(());
            }
            let words = u32::try_from(MAX_TEXT / 4 + 1).unwrap_or(u32::MAX);
            let reply = conn
                .get_property(true, window, atoms.property, AtomEnum::ANY, 0, words)
                .map_err(|e| err(&e))?
                .reply()
                .map_err(|e| err(&e))?;
            match was {
                Asked::Targets(time) => {
                    let offered: Vec<String> = reply
                        .value32()
                        .into_iter()
                        .flatten()
                        .filter_map(|a| atoms.named.iter().find(|(n, _)| *n == a))
                        .map(|(_, name)| (*name).to_string())
                        .collect();
                    let Some(kind) = pick_type(&offered) else {
                        return Ok(());
                    };
                    let Some((target, _)) = atoms.named.iter().find(|(_, n)| *n == kind) else {
                        return Ok(());
                    };
                    conn.convert_selection(window, atoms.clipboard, *target, atoms.property, time)
                        .map_err(|e| err(&e))?;
                    conn.flush().map_err(|e| err(&e))?;
                    *asked = Asked::Text;
                }
                // INCR: sent in parts, only for copies far bigger than links
                Asked::Text if reply.type_ != atoms.incr && reply.bytes_after == 0 => {
                    if let Ok(text) = String::from_utf8(reply.value) {
                        let _ = tx.blocking_send(text);
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
    Ok(())
}
