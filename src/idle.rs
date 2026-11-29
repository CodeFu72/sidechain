//! Wayland's idle signal: true after `secs` with no mouse or keyboard, false when input returns.

use std::sync::mpsc::Sender;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notification_v1::{self, ExtIdleNotificationV1};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notifier_v1::ExtIdleNotifierV1;

struct Watcher {
    tx: Sender<bool>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Watcher {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_seat::WlSeat, ()> for Watcher {
    fn event(_: &mut Self, _: &wl_seat::WlSeat, _: wl_seat::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<ExtIdleNotifierV1, ()> for Watcher {
    fn event(_: &mut Self, _: &ExtIdleNotifierV1, _: <ExtIdleNotifierV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<ExtIdleNotificationV1, ()> for Watcher {
    fn event(state: &mut Self, _: &ExtIdleNotificationV1, event: ext_idle_notification_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            ext_idle_notification_v1::Event::Idled => drop(state.tx.send(true)),
            ext_idle_notification_v1::Event::Resumed => drop(state.tx.send(false)),
            _ => {}
        }
    }
}

fn run(secs: u32, tx: Sender<bool>) -> Result<(), String> {
    let conn = Connection::connect_to_env().map_err(|e| e.to_string())?;
    let (globals, mut queue) = registry_queue_init::<Watcher>(&conn).map_err(|e| e.to_string())?;
    let qh = queue.handle();
    let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=9, ()).map_err(|e| e.to_string())?;
    let notifier: ExtIdleNotifierV1 = globals.bind(&qh, 1..=2, ()).map_err(|e| e.to_string())?;
    // Version 2 counts real input only, so an app holding the screen awake doesn't hide idleness.
    let _note = if notifier.version() >= 2 {
        notifier.get_input_idle_notification(secs * 1000, &seat, &qh, ())
    } else {
        notifier.get_idle_notification(secs * 1000, &seat, &qh, ())
    };
    let mut state = Watcher { tx };
    loop {
        queue.blocking_dispatch(&mut state).map_err(|e| e.to_string())?;
    }
}

pub fn watch(secs: u32, tx: Sender<bool>) {
    std::thread::spawn(move || {
        if let Err(e) = run(secs, tx) {
            eprintln!("sidechain: idle watch stopped: {e}");
        }
    });
}
