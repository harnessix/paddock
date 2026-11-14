//! Minimize and reopen in the main loop: a window that the guest
//! minimized stays in the list, marked minimized, so the host keeps its
//! window in the Dock and can bring it back; `app.reopen` reaches the app.

use super::*;

#[test]
fn a_window_minimized_in_the_guest_stays_and_comes_back() {
    let (a, b) = UnixStream::pair().unwrap();
    let (fake, st) = Fake::new();
    with_app(&st);
    let agent = start(fake, vec![a]);
    let mut host = Host::new(b);
    host.handshake();
    let req = host.send(Request::AppLaunch {
        path: "/System/Applications/TextEdit.app".into(),
        args: vec![],
        env: Default::default(),
    });
    assert!(matches!(host.reply(req), Outcome::Ok { .. }));
    let first = window_event(&mut host, |w| w.id == 1);
    assert!(!first.minimized);
    // The user clicks the minimize button of window 1 in the guest: the
    // window server lists it off screen, and Accessibility says that it
    // is minimized.
    {
        let mut s = st.lock().unwrap();
        let w = s.windows.remove(0);
        s.hidden.push(w);
        s.minimized.insert(1);
    }
    let ev = match host.until(|e| {
        matches!(e, Event::Windows(w) if w.changed.iter().any(|x| x.id == 1) || w.removed.contains(&1))
    }) {
        Event::Windows(w) => w,
        _ => unreachable!(),
    };
    assert!(!ev.removed.contains(&1), "the window still exists: {ev:?}");
    let w = ev.changed.iter().find(|x| x.id == 1).unwrap();
    assert!(w.minimized);
    assert!(!w.focused);
    assert_eq!(ev.order.last(), Some(&1), "behind the windows on screen");
    // The host restores it from the Dock: `window.raise` reaches the
    // window, which the agent still knows.
    let req = host.send(Request::WindowRaise { id: 1 });
    assert_eq!(host.reply(req), Outcome::Ok { data: None });
    assert!(st
        .lock()
        .unwrap()
        .ops
        .iter()
        .any(|(id, op)| *id == 1 && *op == WindowOp::Raise));
    {
        let mut s = st.lock().unwrap();
        let w = s.hidden.remove(0);
        s.windows.insert(0, w);
        s.minimized.remove(&1);
    }
    let back = window_event(&mut host, |w| w.id == 1 && !w.minimized);
    assert_eq!(back.title, "Untitled");
    // A window of the app off screen that is not minimized (closed and
    // kept by the app) is gone for the host.
    {
        let mut s = st.lock().unwrap();
        let w = s.windows.remove(1);
        s.hidden.push(w);
    }
    let gone = match host.until(|e| matches!(e, Event::Windows(w) if w.removed.contains(&2))) {
        Event::Windows(w) => w,
        _ => unreachable!(),
    };
    assert!(!gone.order.contains(&2));
    // The host takes a window out of the guest's full screen.
    let req = host.send(Request::WindowFullScreen { id: 1, on: false });
    assert_eq!(host.reply(req), Outcome::Ok { data: None });
    assert!(st
        .lock()
        .unwrap()
        .ops
        .iter()
        .any(|(id, op)| *id == 1 && *op == WindowOp::FullScreen(false)));
    // The app has no window that shows: the Dock asks it for one.
    let req = host.send(Request::AppReopen);
    assert_eq!(host.reply(req), Outcome::Ok { data: None });
    assert_eq!(st.lock().unwrap().reopens, vec![100]);
    let req = host.send(Request::AgentRestart);
    assert_eq!(host.reply(req), Outcome::Ok { data: None });
    assert_eq!(agent.join().unwrap(), 0);
}

#[test]
fn reopen_without_a_running_app_says_so() {
    let (a, b) = UnixStream::pair().unwrap();
    let (fake, st) = Fake::new();
    let agent = start(fake, vec![a]);
    let mut host = Host::new(b);
    host.handshake();
    let req = host.send(Request::AppReopen);
    assert!(matches!(
        host.reply(req),
        Outcome::Error {
            code: ErrorCode::NoSuchApp,
            ..
        }
    ));
    assert!(st.lock().unwrap().reopens.is_empty());
    let req = host.send(Request::AgentRestart);
    assert_eq!(host.reply(req), Outcome::Ok { data: None });
    assert_eq!(agent.join().unwrap(), 0);
}
