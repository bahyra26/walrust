//! Maps from OpenStreetMap. Asked only while the user has the page for places open, for a
//! place they send, and for one they received when they click on "show map".
use crate::media;
use crate::model::{Picture, Place, Spot};
use crate::net::agent;
use crate::place;
use image::{Rgb, RgbImage, imageops};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

const TILE: u32 = 256;
pub const CLOSEST: u8 = 18;
pub const FARTHEST: u8 = 3;
/// Decoded tiles kept until Walrust ends, about 200 KB each.
const KEPT: usize = 60;
/// Side by side and below each other; more is never asked for at once.
const MOST: u32 = 6;
const TIMEOUT: Duration = Duration::from_secs(12);
/// How far away a place may be to be offered, in metres.
const NEAR: u32 = 250;

/// Of the map in a message, twice as large as it is shown.
const SMALL: (u32, u32) = (660, 340);
const SMALL_ZOOM: u8 = 16;

type Tile = (u8, u32, u32);

#[derive(Default)]
pub struct Maps(Mutex<HashMap<Tile, RgbImage>>);

/// Where a place is on the whole map, in pixels.
fn to_pixels(at: Place, zoom: u8) -> (f64, f64) {
    let (north, east) = place::north_east(at);
    // Nearer to the poles the map has nothing.
    let north = north.clamp(-85.05, 85.05).to_radians();
    let size = f64::from(TILE) * f64::from(1u32 << zoom);
    let down = (1. - north.tan().asinh() / PI) / 2.;
    ((east + 180.) / 360. * size, down * size)
}

fn from_pixels(x: f64, y: f64, zoom: u8) -> Option<Place> {
    let size = f64::from(TILE) * f64::from(1u32 << zoom);
    let north = (PI * (1. - 2. * y / size)).sinh().atan().to_degrees();
    place::at(north, x.rem_euclid(size) / size * 360. - 180.)
}

/// The place this many pixels to the right of another and below it.
pub fn moved(from: Place, zoom: u8, right: f64, down: f64) -> Place {
    let (x, y) = to_pixels(from, zoom);
    from_pixels(x + right, y + down, zoom).unwrap_or(from)
}

impl Maps {
    /// The map around a place. Parts that could not be loaded stay grey; `None` if that is
    /// all of them.
    pub fn draw(&self, middle: Place, zoom: u8, width: u32, height: u32) -> Option<Picture> {
        let zoom = zoom.clamp(FARTHEST, CLOSEST);
        let (width, height) = (width.clamp(1, 1000), height.clamp(1, 1000));
        let (x, y) = to_pixels(middle, zoom);
        let left = (x - f64::from(width) / 2.).round() as i64;
        let top = (y - f64::from(height) / 2.).round() as i64;
        let (tile, count) = (i64::from(TILE), 1i64 << zoom);
        let mut wanted = vec![];
        for row in top.div_euclid(tile)..=(top + i64::from(height) - 1).div_euclid(tile) {
            for column in left.div_euclid(tile)..=(left + i64::from(width) - 1).div_euclid(tile) {
                if (0..count).contains(&row) {
                    let id = (zoom, column.rem_euclid(count) as u32, row as u32);
                    wanted.push((id, column * tile - left, row * tile - top));
                }
            }
        }
        wanted.truncate((MOST * MOST) as usize);
        self.fetch(wanted.iter().map(|w| w.0).collect());
        let mut map = RgbImage::from_pixel(width, height, Rgb([216, 220, 218]));
        let tiles = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut any = false;
        for (id, x, y) in wanted {
            if let Some(tile) = tiles.get(&id) {
                imageops::replace(&mut map, tile, x, y);
                any = true;
            }
        }
        any.then(|| Picture {
            row: 0,
            width,
            height,
            rgb: map.into_raw(),
            preview: false,
            full: false,
        })
    }

    /// A small map to keep with a message, as a JPEG.
    pub fn small(&self, middle: Place) -> Option<Vec<u8>> {
        media::map_photo(self.draw(middle, SMALL_ZOOM, SMALL.0, SMALL.1)?)
    }

    /// Two at a time, as OpenStreetMap asks of apps.
    fn fetch(&self, wanted: HashSet<Tile>) {
        let missing: Vec<Tile> = {
            let mut tiles = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if tiles.len() > KEPT {
                tiles.retain(|id, _| wanted.contains(id));
            }
            let missing = wanted.into_iter().filter(|id| !tiles.contains_key(id));
            missing.collect()
        };
        std::thread::scope(|s| {
            for part in missing.chunks(missing.len().div_ceil(2).max(1)) {
                s.spawn(move || {
                    let agent = agent(0, TIMEOUT);
                    for id in part {
                        let Some(tile) = load(&agent, *id) else {
                            continue;
                        };
                        let mut tiles = self.0.lock().unwrap_or_else(PoisonError::into_inner);
                        tiles.insert(*id, tile);
                    }
                });
            }
        });
    }
}

fn load(agent: &ureq::Agent, (zoom, x, y): Tile) -> Option<RgbImage> {
    let url = format!("https://tile.openstreetmap.org/{zoom}/{x}/{y}.png");
    let mut answer = agent.get(&url).call().ok()?;
    let found = answer.status().as_u16() == 200;
    let bytes = answer.body_mut().with_config().limit(1 << 20);
    let bytes = found.then(|| bytes.read_to_vec().ok())??;
    let image = media::decode(std::io::Cursor::new(bytes)).ok()?.to_rgb8();
    (image.dimensions() == (TILE, TILE)).then_some(image)
}

fn text(answer: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Option<Value> {
    let mut answer = answer.ok()?;
    let found = answer.status().as_u16() == 200;
    let body = answer.body_mut().with_config().limit(1 << 20);
    let body = found.then(|| body.read_to_string().ok())??;
    serde_json::from_str(&body).ok()
}

/// Places with this name or address. `None` without internet.
pub fn search(words: &str) -> Option<Vec<Spot>> {
    let answer = agent(0, TIMEOUT)
        .get("https://nominatim.openstreetmap.org/search")
        .query("format", "jsonv2")
        .query("limit", "10")
        .query("q", words)
        .header("accept-language", "id,en")
        .call();
    Some(read_search(&text(answer)?))
}

fn read_search(found: &Value) -> Vec<Spot> {
    let degrees = |v: &Value| v.as_str()?.parse::<f64>().ok();
    let spot = |v: &Value| {
        let whole = v["display_name"].as_str()?;
        let (first, rest) = whole.split_once(", ").unwrap_or((whole, ""));
        let name = v["name"].as_str().filter(|n| !n.is_empty());
        Some(Spot {
            place: place::at(degrees(&v["lat"])?, degrees(&v["lon"])?)?,
            name: name.unwrap_or(first).into(),
            address: rest.into(),
        })
    };
    let all = found.as_array().into_iter().flatten();
    all.filter_map(spot).collect()
}

/// Shops, schools and the like around a place, the nearest first.
pub fn nearby(at: Place) -> Option<Vec<Spot>> {
    let (north, east) = place::north_east(at);
    let kinds = ["amenity", "shop", "tourism", "office", "leisure"];
    let kinds = kinds.map(|k| format!("nwr(around:{NEAR},{north:.5},{east:.5})[name][{k}];"));
    let query = format!("[out:json][timeout:10];({});out center 40;", kinds.concat());
    let answer = agent(0, TIMEOUT)
        .post("https://overpass-api.de/api/interpreter")
        .send_form([("data", query.as_str())]);
    Some(read_nearby(&text(answer)?, at))
}

fn read_nearby(found: &Value, at: Place) -> Vec<Spot> {
    let spot = |v: &Value| {
        let middle = if v["lat"].is_number() {
            v
        } else {
            &v["center"]
        };
        let tags = &v["tags"];
        let part = |name: &str| tags[name].as_str().unwrap_or_default();
        let street = format!("{} {}", part("addr:street"), part("addr:housenumber"));
        Some(Spot {
            place: place::at(middle["lat"].as_f64()?, middle["lon"].as_f64()?)?,
            name: tags["name"].as_str()?.into(),
            address: street.trim().into(),
        })
    };
    let all = found["elements"].as_array().into_iter().flatten();
    let mut spots: Vec<Spot> = all.filter_map(spot).collect();
    let (x, y) = to_pixels(at, CLOSEST);
    let away = |s: &Spot| {
        let (a, b) = to_pixels(s.place, CLOSEST);
        (a - x).hypot(b - y) as u64
    };
    spots.sort_by_key(away);
    let mut seen = HashSet::new();
    spots.retain(|s| seen.insert(s.name.clone()));
    spots.truncate(12);
    spots
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn places_are_found_again_on_the_map() {
        let monas = place::at(-6.175392, 106.827153).unwrap();
        // The tile that OpenStreetMap has it on.
        let (x, y) = to_pixels(monas, 15);
        assert_eq!(((x / 256.) as u32, (y / 256.) as u32), (26107, 16947));
        let there = moved(monas, 15, 120., -80.);
        assert!(there.east > monas.east && there.north > monas.north);
        let back = moved(there, 15, -120., 80.);
        let near = |a: i32, b: i32| (a - b).abs() < 5;
        assert!(near(back.north, monas.north) && near(back.east, monas.east));
        // Around the world, and not over the pole.
        let edge = place::at(0., 179.99).unwrap();
        assert!(moved(edge, 3, 100., 0.).east < 0);
        assert!(moved(edge, 3, 0., -99999.).north <= 90_000_000);
    }

    #[test]
    fn answers_are_read_and_the_nearest_comes_first() {
        let found = json!([
            {"lat": "-6.2", "lon": "106.8", "name": "", "display_name": "Jalan A, Jakarta"},
            {"lat": "x", "lon": "1", "display_name": "rusak"},
        ]);
        let spots = read_search(&found);
        assert_eq!(spots.len(), 1);
        assert_eq!(
            (&*spots[0].name, &*spots[0].address),
            ("Jalan A", "Jakarta")
        );
        let found = json!({"elements": [
            {"lat": -6.21, "lon": 106.8, "tags": {"name": "Jauh"}},
            {"center": {"lat": -6.2001, "lon": 106.8}, "tags": {"name": "Dekat"}},
            {"lat": -6.2002, "lon": 106.8, "tags": {"name": "Dekat"}},
            {"lat": 1, "lon": 1, "tags": {}},
        ]});
        let spots = read_nearby(&found, spots[0].place);
        let names: Vec<_> = spots.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Dekat", "Jauh"]);
        assert!(read_search(&Value::Null).is_empty());
    }

    #[test]
    #[ignore = "asks OpenStreetMap"]
    fn a_map_can_be_loaded() {
        let monas = place::at(-6.175392, 106.827153).unwrap();
        let map = Maps::default().draw(monas, 15, 400, 260).expect("a map");
        assert_eq!((map.width, map.height), (400, 260));
        assert!(!search("Monas Jakarta").expect("an answer").is_empty());
        assert!(!nearby(monas).expect("an answer").is_empty());
    }
}
