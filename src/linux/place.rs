//! Where this PC is, as GeoClue tells it.
use std::time::{Duration, Instant};
use zbus::blocking::{Connection, Proxy, proxy::Builder};
use zbus::proxy::CacheProperties;
use zbus::zvariant::OwnedObjectPath;

const SERVICE: &str = "org.freedesktop.GeoClue2";
/// As precise as can be.
const EXACT: u32 = 8;

fn proxy<'a>(bus: &Connection, path: String, interface: &'a str) -> zbus::Result<Proxy<'a>> {
    Builder::new(bus)
        .destination(SERVICE)?
        .path(path)?
        .interface(interface)?
        .cache_properties(CacheProperties::No)
        .build()
}

/// North, east, and within how many metres.
pub fn locate() -> zbus::Result<Option<(f64, f64, f64)>> {
    let bus = Connection::system()?;
    let manager = proxy(
        &bus,
        "/org/freedesktop/GeoClue2/Manager".into(),
        "org.freedesktop.GeoClue2.Manager",
    )?;
    let path: OwnedObjectPath = manager.call("GetClient", &())?;
    let client = proxy(&bus, path.to_string(), "org.freedesktop.GeoClue2.Client")?;
    client.set_property("DesktopId", "walrust")?;
    client.set_property("RequestedAccuracyLevel", EXACT)?;
    client.call::<_, _, ()>("Start", &())?;
    let asked = Instant::now();
    let found = loop {
        let at: OwnedObjectPath = client.get_property("Location")?;
        if at.as_str() != "/" {
            break Some(at);
        }
        if asked.elapsed() > Duration::from_secs(15) {
            break None;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let place = found.map(|at| {
        let at = proxy(&bus, at.to_string(), "org.freedesktop.GeoClue2.Location")?;
        zbus::Result::Ok((
            at.get_property("Latitude")?,
            at.get_property("Longitude")?,
            at.get_property("Accuracy")?,
        ))
    });
    let _ = client.call::<_, _, ()>("Stop", &());
    place.transpose()
}
