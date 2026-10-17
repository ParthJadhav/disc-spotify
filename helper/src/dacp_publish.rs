// SPDX-License-Identifier: GPL-3.0-or-later
//! Dedicated subprocess: libdbus connection setup cannot stall PCM or worker Drop.
use super::{SERVICE, diagnostic};
use dbus::{
    Message, Path,
    blocking::{BlockingSender, Connection},
    channel::{Channel, MatchingReceiver},
    message::MatchRule,
};
use std::{
    io::{self, Write},
    time::{Duration, Instant},
    sync::{Arc, atomic::{AtomicI32, AtomicBool, Ordering}},
};

const AVAHI: &str = "org.freedesktop.Avahi";
const GROUP: &str = "org.freedesktop.Avahi.EntryGroup";
const TIMEOUT: Duration = Duration::from_secs(1);

fn service(owner: &str, path: &Path<'_>, interface: i32, port: u16) -> Message {
    Message::new_method_call(owner, path, GROUP, "AddService")
        .unwrap()
        // wlan0 only, AVAHI_PROTO_INET=0, no custom host/address records.
        .append3(interface, 0i32, 0u32)
        .append3(SERVICE, "_dacp._tcp", "local")
        .append3("", port, Vec::<Vec<u8>>::new())
}

pub(crate) fn run(port: u16) -> io::Result<()> {
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let interface = unsafe { libc::if_nametoindex(c"wlan0".as_ptr()) };
        if interface == 0 || interface > i32::MAX as u32 {
            return Err("interface unavailable".into());
        }
        // Fixed stock bus; do not consult DBUS_SYSTEM_BUS_ADDRESS from the environment.
        let mut channel = Channel::open_private("unix:path=/var/run/dbus/system_bus_socket")?;
        channel.register()?;
        let connection = Connection::from(channel);
        let bus = connection.with_proxy("org.freedesktop.DBus", "/org/freedesktop/DBus", TIMEOUT);
        let (owner,): (String,) =
            bus.method_call("org.freedesktop.DBus", "GetNameOwner", (AVAHI,))?;
        // Bind the unique daemon owner: a replacement must never inherit our group path.
        let server = connection.with_proxy(&owner, "/", TIMEOUT);
        let (path,): (Path<'static>,) =
            server.method_call("org.freedesktop.Avahi.Server", "EntryGroupNew", ())?;
        connection
            .send_with_reply_and_block(service(&owner, &path, interface as i32, port), TIMEOUT)?;
        let state = Arc::new(AtomicI32::new(-1));
        let observed = state.clone();
        connection.add_match(MatchRule::new_signal(GROUP, "StateChanged").with_sender(owner.clone()).with_path(path.clone()),
            move |(value, _error): (i32, String), _, _| { observed.store(value, Ordering::Release); true })?;
        let lost = Arc::new(AtomicBool::new(false));
        let changed = lost.clone();
        let rule=MatchRule::new_signal("org.freedesktop.DBus", "NameOwnerChanged").with_sender("org.freedesktop.DBus");
        // dbus-rs MatchRule cannot express argument filters; install the bus
        // subscription explicitly so unrelated owner changes never wake us.
        connection.add_match_no_cb(&format!("{},arg0='{}'",rule.match_str(),AVAHI))?;
        connection.start_receive(rule,Box::new(move |message,_| {
            if message.read3::<String,String,String>().is_ok_and(|(name,_,_)|name==AVAHI) {
                changed.store(true,Ordering::Release);
            }
            true
        }));
        let group = connection.with_proxy(&owner, path, TIMEOUT);
        group.method_call::<(), _, _, _>(GROUP, "Commit", ())?;
        let end = Instant::now() + Duration::from_secs(5);
        let mut ready = false;
        let (initial,): (i32,) = group.method_call(GROUP, "GetState", ())?;
        state.store(initial, Ordering::Release);
        // Consume registration transitions queued before the GetState reply,
        // so an old REGISTERING signal cannot revoke a newer ESTABLISHED snapshot.
        while connection.process(Duration::ZERO)? {}
        loop {
            if lost.load(Ordering::Acquire) { return Err("publication lost".into()); }
            match state.load(Ordering::Acquire) {
                2 => {
                    if !ready {
                        io::stdout().write_all(b"R")?;
                        io::stdout().flush()?;
                        ready = true;
                        diagnostic("publish", "established", interface as i32);
                    }
                }
                0 | 1 if !ready && Instant::now() < end => (),
                _ => return Err("publication lost".into()),
            }
            let wait = if ready { Duration::from_secs(3600) } else { end.saturating_duration_since(Instant::now()) };
            connection.process(wait)?;
        }
    })();
    result.map_err(|_| {
        diagnostic("publish", "unavailable", 0);
        io::Error::other("DACP publication unavailable")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn add_service_is_ipv4_interface_scoped_and_has_no_address_record() {
        let message = service(
            ":1.7",
            &Path::new("/Client1/EntryGroup1").unwrap(),
            3,
            36514,
        );
        let (interface, protocol, flags, name, kind, domain, host, port, txt): (
            i32,
            i32,
            u32,
            String,
            String,
            String,
            String,
            u16,
            Vec<Vec<u8>>,
        ) = dbus::arg::ReadAll::read(&mut message.iter_init()).unwrap();
        assert_eq!((interface, protocol, flags, port), (3, 0, 0, 36514));
        assert_eq!(
            (name.as_str(), kind.as_str(), domain.as_str(), host.as_str()),
            (SERVICE, "_dacp._tcp", "local", "")
        );
        assert!(txt.is_empty());
        assert_eq!(message.destination().unwrap(), ":1.7");
        assert_eq!(message.member().unwrap(), "AddService");
    }
}
