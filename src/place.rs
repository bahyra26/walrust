//! Places on the map: where this PC is, and links people paste.
use crate::model::Place;

fn degrees(millionths: i32) -> f64 {
    f64::from(millionths) / 1e6
}

/// `None` for what is nowhere on earth.
pub fn at(north: f64, east: f64) -> Option<Place> {
    let real = north.abs() <= 90. && east.abs() <= 180.;
    real.then(|| Place {
        north: (north * 1e6).round() as i32,
        east: (east * 1e6).round() as i32,
    })
}

pub fn north_east(place: Place) -> (f64, f64) {
    (degrees(place.north), degrees(place.east))
}

/// Opened in the browser when the user clicks a place. Until then no map is asked for.
pub fn link(place: Place) -> String {
    let (north, east) = north_east(place);
    format!("https://www.google.com/maps?q={north:.6},{east:.6}")
}

fn pair(text: &str) -> Option<Place> {
    let (north, rest) = text.split_once(',')?;
    let is_number = |c: char| c.is_ascii_digit() || c == '-' || c == '.';
    let rest = rest.trim_start_matches([' ', '+']);
    let end = rest.find(|c| !is_number(c)).unwrap_or(rest.len());
    at(north.trim().parse().ok()?, rest[..end].parse().ok()?)
}

/// Reads "-6.2, 106.8", or a link of Google Maps that holds such numbers.
pub fn read(text: &str) -> Option<Place> {
    let text = text.trim().replace("%2C", ",").replace("%2c", ",");
    if !text.contains("://") {
        return pair(&text);
    }
    // The place itself first; the middle of the map ("@") only if there is none.
    if let Some((_, rest)) = text.split_once("!3d")
        && let Some((north, rest)) = rest.split_once("!4d")
    {
        return pair(&format!("{north},{rest}"));
    }
    ["?q=", "&q=", "&query=", "?query=", "&ll=", "?ll=", "/@"]
        .iter()
        .find_map(|start| pair(text.split_once(start)?.1))
}

/// Where Windows thinks this PC is, and within how many metres. Asks the user the first
/// time, and waits.
#[cfg(windows)]
pub fn find() -> Option<(Place, u32)> {
    use windows::Devices::Geolocation::{GeolocationAccessStatus, Geolocator, PositionAccuracy};
    use windows::Foundation::TimeSpan;
    let locate = || {
        let allowed = Geolocator::RequestAccessAsync()?.join()?;
        if allowed != GeolocationAccessStatus::Allowed {
            return Ok(None);
        }
        let locator = Geolocator::new()?;
        locator.SetDesiredAccuracy(PositionAccuracy::High)?;
        let seconds = |s: i64| TimeSpan {
            Duration: s * 10_000_000,
        };
        let found = locator
            .GetGeopositionAsyncWithAgeAndTimeout(seconds(60), seconds(15))?
            .join()?
            .Coordinate()?;
        let point = found.Point()?.Position()?;
        windows::core::Result::Ok(Some((point.Latitude, point.Longitude, found.Accuracy()?)))
    };
    let (north, east, within) = locate().ok()??;
    Some((at(north, east)?, within.clamp(0., 1e6) as u32))
}

#[cfg(target_os = "linux")]
#[path = "linux/place.rs"]
mod linux;

/// Where GeoClue thinks this PC is, and within how many metres. Waits for the answer.
#[cfg(target_os = "linux")]
pub fn find() -> Option<(Place, u32)> {
    let (north, east, within) = linux::locate().ok()??;
    Some((at(north, east)?, within.clamp(0., 1e6) as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_read_from_numbers_and_links() {
        let monas = at(-6.175392, 106.827153);
        for text in [
            "-6.175392, 106.827153",
            " -6.175392,106.827153 ",
            "https://www.google.com/maps?q=-6.175392,106.827153",
            "https://maps.google.com/?q=-6.175392%2C106.827153&z=17",
            "https://www.google.com/maps/@-6.175392,106.827153,17z",
            "https://www.google.com/maps/place/Monas/@1,2,17z/data=!3m1!8m2!3d-6.175392!4d106.827153!16s",
        ] {
            assert_eq!(read(text), monas, "{text}");
        }
        for text in [
            "",
            "rumah",
            "91, 10",
            "1, 181",
            "https://a.id/x",
            "1",
            "NaN,1",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
        assert_eq!(read(&link(monas.unwrap())), monas);
    }
}
