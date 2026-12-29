//! What a page says about itself, for the card below a link that we send. Links that others
//! send are never looked up: their card came with the message.
use crate::media;
use crate::model::Preview;
use crate::net::agent;
use std::io::Read;
use std::net::{IpAddr, Ipv6Addr, ToSocketAddrs};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(8);
/// Pages tell this at their start.
const MOST_PAGE: u64 = 1 << 20;
const MOST_PICTURE: u64 = 6 << 20;
const REDIRECTS: usize = 5;

/// Asks the page itself. Waits for the answer; `None` if it says nothing.
pub fn look(url: &str) -> Option<Preview> {
    let (page, kind, body) = fetch(&secure(url)?, MOST_PAGE)?;
    if kind.starts_with("image/") {
        let whole = fetch(&page, MOST_PICTURE)?.2;
        let (picture, width, height) = media::card_photo(&whole)?;
        return Some(Preview {
            title: site(url).into(),
            url: url.into(),
            picture,
            width,
            height,
            ..Preview::default()
        });
    }
    let mut found = match tweet(&page) {
        Some(ask) => read_tweet(&fetch(&ask, MOST_PAGE)?.2)?,
        None if kind.contains("html") => read(&String::from_utf8_lossy(&body)),
        None => return None,
    };
    if found.title.is_empty() {
        return None;
    }
    let photo = std::mem::take(&mut found.url);
    if !photo.is_empty()
        && let Some(address) = join(&page, &photo).as_deref().and_then(secure)
        && let Some((_, _, photo)) = fetch(&address, MOST_PICTURE)
        && let Some((picture, width, height)) = media::card_photo(&photo)
    {
        (found.picture, found.width, found.height) = (picture, width, height);
    }
    found.url = url.into();
    Some(found)
}

/// "example.com" of an address, without what most of them start with.
pub fn site(url: &str) -> &str {
    let host = host(url).unwrap_or_default();
    host.strip_prefix("www.").unwrap_or(host)
}

/// The name in a web address. `None` with a port, a password or anything else unusual.
fn host(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?;
    let usual = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-');
    (host.contains('.') && host.chars().all(usual)).then_some(host)
}

/// The same address over an encrypted connection; others are not used.
fn secure(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    host(url)?;
    let rest = rest.split('#').next()?;
    Some(format!("https://{rest}"))
}

/// Not the router, this PC, or anything else a page could lead to inside a home.
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            let shared = a == 100 && (64..128).contains(&b);
            let special =
                a == 0 || a >= 224 || (a, b, c) == (192, 0, 0) || a == 198 && b & 254 == 18;
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_documentation()
                || shared
                || special)
        }
        IpAddr::V6(ip) => {
            let global = ip.segments()[0] & 0xe000 == 0x2000;
            // Ways to write an address of the older kind.
            let inside = match ip.segments() {
                [0x2002, a, b, ..] => Some(((a as u32) << 16 | b as u32).into()),
                _ => ip.to_ipv4_mapped(),
            };
            match inside {
                Some(old) => is_public(IpAddr::V4(old)),
                None => global && ip != Ipv6Addr::UNSPECIFIED,
            }
        }
    }
}

/// The address it came from in the end, its type, and at most `most` bytes of it.
fn fetch(url: &str, most: u64) -> Option<(String, String, Vec<u8>)> {
    let mut url = url.to_string();
    for _ in 0..=REDIRECTS {
        // shortcut: the connection looks the name up again and could get another address. A
        // machine at home would then still need the certificate of that name.
        let mut found = (host(&url)?, 443).to_socket_addrs().ok()?.peekable();
        found.peek()?;
        if !found.all(|a| is_public(a.ip())) {
            return None;
        }
        let answer = agent(0, TIMEOUT)
            .get(&url)
            .header("accept", "text/html,image/*;q=0.8,*/*;q=0.5")
            .call()
            .ok()?;
        let told = |name: &str| answer.headers().get(name)?.to_str().ok().map(String::from);
        match answer.status().as_u16() {
            200 => {
                let kind = told("content-type").unwrap_or_default().to_lowercase();
                let mut body = vec![];
                let mut reader = answer.into_body().into_reader().take(most);
                // What came before a break may be enough.
                let _ = reader.read_to_end(&mut body);
                return Some((url, kind, body));
            }
            301 | 302 | 303 | 307 | 308 => url = secure(&join(&url, &told("location")?)?)?,
            _ => return None,
        }
    }
    None
}

/// Where `to` leads from the page `from`.
fn join(from: &str, to: &str) -> Option<String> {
    let to = to.trim();
    if to.contains("://") {
        return Some(to.into());
    }
    if let Some(rest) = to.strip_prefix("//") {
        return Some(format!("https://{rest}"));
    }
    let root = format!("https://{}", host(from)?);
    if to.starts_with('/') {
        return Some(root + to);
    }
    let path = from.split(['?', '#']).next()?;
    let folder = path.get(root.len()..)?.rsplit_once('/').map_or("", |p| p.0);
    Some(format!("{root}{folder}/{to}"))
}

/// X shows its pages to browsers with scripts only, but tells what a post says here.
fn tweet(page: &str) -> Option<String> {
    let own = matches!(site(page), "x.com" | "twitter.com" | "mobile.twitter.com");
    let page = page.split(['?', '#']).next()?;
    (own && page.contains("/status/"))
        .then(|| format!("https://publish.twitter.com/oembed?omit_script=1&dnt=true&url={page}"))
}

fn read_tweet(body: &[u8]) -> Option<Preview> {
    let told: serde_json::Value = serde_json::from_slice(body).ok()?;
    let html = told["html"].as_str()?;
    let words = html.split_once("<p")?.1.split_once('>')?.1;
    let words = words.split("</p>").next()?.replace("<br>", "\n");
    let mut text = String::new();
    let mut inside = false;
    for c in words.chars() {
        match c {
            '<' => inside = true,
            '>' => inside = false,
            _ if !inside => text.push(c),
            _ => {}
        }
    }
    let author = told["author_name"].as_str()?;
    Some(Preview {
        title: tidy(&format!("{author} on X"), 200),
        text: tidy(&decoded(&text), 600),
        ..Preview::default()
    })
}

/// Reads the head of a page. The address of its picture is left in `url`.
fn read(html: &str) -> Preview {
    let (mut title, mut text, mut picture) = (
        [const { String::new() }; 3],
        [const { String::new() }; 3],
        [const { String::new() }; 2],
    );
    // The same letters at the same places, so that capitals do not matter.
    let lower = html.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find("<meta") {
        let start = from + at + 5;
        let (tag, length) = attributes(&html[start..]);
        from = start + length;
        let value = |name: &str| tag.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
        let (Some(name), Some(content)) = (value("property").or(value("name")), value("content"))
        else {
            continue;
        };
        let place = match name.to_ascii_lowercase().as_str() {
            "og:title" => &mut title[0],
            "twitter:title" => &mut title[1],
            "og:description" => &mut text[0],
            "twitter:description" => &mut text[1],
            "description" => &mut text[2],
            "og:image" | "og:image:url" | "og:image:secure_url" => &mut picture[0],
            "twitter:image" | "twitter:image:src" => &mut picture[1],
            _ => continue,
        };
        if place.is_empty() {
            *place = decoded(content);
        }
    }
    if let Some(at) = lower.find("<title") {
        let words = html[at..].split_once('>').map_or("", |p| p.1);
        title[2] = decoded(words.split('<').next().unwrap_or_default());
    }
    let first = |found: &[String], most| {
        let told = found.iter().map(|f| tidy(f, most)).find(|f| !f.is_empty());
        told.unwrap_or_default()
    };
    Preview {
        title: first(&title, 200),
        text: first(&text, 600),
        url: first(&picture, 2000),
        ..Preview::default()
    }
}

/// The attributes of a tag, with names in small letters, and where the tag ends.
fn attributes(tag: &str) -> (Vec<(String, String)>, usize) {
    let mut found = vec![];
    let mut rest = tag;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '=' | '>' | '/'));
        let Some(end) = end.filter(|_| !rest.starts_with('>')) else {
            return (found, tag.len() - rest.len());
        };
        let name = rest[..end].to_ascii_lowercase();
        rest = rest[end..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''));
            let inner = &after[quote.map_or(0, |_| 1)..];
            let end = match quote {
                Some(q) => inner.find(q),
                None => inner.find(|c: char| c.is_whitespace() || c == '>'),
            };
            let end = end.unwrap_or(inner.len());
            value = &inner[..end];
            rest = &inner[end..];
            rest = quote.and_then(|q| rest.strip_prefix(q)).unwrap_or(rest);
        } else if end == 0 {
            // Something odd: go on behind it.
            let mut letters = rest.chars();
            letters.next();
            rest = letters.as_str();
            continue;
        }
        found.push((name, value.into()));
    }
}

/// Letters that pages write as `&amp;` or `&#39;`.
fn decoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // Only the start is searched, or a page full of `&` would take very long.
        let end = rest.bytes().take(12).position(|b| b == b';');
        let letter = end.and_then(|end| {
            let name = &rest[1..end];
            let number = name
                .strip_prefix('#')
                .and_then(|n| match n.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => n.parse().ok(),
                });
            match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "mdash" => Some('—'),
                "ndash" => Some('–'),
                "hellip" => Some('…'),
                _ => number.and_then(char::from_u32),
            }
        });
        match (letter, end) {
            (Some(letter), Some(end)) => {
                out.push(letter);
                rest = &rest[end + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

/// One paragraph of at most `most` letters.
fn tidy(text: &str, most: usize) -> String {
    let visible = |c: &char| !c.is_control() || c.is_whitespace();
    let text: String = text.chars().filter(visible).collect();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_tell_their_title_words_and_picture() {
        let page = r#"<!doctype html><HTML><head><title>Lain &amp; lagi</title>
            <META content='Resep &quot;soto&quot; &#8211; mudah' property='og:title'/>
            <meta name=description content="Cadangan">
            <meta property="og:description" content="Kuah &#x1F35C;
               dan nasi">
            <meta property=og:image content=/foto/soto.jpg>
            <meta property="og:title" content="kedua"></head>"#;
        let found = read(page);
        assert_eq!(found.title, "Resep \"soto\" – mudah");
        assert_eq!(found.text, "Kuah 🍜 dan nasi");
        assert_eq!(found.url, "/foto/soto.jpg");
        assert_eq!(read("<title>Hanya & ini</title>").title, "Hanya & ini");
        // Broken pages end, too, and letters of more than one byte are not cut.
        for odd in [
            "<meta",
            "<meta =",
            "<meta a='",
            "<meta é=é content=\"",
            "<title",
            "&#xffffffff;",
            "<meta \"é\">",
        ] {
            read(odd);
            decoded(odd);
        }
        assert_eq!(tidy(&"é".repeat(9), 4), "éééé…");
    }

    #[test]
    fn posts_on_x_are_asked_for_elsewhere() {
        let ask = tweet("https://x.com/a/status/12?s=20").unwrap();
        assert!(ask.ends_with("url=https://x.com/a/status/12"));
        assert_eq!(tweet("https://x.com/a"), None);
        assert_eq!(tweet("https://contohx.com/a/status/1"), None);
        let told = br#"{"author_name":"Rani","html":"<blockquote class=\"t\"><p lang=\"id\">Halo &amp; hai<br>lagi <a href=\"x\">#satu</a></p>&mdash; x</blockquote>"}"#;
        let found = read_tweet(told).unwrap();
        assert_eq!(
            (found.title.as_str(), found.text.as_str()),
            ("Rani on X", "Halo & hai lagi #satu")
        );
    }

    #[test]
    fn addresses_are_joined_and_only_public_ones_used() {
        let page = "https://a.id/b/c?d#e";
        for (to, whole) in [
            ("https://x.id/y", "https://x.id/y"),
            ("//x.id/y", "https://x.id/y"),
            ("/y", "https://a.id/y"),
            ("y.png", "https://a.id/b/y.png"),
        ] {
            assert_eq!(join(page, to).unwrap(), whole);
        }
        assert_eq!(join("https://a.id", "y").unwrap(), "https://a.id/y");
        assert_eq!(secure("http://a.id/b#c").unwrap(), "https://a.id/b");
        for bad in [
            "file:///c",
            "https://a@b.id",
            "https://a.id:8080/",
            "https://localhost/",
            "https://[::1]/",
        ] {
            assert_eq!(secure(bad), None, "{bad}");
        }
        for (ip, public) in [
            ("8.8.8.8", true),
            ("2606:4700::1111", true),
            ("127.0.0.1", false),
            ("10.1.2.3", false),
            ("192.168.1.1", false),
            ("169.254.169.254", false),
            ("100.64.0.1", false),
            ("0.0.0.0", false),
            ("::1", false),
            ("::ffff:10.0.0.1", false),
            ("2002:7f00:1::", false),
            ("fe80::1", false),
            ("fd00::1", false),
        ] {
            assert_eq!(is_public(ip.parse().unwrap()), public, "{ip}");
        }
        assert_eq!(site("https://www.contoh.id/a"), "contoh.id");
    }

    #[test]
    #[ignore = "uses the internet"]
    fn real_pages_have_a_card() {
        for url in [
            "https://github.com/bahyra26/walrust",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
        ] {
            let found = look(url).unwrap();
            assert!(!found.title.is_empty() && found.width >= 300 && !found.picture.is_empty());
        }
        let post = look("https://x.com/jack/status/20").unwrap();
        assert_eq!(
            (post.title.as_str(), post.text.as_str()),
            ("jack on X", "just setting up my twttr")
        );
    }
}
