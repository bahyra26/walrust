//! Status updates as the window shows them: who posted, what is new, and the colours.
use crate::model::{Message, Paper};
use std::fmt::Write;

const fn paper(color: u32) -> Paper {
    Paper { color, font: 0 }
}

/// What can be chosen for a status in words. White is readable on all of them.
pub const PAPERS: [Paper; 10] = [
    paper(0x7a_2138),
    paper(0x6d_3fc0),
    paper(0x1d_5fa8),
    paper(0x0f_766e),
    paper(0x14_5c43),
    paper(0x57_710f),
    paper(0x8a_5a00),
    paper(0xb9_3f0b),
    paper(0xb0_265f),
    paper(0x37_4151),
];

/// WhatsApp's numbers of the fonts we can write in.
pub const FONTS: [i32; 4] = [0, 6, 2, 10];

/// Most letters in a status in words; WhatsApp cuts longer ones.
pub const LONGEST: usize = 700;

/// The updates of one person, oldest first.
#[derive(Debug)]
pub struct Person<'a> {
    /// Empty for ourselves.
    pub id: &'a str,
    pub name: &'a str,
    pub updates: Vec<&'a Message>,
}

impl Person<'_> {
    pub fn seen(&self) -> usize {
        self.updates.iter().filter(|m| is_seen(m)).count()
    }

    pub fn is_new(&self) -> bool {
        !self.id.is_empty() && self.seen() < self.updates.len()
    }
}

/// Our own have nothing to be seen by us.
pub fn is_seen(m: &Message) -> bool {
    m.key.from_me() || m.status == crate::model::Status::Read
}

/// Everybody with updates: those with something new first, and then the latest first.
pub fn people(updates: &[Message]) -> Vec<Person<'_>> {
    let mut people: Vec<Person> = vec![];
    for m in updates.iter().filter(|m| !m.revoked) {
        match people.iter_mut().find(|p| p.id == m.key.sender) {
            Some(p) => p.updates.push(m),
            None => people.push(Person {
                id: &m.key.sender,
                name: &m.sender_name,
                updates: vec![m],
            }),
        }
    }
    let latest = |p: &Person| p.updates.last().map(|m| m.cursor);
    people.sort_by_key(|p| std::cmp::Reverse((p.is_new(), latest(p))));
    people
}

/// The ring around a photo, one part per update, drawn in a square of 100: first the
/// parts that are new, then those already seen.
pub fn ring(count: usize, seen: usize) -> (String, String) {
    let (mut fresh, mut old) = (String::new(), String::new());
    let part = 360. / count.max(1) as f32;
    let gap = if count > 1 {
        (part * 0.35).min(14.)
    } else {
        0.
    };
    let at = |degrees: f32| {
        let (sin, cos) = (degrees - 90.).to_radians().sin_cos();
        (50. + 47. * cos, 50. + 47. * sin)
    };
    for i in 0..count {
        let start = i as f32 * part + gap / 2.;
        let end = (i + 1) as f32 * part - gap / 2.;
        // In two halves: an arc cannot go all the way round.
        let points = [start, (start + end) / 2., end].map(at);
        let out = if i < seen { &mut old } else { &mut fresh };
        let _ = write!(out, "M {:.2} {:.2} ", points[0].0, points[0].1);
        for (x, y) in &points[1..] {
            let _ = write!(out, "A 47 47 0 0 1 {x:.2} {y:.2} ");
        }
    }
    (fresh, old)
}

/// Whether dark letters are easier to read on this colour.
pub fn needs_dark_text(color: u32) -> bool {
    let part = |shift: u32| (color >> shift & 0xff) as f32;
    0.299 * part(16) + 0.587 * part(8) + 0.114 * part(0) > 186.
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Cursor, Kind, MessageKey, Status};

    fn update(sender: &str, time: i64, status: Status) -> Message {
        Message {
            cursor: Cursor {
                timestamp: time,
                row: time,
            },
            key: MessageKey {
                chat: crate::model::STATUS.into(),
                sender: sender.into(),
                id: time.to_string(),
            },
            sender_name: sender.to_uppercase(),
            stranger: false,
            tags_me: false,
            address: String::new(),
            kind: Kind::Text,
            media: None,
            body: String::new(),
            mentions: vec![],
            quote: None,
            status,
            forwarded: false,
            edited: false,
            revoked: false,
            starred: false,
            poll: None,
            place: None,
            link: None,
            paper: None,
            reactions: vec![],
        }
    }

    #[test]
    fn those_with_something_new_come_first() {
        let mut updates = [
            update("ani", 1, Status::Read),
            update("budi", 2, Status::Sent),
            update("", 3, Status::Sent),
            update("ani", 4, Status::Read),
            update("cici", 5, Status::Read),
            update("budi", 6, Status::Sent),
        ];
        let listed = |updates: &[Message]| {
            let all = people(updates).into_iter();
            let all = all.filter(|p| !p.id.is_empty());
            all.map(|p| (p.name.to_string(), p.updates.len(), p.is_new()))
                .collect::<Vec<_>>()
        };
        let expected = [
            ("BUDI".to_string(), 2, true),
            ("CICI".to_string(), 1, false),
            ("ANI".to_string(), 2, false),
        ];
        assert_eq!(listed(&updates), expected);
        // Taken back: nothing is left of it.
        updates[4].revoked = true;
        assert_eq!(listed(&updates).len(), 2);
    }

    #[test]
    fn a_ring_has_a_part_for_every_update() {
        let parts = |s: &str| s.matches('M').count();
        let (fresh, old) = ring(5, 2);
        assert_eq!((parts(&fresh), parts(&old)), (3, 2));
        let (fresh, old) = ring(1, 0);
        assert!(old.is_empty() && fresh.matches('A').count() == 2);
        // Even with very many the parts do not run into each other.
        assert_eq!(parts(&ring(60, 60).1), 60);
    }

    #[test]
    fn words_are_readable_on_every_paper() {
        assert!(PAPERS.iter().all(|p| !needs_dark_text(p.color)));
        assert!(needs_dark_text(0xff_f0a0));
    }
}
