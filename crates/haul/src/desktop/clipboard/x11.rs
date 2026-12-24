//! The clipboard under X11 through XFixes: the X server sends an event when another program
//! takes the clipboard over, and Haul then asks that program for the text. Also through
//! Xwayland, where a Wayland desktop (GNOME) offers no data-control.

use x11rb::connection::Connection;
use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, SelectionNotifyEvent, Timestamp,
    WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::{COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, CURRENT_TIME, NONE};

use super::links::MAX_TEXT;
use super::read::{pick_type, SECRET_HINT, TEXT_TYPES};
use super::{wanted, Sink};

/// What Haul asked the clipboard's owner for last.
enum Asked {
    Nothing,
    Targets(Timestamp),
    Text(Atom, Timestamp),
}

impl Asked {
    /// Whether `ev` answers this request, not an older one: the owner changed in between (a
    /// clipboard manager takes each copy over at once), and its answers still arrive.
    fn answered_by(&self, ev: &SelectionNotifyEvent, targets: Atom) -> bool {
        let (target, time) = match *self {
            Asked::Nothing => return false,
            Asked::Targets(time) => (targets, time),
            Asked::Text(target, time) => (target, time),
        };
        ev.target == target && (ev.time == time || ev.time == CURRENT_TIME)
    }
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
    .map_err(|e| err(&e))?
    // Wait until the server has it: a copy made before that sends no event
    .check()
    .map_err(|e| err(&e))?;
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
            // An answer to an older request, of an owner that is gone: the newer one follows
            if !asked.answered_by(ev, atoms.targets) {
                return Ok(());
            }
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
                    *asked = Asked::Text(*target, time);
                }
                // INCR: sent in parts, only for copies far bigger than links
                Asked::Text(..) if reply.type_ != atoms.incr && reply.bytes_after == 0 => {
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

#[cfg(test)]
mod tests {
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use super::*;
    use x11rb::protocol::xproto::{
        EventMask, PropMode, SelectionRequestEvent, SELECTION_NOTIFY_EVENT,
    };
    use x11rb::wrapper::ConnectionExt as _;

    /// An X server of the test's own, on a display no desktop uses.
    struct Xvfb(Child);

    impl Drop for Xvfb {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn xvfb(display: &str) -> Option<(Xvfb, RustConnection)> {
        let child = Command::new("Xvfb")
            .args([display, "-screen", "0", "64x64x24", "-nolisten", "tcp"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let server = Xvfb(child);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if let Ok((conn, _)) = x11rb::connect(Some(display)) {
                return Some((server, conn));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }

    fn window(conn: &RustConnection) -> u32 {
        let root = conn.setup().roots[0].root;
        let w = conn.generate_id().unwrap();
        conn.create_window(
            COPY_DEPTH_FROM_PARENT,
            w,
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
        .unwrap();
        w
    }

    /// Answers a request as the owner of `text` does: its types, or the text.
    fn answer(conn: &RustConnection, req: &SelectionRequestEvent, text: &str) {
        let targets = intern(conn, "TARGETS").unwrap();
        let utf8 = intern(conn, "UTF8_STRING").unwrap();
        let (w, p) = (req.requestor, req.property);
        let property = if req.target == targets {
            conn.change_property32(PropMode::REPLACE, w, p, AtomEnum::ATOM, &[targets, utf8])
                .unwrap();
            p
        } else if req.target == utf8 {
            conn.change_property8(PropMode::REPLACE, w, p, utf8, text.as_bytes())
                .unwrap();
            p
        } else {
            NONE
        };
        let notify = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: req.time,
            requestor: w,
            selection: req.selection,
            target: req.target,
            property,
        };
        conn.send_event(false, w, EventMask::NO_EVENT, notify)
            .unwrap();
        conn.flush().unwrap();
    }

    /// A clipboard manager takes a copy over right after the program that made it (Klipper,
    /// GPaste, CopyQ): two owners in a row, before Haul got an answer. The copy still arrives.
    #[test]
    fn a_copy_taken_over_at_once_still_arrives() {
        let display = ":187";
        let Some((_server, owner)) = xvfb(display) else {
            eprintln!("skipped: no Xvfb");
            return;
        };
        std::env::set_var("DISPLAY", display);
        crate::desktop::clipboard::ENABLED.store(true, std::sync::atomic::Ordering::Relaxed);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = watch(&tx, &move || ready_tx.send(()).unwrap());
        });
        ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        // The program, then the clipboard manager
        let clipboard = intern(&owner, "CLIPBOARD").unwrap();
        for w in [window(&owner), window(&owner)] {
            owner
                .set_selection_owner(w, clipboard, CURRENT_TIME)
                .unwrap();
        }
        owner.flush().unwrap();

        let text = "https://rapidgator.net/file/abc/Film.rar";
        let start = Instant::now();
        let got = loop {
            if let Ok(got) = rx.try_recv() {
                break Some(got);
            }
            if start.elapsed() > Duration::from_secs(5) {
                break None;
            }
            match owner.poll_for_event() {
                Ok(Some(Event::SelectionRequest(req))) => answer(&owner, &req, text),
                Ok(Some(_)) => {}
                _ => std::thread::sleep(Duration::from_millis(10)),
            }
        };
        assert_eq!(got.as_deref(), Some(text));
    }
}
