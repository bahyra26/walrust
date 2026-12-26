//! Pure conversion from stored data to what the UI shows.
use crate::model::{Chat, Cursor, Kind, Mention, Message, Poll, PrivacyItem, STATUS, Status};
use crate::ui_bridge::ui::{ChatRow, ForwardRow, MessageRow, ResultRow};
use chrono::{DateTime, Datelike, NaiveDate, TimeZone};
use slint::StyledText;
use std::collections::HashSet;
use std::{collections::HashMap, fmt::Write, ops::Range};

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des",
];

fn day_label(day: NaiveDate, today: NaiveDate) -> String {
    match (today - day).num_days() {
        0 => "Hari ini".into(),
        1 => "Kemarin".into(),
        _ => format!(
            "{} {} {}",
            day.day(),
            MONTHS[day.month0() as usize],
            day.year()
        ),
    }
}

fn local<Tz: TimeZone>(timestamp: i64, now: &DateTime<Tz>) -> DateTime<Tz> {
    let utc = DateTime::from_timestamp(timestamp, 0).unwrap_or_default();
    utc.with_timezone(&now.timezone())
}

fn clock<Tz: TimeZone>(t: &DateTime<Tz>) -> String {
    let t = t.naive_local();
    t.format("%H.%M").to_string()
}

/// Time for today, otherwise the day.
fn short_time<Tz: TimeZone>(timestamp: i64, now: &DateTime<Tz>) -> String {
    if timestamp == 0 {
        return String::new();
    }
    let t = local(timestamp, now);
    let (day, today) = (t.naive_local().date(), now.naive_local().date());
    match (today - day).num_days() {
        0 => clock(&t),
        1 => "Kemarin".into(),
        _ => format!("{}/{}/{:02}", day.day(), day.month(), day.year() % 100),
    }
}

pub fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
}

/// The phone number in an id, or nothing if it does not have one.
pub fn number(id: &str) -> String {
    match id.split_once('@') {
        Some((n, "s.whatsapp.net")) if n.bytes().all(|b| b.is_ascii_digit()) => format!("+{n}"),
        _ => String::new(),
    }
}

/// The phone number in a link such as `wa.me/62812…`.
pub fn number_in_link(link: &str) -> Option<&str> {
    let link = link.trim();
    let link = link.strip_prefix("https://").unwrap_or(link);
    let link = link.strip_prefix("http://").unwrap_or(link);
    let rest = link
        .strip_prefix("wa.me/")
        .or_else(|| link.strip_prefix("api.whatsapp.com/send?phone="))
        .or_else(|| link.strip_prefix("api.whatsapp.com/send/?phone="))?;
    let rest = rest.trim_start_matches(['+', '0']);
    let end = rest.find(|c: char| !c.is_ascii_digit());
    let number = &rest[..end.unwrap_or(rest.len())];
    (number.len() >= 8).then_some(number)
}

/// Stable colour index for a person or chat.
pub fn tint(id: &str) -> i32 {
    (id.bytes()
        .fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b.into()))
        % 6) as i32
}

pub fn one_line(kind: Kind, body: &str) -> String {
    let text = plain(body).split_whitespace().collect::<Vec<_>>().join(" ");
    match (kind, text.is_empty()) {
        (Kind::Text, _) => text,
        (Kind::Card, _) => text,
        (Kind::Poll, _) => format!("Polling: {text}"),
        (Kind::Image, true) => "Foto".into(),
        (Kind::Video, true) => "Video".into(),
        (Kind::Video, false) => format!("Video: {text}"),
        (Kind::Audio, _) => "Pesan suara".into(),
        (Kind::Sticker, _) => "Stiker".into(),
        (Kind::Document, true) => "Dokumen".into(),
        (Kind::Image, false) => format!("Foto: {text}"),
        (Kind::Document, false) => format!("Dokumen: {text}"),
        (Kind::Waiting, _) => "Menunggu pesan ini. Cek WhatsApp di HP.".into(),
        (Kind::Unsupported, _) => "Pesan ini hanya bisa dibuka di HP".into(),
    }
}

/// The text below a file. A document's body starts with its name, so it can be found.
pub fn caption<'a>(body: &'a str, name: &str) -> &'a str {
    match body.strip_prefix(name) {
        Some("") => "",
        Some(rest) if !name.is_empty() => rest.strip_prefix('\n').unwrap_or(body),
        _ => body,
    }
}

/// Longest side of a photo in a bubble, in logical pixels.
pub const PHOTO_SIDE: f32 = 320.;

/// The space a photo takes in a bubble. Very long ones are cropped by the bubble.
fn photo_size(width: u32, height: u32) -> (f32, f32) {
    if width == 0 || height == 0 {
        return (240., 240.);
    }
    let (w, h) = (width as f32, height as f32);
    let scale = (PHOTO_SIDE / w.max(h)).min(1.);
    ((w * scale).max(110.), (h * scale).max(70.))
}

pub fn file_size(bytes: u64) -> String {
    let (value, unit) = match bytes {
        0..1_000 => return format!("{bytes} B"),
        1_000..1_000_000 => (bytes as f64 / 1e3, "KB"),
        1_000_000..1_000_000_000 => (bytes as f64 / 1e6, "MB"),
        _ => (bytes as f64 / 1e9, "GB"),
    };
    let digits = usize::from(value < 10.);
    format!("{value:.digits$} {unit}").replace('.', ",")
}

fn file_info(name: &str, size: u64, busy: bool) -> String {
    if busy {
        return "Mengunduh…".into();
    }
    let kind = crate::media::extension(name).to_uppercase();
    match kind.is_empty() {
        true => file_size(size),
        false => format!("{kind} · {}", file_size(size)),
    }
}

pub fn typing_text(names: &[String], is_group: bool) -> String {
    match names {
        [] => String::new(),
        [name] if is_group => format!("{name} mengetik…"),
        [_] => "mengetik…".into(),
        many => format!("{} orang mengetik…", many.len()),
    }
}

pub fn forward_rows(chats: &[Chat], filter: &str, picked: &[String]) -> Vec<ForwardRow> {
    let filter = filter.trim().to_lowercase();
    chats
        .iter()
        .filter(|c| !is_apart(c) && c.name.to_lowercase().contains(&filter))
        .map(|c| ForwardRow {
            id: c.id.as_str().into(),
            name: c.name.as_str().into(),
            initials: initials(&c.name).into(),
            tint: tint(&c.id),
            picked: picked.contains(&c.id),
        })
        .collect()
}

/// The `@name` being written just before `cursor`, including the `@`.
pub fn mention_at(text: &str, cursor: usize) -> Option<Range<usize>> {
    let before = text.get(..cursor)?;
    let start = before.rfind('@')?;
    let starts_word = !before[..start].ends_with(char::is_alphanumeric);
    let name = &before[start + 1..];
    let valid = !name.contains('\n') && !name.starts_with(' ') && name.chars().count() <= 30;
    (starts_word && valid).then_some(start..cursor)
}

/// Members with a word starting with `query`, at most six.
pub fn matching_members<'a>(members: &'a [Mention], query: &str) -> Vec<&'a Mention> {
    let query = query.to_lowercase();
    let matches = |m: &&Mention| {
        let name = m.name.to_lowercase();
        name.starts_with(&query) || name.split(' ').any(|word| word.starts_with(&query))
    };
    members.iter().filter(matches).take(6).collect()
}

/// The updates of others, and channels, are not chats: nobody can be answered there.
pub fn is_apart(c: &Chat) -> bool {
    c.id == STATUS || is_channel(&c.id)
}

pub fn is_channel(id: &str) -> bool {
    id.ends_with("@newsletter")
}

pub fn privacy_title(item: PrivacyItem) -> &'static str {
    match item {
        PrivacyItem::LastSeen => "Terakhir dilihat",
        PrivacyItem::Photo => "Foto profil",
        PrivacyItem::About => "Info",
        PrivacyItem::Groups => "Yang boleh menambahkanku ke grup",
        PrivacyItem::ReadReceipts => "Laporan dibaca",
    }
}

/// The options of a new poll, or what is wrong with it. The limits are WhatsApp's.
pub fn poll_options(question: &str, options: &str) -> Result<Vec<String>, &'static str> {
    let mut found: Vec<String> = vec![];
    for line in options.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if found.iter().any(|o| o == line) {
            return Err("Ada pilihan yang sama. Setiap pilihan harus berbeda.");
        }
        found.push(line.into());
    }
    match found.len() {
        _ if question.trim().is_empty() => Err("Tulis dulu pertanyaannya."),
        0 | 1 => Err("Tulis paling sedikit 2 pilihan, satu per baris."),
        2..=12 => Ok(found),
        _ => Err("Paling banyak 12 pilihan."),
    }
}

/// The question, and per option a bar and how many chose it.
pub fn poll_text(question: &str, poll: &Poll) -> String {
    let all: u32 = poll.options.iter().map(|o| o.votes).sum();
    let mut text = format!("*{}*", question.trim());
    for o in &poll.options {
        let full = (o.votes * 8).checked_div(all).unwrap_or(0) as usize;
        let mark = if o.mine { " ✓" } else { "" };
        let _ = write!(
            text,
            "\n{}{mark}\n{}{} {}",
            o.name,
            "●".repeat(full),
            "○".repeat(8 - full),
            o.votes
        );
    }
    text
}

/// Which chats are listed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Unread,
    Groups,
    Archived,
    /// Messages with a star instead of chats.
    Starred,
    Channels,
    /// People with status updates instead of chats.
    Status,
}

impl Filter {
    pub fn from_index(i: i32) -> Self {
        match i {
            1 => Self::Unread,
            2 => Self::Groups,
            3 => Self::Archived,
            4 => Self::Starred,
            5 => Self::Channels,
            6 => Self::Status,
            _ => Self::All,
        }
    }
}

/// Minutes and seconds, or with hours if there are any.
pub fn length(seconds: u32) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match h {
        0 => format!("{m}.{s:02}"),
        _ => format!("{h}.{m:02}.{s:02}"),
    }
}

/// Who posted a status: the first of their updates, how many there are and when the last
/// one came. The latest comes first.
pub fn status_people<Tz: TimeZone>(
    updates: &[Message],
    now: &DateTime<Tz>,
) -> Vec<(Mention, Cursor, String)> {
    let mut people: Vec<(&Message, &Message, u32)> = vec![];
    for m in updates.iter().filter(|m| !m.key.from_me() && !m.revoked) {
        match people.iter_mut().find(|p| p.0.key.sender == m.key.sender) {
            Some(p) => (p.1, p.2) = (m, p.2 + 1),
            None => people.push((m, m, 1)),
        }
    }
    people.sort_by_key(|p| std::cmp::Reverse(p.1.cursor));
    let told = people.into_iter().map(|(first, last, count)| {
        let person = Mention {
            address: first.key.sender.clone(),
            name: first.sender_name.clone(),
        };
        let time = short_time(last.cursor.timestamp, now);
        (person, first.cursor, format!("{count} pembaruan · {time}"))
    });
    told.collect()
}

pub fn presence_text<Tz: TimeZone>(
    online: bool,
    last_seen: Option<i64>,
    now: &DateTime<Tz>,
) -> String {
    let Some(seen) = last_seen.filter(|_| !online) else {
        return if online { "online" } else { "Chat pribadi" }.into();
    };
    let t = local(seen, now);
    let day = day_label(t.naive_local().date(), now.naive_local().date());
    format!(
        "terakhir dilihat {} pukul {}",
        day.to_lowercase(),
        clock(&t)
    )
}

pub fn chat_rows<Tz: TimeZone>(
    chats: &[Chat],
    typing: &HashMap<String, Vec<String>>,
    query: &str,
    filter: Filter,
    now: &DateTime<Tz>,
) -> Vec<ChatRow> {
    let query = query.trim().to_lowercase();
    // A search goes through everything.
    let wanted = |c: &&Chat| match filter {
        _ if c.id == STATUS => false,
        Filter::Channels => is_channel(&c.id),
        _ if is_channel(&c.id) => false,
        _ if !query.is_empty() => c.name.to_lowercase().contains(&query),
        Filter::All => !c.archived,
        Filter::Unread => !c.archived && (c.unread > 0 || c.marked),
        Filter::Groups => !c.archived && c.is_group,
        Filter::Archived => c.archived,
        Filter::Starred | Filter::Status => false,
    };
    chats
        .iter()
        .filter(wanted)
        .map(|c| ChatRow {
            id: c.id.as_str().into(),
            name: c.name.as_str().into(),
            initials: initials(&c.name).into(),
            tint: tint(&c.id),
            typing: typing.contains_key(&c.id),
            preview: match (c.draft.is_empty(), c.last_kind) {
                _ if typing.contains_key(&c.id) => typing_text(&typing[&c.id], c.is_group).into(),
                (false, _) => one_line(Kind::Text, &c.draft).into(),
                (true, Some(kind)) => {
                    let line = one_line(kind, &c.last_body);
                    match c.last_sender.as_str() {
                        "" => line.into(),
                        name => format!("{name}: {line}").into(),
                    }
                }
                (true, None) => "".into(),
            },
            is_draft: !c.draft.is_empty(),
            status: c.last_status.map_or(-2, |s| s as i32),
            time: short_time(c.last_timestamp, now).into(),
            unread: c.unread.min(i32::MAX as u32) as i32,
            marked: c.marked,
            pinned: c.pinned,
            archived: c.archived,
            muted: c.muted_until > now.timestamp(),
        })
        .collect()
}

pub fn result_rows<Tz: TimeZone>(
    found: &[Message],
    chats: &[Chat],
    now: &DateTime<Tz>,
) -> Vec<ResultRow> {
    found
        .iter()
        .map(|m| ResultRow {
            chat: m.key.chat.as_str().into(),
            name: chats
                .iter()
                .find(|c| c.id == m.key.chat)
                .map_or("", |c| &c.name)
                .into(),
            preview: one_line(m.kind, &m.body).into(),
            time: short_time(m.cursor.timestamp, now).into(),
        })
        .collect()
}

/// What the window knows about messages besides what is stored.
#[derive(Default)]
pub struct Marks {
    /// Where a search or link led to.
    pub focus: Option<Cursor>,
    /// Files being fetched.
    pub busy: HashSet<i64>,
    pub selected: HashSet<i64>,
    /// From the AI helper; `None` while it is working.
    pub answers: HashMap<i64, Option<String>>,
    /// The first message that was not read when the chat was opened, and how many there were.
    pub unread: Option<(Cursor, u32)>,
}

/// Rows for the conversation, plus for each row the index of its message (`None` for a day).
pub fn message_rows<Tz: TimeZone>(
    messages: &[Message],
    is_group: bool,
    marks: &Marks,
    now: &DateTime<Tz>,
) -> (Vec<MessageRow>, Vec<Option<usize>>) {
    let (mut rows, mut index) = (Vec::new(), Vec::new());
    let mut previous: Option<(NaiveDate, &str)> = None;
    for (i, m) in messages.iter().enumerate() {
        let t = local(m.cursor.timestamp, now);
        let day = t.naive_local().date();
        if previous.is_none_or(|(d, _)| d != day) {
            let label = day_label(day, now.naive_local().date());
            rows.push(MessageRow {
                day: label.into(),
                ..Default::default()
            });
            index.push(None);
            previous = None;
        }
        if let Some((_, count)) = marks.unread.filter(|(first, _)| *first == m.cursor) {
            rows.push(MessageRow {
                day: format!("{count} pesan belum dibaca").into(),
                unread: true,
                ..Default::default()
            });
            index.push(None);
            previous = None;
        }
        let starts_run = previous.is_none_or(|(_, sender)| sender != m.key.sender);
        previous = Some((day, &m.key.sender));

        let mine = m.key.from_me();
        let name = if m.sender_name.is_empty() {
            &m.key.sender
        } else {
            &m.sender_name
        };
        let media = m.media.as_ref().filter(|_| !m.revoked);
        let told = matches!(m.kind, Kind::Text | Kind::Card | Kind::Poll);
        let placeholder = m.revoked || (!told && media.is_none());
        let text = if m.revoked {
            "Pesan ini dihapus".into()
        } else if placeholder {
            one_line(m.kind, &m.body)
        } else if let Some(poll) = &m.poll {
            poll_text(&m.body, poll)
        } else {
            caption(&m.body, media.map_or("", |f| &f.name)).to_string()
        };
        // A preview takes the same place as a quote.
        let link = m.link.as_ref().filter(|_| m.quote.is_none() && !m.revoked);
        let spoken = match media {
            Some(_) => one_line(m.kind, &m.body),
            None => text.clone(),
        };
        let size = media.map_or((0., 0.), |f| photo_size(f.width, f.height));
        let size = match m.kind {
            Kind::Sticker => (150., 150.),
            _ => size,
        };
        let time = clock(&t);
        rows.push(MessageRow {
            day: "".into(),
            body: if placeholder {
                StyledText::from_plain_text(&text)
            } else {
                styled(&text, &m.mentions)
            },
            single_line: !text.contains('\n'),
            big: !placeholder && is_big_emoji(&text),
            placeholder,
            spoken: format!("{}: {spoken}, {time}", if mine { "Kamu" } else { name }).into(),
            time: time.into(),
            mine,
            starts_run,
            author: if is_group && !mine && starts_run {
                name.as_str().into()
            } else {
                "".into()
            },
            author_tint: tint(&m.key.sender),
            has_quote: (m.quote.is_some() || link.is_some()) && !m.revoked,
            quote_author: match (&m.quote, link) {
                (None, Some((title, _))) => title.as_str().into(),
                (Some(q), _) if q.from_me => "Kamu".into(),
                (Some(q), _) => q.author.as_str().into(),
                _ => "".into(),
            },
            poll: m.poll.is_some() && !placeholder,
            quote_body: m
                .quote
                .as_ref()
                .map_or(
                    link.map_or(String::new(), |l| one_line(Kind::Text, &l.1)),
                    |q| match q.kind {
                        Some(Kind::Text) if q.body.is_empty() => "Pesan ini dihapus".into(),
                        Some(kind) => one_line(kind, &q.body),
                        None => "Pesan asli tidak tersedia".into(),
                    },
                )
                .into(),
            status: m.status as i32,
            edited: m.edited && !m.revoked,
            has_text: !text.is_empty(),
            media: match (media, m.kind) {
                (None, _) => 0,
                (Some(_), Kind::Image) => 1,
                (Some(_), Kind::Video) => 3,
                (Some(_), Kind::Audio) => 4,
                (Some(_), Kind::Sticker) => 5,
                (Some(_), _) => 2,
            },
            media_id: m.cursor.row as i32,
            media_width: size.0,
            media_height: size.1,
            file_name: media.map_or("", |f| &f.name).into(),
            file_info: media
                .map_or(String::new(), |f| {
                    let busy = marks.busy.contains(&m.cursor.row);
                    match m.kind {
                        Kind::Video | Kind::Audio if !busy => length(f.seconds),
                        _ => file_info(&f.name, f.size, busy),
                    }
                })
                .into(),
            can_edit: mine && m.kind == Kind::Text && !placeholder && m.status >= Status::Sent,
            can_forward: !placeholder && m.kind != Kind::Poll,
            actionable: !m.revoked && m.kind != Kind::Waiting,
            forwarded: m.forwarded && !m.revoked,
            starred: m.starred,
            reactions: m
                .reactions
                .iter()
                .map(|(e, n)| {
                    if *n > 1 {
                        format!("{e} {n}")
                    } else {
                        e.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join("  ")
                .into(),
            focused: marks.focus == Some(m.cursor),
            unread: false,
            in_group: is_group && !mine,
            author_id: match is_group && !mine {
                true => m.key.sender.as_str().into(),
                false => "".into(),
            },
            author_initials: initials(name).into(),
            selected: marks.selected.contains(&m.cursor.row),
            answer: match marks.answers.get(&m.cursor.row) {
                Some(Some(answer)) if !m.revoked => answer.as_str().into(),
                Some(None) => "Sebentar…".into(),
                _ => "".into(),
            },
            long: text.chars().count() > 200,
        });
        index.push(Some(i));
    }
    (rows, index)
}

fn is_big_emoji(text: &str) -> bool {
    // Covers emoji plus the joiners, variation selectors and keycaps inside them.
    let emoji = |c: char| matches!(c, '\u{200d}' | '\u{fe0f}' | '\u{2600}'..='\u{27bf}' | '\u{1f000}'..='\u{1faff}');
    !text.is_empty() && text.chars().count() <= 6 && text.chars().all(emoji)
}

/// WhatsApp formatting: `*bold*`, `_italic_`, `~strike~`, `` `code` ``, and web links.
pub fn styled(text: &str, mentions: &[Mention]) -> StyledText {
    let markdown = to_markdown(text, mentions);
    match markdown.map(|m| StyledText::from_markdown(&m)) {
        Some(Ok(t)) => t,
        _ => StyledText::from_plain_text(text),
    }
}

/// `None` when there is nothing to format, so most messages skip the parser.
fn to_markdown(text: &str, mentions: &[Mention]) -> Option<String> {
    let mut out = String::new();
    let mut formatted = false;
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            out.push_str("\\\n");
        }
        formatted |= inline(line, &mut out, true, mentions);
    }
    formatted.then_some(out)
}

/// The text without formatting marks, for one-line previews.
fn plain(text: &str) -> String {
    let mut out = String::new();
    for line in text.split('\n') {
        inline(line, &mut out, false, &[]);
        out.push('\n');
    }
    out
}

fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(c);
    }
}

/// Appends `line` with its formatting as Markdown, or without it if `markdown` is false.
/// Returns whether there was any.
fn inline(line: &str, out: &mut String, markdown: bool, mentions: &[Mention]) -> bool {
    let escape = |s: &str, out: &mut String| {
        if markdown {
            escape(s, out)
        } else {
            out.push_str(s)
        }
    };
    let mut formatted = false;
    let mut rest = line;
    let mut before = ' ';
    while let Some(c) = rest.chars().next() {
        if !before.is_alphanumeric() {
            if let Some(url) = link_at(rest) {
                if markdown {
                    out.push('[');
                    escape(url, out);
                    let _ = write!(out, "](<{url}>)");
                } else {
                    out.push_str(url);
                }
                rest = &rest[url.len()..];
                before = '/';
                formatted = true;
                continue;
            }
            let mentioned = |m: &&Mention| rest[1..].starts_with(&m.name);
            if c == '@'
                && let Some(m) = mentions
                    .iter()
                    .filter(mentioned)
                    .max_by_key(|m| m.name.len())
            {
                out.push_str("**@");
                escape(&m.name, out);
                out.push_str("**");
                rest = &rest[1 + m.name.len()..];
                before = ' ';
                formatted = true;
                continue;
            }
            let mut mark = match c {
                '*' => "**",
                '_' => "*",
                '~' => "~~",
                '`' => "`",
                _ => "",
            };
            if !mark.is_empty()
                && let Some(inner) = delimited(rest, c)
            {
                if !markdown {
                    mark = "";
                }
                out.push_str(mark);
                if c == '`' {
                    out.push_str(inner)
                } else {
                    inline(inner, out, markdown, mentions);
                }
                out.push_str(mark);
                rest = &rest[inner.len() + 2..];
                before = c;
                formatted = true;
                continue;
            }
        }
        escape(&rest[..c.len_utf8()], out);
        rest = &rest[c.len_utf8()..];
        before = c;
    }
    formatted
}

/// Text between `mark` at the start of `s` and its closing twin.
fn delimited(s: &str, mark: char) -> Option<&str> {
    let body = &s[1..];
    body.match_indices(mark)
        .map(|(end, _)| (&body[..end], &body[end + 1..]))
        .find_map(|(inner, after)| {
            let tight = !inner.is_empty() && !inner.starts_with(' ') && !inner.ends_with(' ');
            let closed = !after.starts_with(char::is_alphanumeric);
            (tight && closed).then_some(inner)
        })
}

fn link_at(s: &str) -> Option<&str> {
    let scheme = ["https://", "http://"]
        .into_iter()
        .find(|p| s.starts_with(p))?;
    let end = s
        .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\\'))
        .unwrap_or(s.len());
    let url = s[..end].trim_end_matches(['.', ',', '!', '?', ')', ';', ':', '*', '_', '~', '\'']);
    (url.len() > scheme.len()).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{MessageKey, Status};
    use chrono::FixedOffset;

    fn jakarta(timestamp: i64) -> DateTime<FixedOffset> {
        FixedOffset::east_opt(7 * 3600)
            .unwrap()
            .timestamp_opt(timestamp, 0)
            .unwrap()
    }

    fn message(sender: &str, timestamp: i64, body: &str) -> Message {
        Message {
            cursor: Cursor {
                timestamp,
                row: timestamp,
            },
            key: MessageKey {
                chat: "a".into(),
                sender: sender.into(),
                id: timestamp.to_string(),
            },
            sender_name: String::new(),
            address: String::new(),
            mentions: vec![],
            media: None,
            kind: Kind::Text,
            body: body.into(),
            quote: None,
            status: Status::Read,
            forwarded: false,
            edited: false,
            revoked: false,
            poll: None,
            link: None,
            starred: false,
            reactions: vec![],
        }
    }

    #[test]
    fn days_split_at_local_midnight_and_runs_group_senders() {
        // 1767200400 is 2026-01-01 00:00 in Jakarta.
        let midnight = 1_767_200_400;
        let m = [
            message("x", midnight - 60, "a"),
            message("x", midnight, "b"),
            message("x", midnight + 60, "c"),
            message("", midnight + 120, "d"),
        ];
        let (rows, index) = message_rows(&m, true, &Marks::default(), &jakarta(midnight + 3600));
        let days: Vec<_> = rows.iter().map(|r| r.day.as_str()).collect();
        assert_eq!(days, ["Kemarin", "", "Hari ini", "", "", ""]);
        assert_eq!(index, [None, Some(0), None, Some(1), Some(2), Some(3)]);
        assert_eq!(rows[1].time, "23.59");
        let authors: Vec<_> = rows.iter().map(|r| r.author.as_str()).collect();
        assert_eq!(authors, ["", "x", "", "x", "", ""]);
        assert!(rows[5].mine && rows[5].starts_run);
    }

    #[test]
    fn formatting_becomes_markdown_and_everything_else_is_escaped() {
        let md = |s| to_markdown(s, &[]);
        assert_eq!(md("biasa saja 2 * 3 * 4"), None);
        assert_eq!(md("snake_case_name"), None);
        assert_eq!(md("ini *tebal* ya").unwrap(), "ini **tebal** ya");
        assert_eq!(md("_a_ ~b~ `c*d*`").unwrap(), "*a* ~~b~~ `c*d*`");
        assert_eq!(
            md("*x* <font color='red'>").unwrap(),
            "**x** \\<font color\\=\\'red\\'\\>"
        );
        assert_eq!(md("*a*\n# b").unwrap(), "**a**\\\n\\# b");
        assert_eq!(
            md("cek https://a.id/x_y.").unwrap(),
            "cek [https\\:\\/\\/a\\.id\\/x\\_y](<https://a.id/x_y>)\\."
        );
        assert_eq!(md("javascript:alert(1)"), None);
    }

    #[test]
    fn mentioned_names_stand_out() {
        let person = |name: &str| Mention {
            address: String::new(),
            name: name.into(),
        };
        let people = [person("Ani"), person("Anita (kos)")];
        let md = |s| to_markdown(s, &people);
        assert_eq!(
            md("hai @Anita (kos)!").unwrap(),
            "hai **@Anita \\(kos\\)**\\!"
        );
        assert_eq!(md("hai @Ani ya").unwrap(), "hai **@Ani** ya");
        assert_eq!(md("hai @Budi"), None);
        styled("*a* @Anita (kos)", &people);
    }

    #[test]
    fn slint_accepts_generated_markdown() {
        for s in [
            "*a*\n# b\n- c",
            "cek https://a.id/x_y?q=1&b=(2)",
            "*tebal _miring_* `x`",
            "1. *a*\n2. b",
            "*😂*",
        ] {
            StyledText::from_markdown(&to_markdown(s, &[]).unwrap())
                .unwrap_or_else(|e| panic!("{s}: {e}"));
        }
    }

    #[test]
    fn hidden_content_is_never_shown() {
        let mut revoked = message("x", 1, "");
        revoked.revoked = true;
        let mut other = message("x", 2, "");
        other.kind = Kind::Unsupported;
        let (rows, _) = message_rows(&[revoked, other], false, &Marks::default(), &jakarta(3));
        assert!(rows[1].placeholder && rows[1].spoken.contains("dihapus"));
        assert!(rows[2].placeholder && rows[2].spoken.contains("di HP"));
    }

    #[test]
    fn previews_drop_formatting_marks() {
        let text = "*a _b_*\n~c~ `*d*` 2*3 https://a.id/x_y_";
        assert_eq!(
            one_line(Kind::Text, text),
            "a b c *d* 2*3 https://a.id/x_y_"
        );
    }

    #[test]
    fn mentions_are_found_at_the_cursor() {
        let at = |text: &str| mention_at(text, text.len()).map(|r| text[r].to_string());
        assert_eq!(at("halo @ra").as_deref(), Some("@ra"));
        assert_eq!(at("@").as_deref(), Some("@"));
        assert_eq!(at("@Rani Putri").as_deref(), Some("@Rani Putri"));
        assert_eq!(at("a@b"), None);
        assert_eq!(at("@ jam 7"), None);
        assert_eq!(at("@ra\nbaru"), None);
        assert_eq!(mention_at("halo @ra ya", 8), Some(5..8));
        assert_eq!(mention_at("é", 1), None);
        let person = |name: &str| Mention {
            address: name.into(),
            name: name.into(),
        };
        let members = [person("Rani Putri"), person("Bagas"), person("Putra")];
        let names = |q| -> Vec<_> {
            let found = matching_members(&members, q);
            found.into_iter().map(|m| m.name.as_str()).collect()
        };
        assert_eq!(names("put"), ["Rani Putri", "Putra"]);
        assert_eq!(names("rani p"), ["Rani Putri"]);
        assert_eq!(names("").len(), 3);
    }

    #[test]
    fn files_show_their_name_once_and_captions_below() {
        let mut file = message("x", 1, "nota.pdf\nini ya");
        file.kind = Kind::Document;
        file.media = Some(crate::model::MediaInfo {
            name: "nota.pdf".into(),
            size: 1_234_567,
            ..Default::default()
        });
        let mut old = message("x", 2, "lama.pdf");
        old.kind = Kind::Document;
        let shown = |busy: &[i64]| {
            let marks = Marks {
                busy: busy.iter().copied().collect(),
                ..Marks::default()
            };
            message_rows(&[file.clone(), old.clone()], false, &marks, &jakarta(3)).0
        };
        let rows = shown(&[]);
        assert_eq!((rows[1].media, rows[1].media_id), (2, 1));
        assert_eq!(rows[1].file_info, "PDF · 1,2 MB");
        assert!(rows[1].spoken.contains("Dokumen: nota.pdf ini ya"));
        assert!(rows[1].has_text && rows[1].can_forward && !rows[1].can_edit);
        assert!(rows[2].placeholder && rows[2].media == 0);
        assert_eq!(shown(&[1])[1].file_info, "Mengunduh…");
        assert_eq!(caption("nota.pdf", "nota.pdf"), "");
        assert_eq!(caption("halo", ""), "halo");
        assert_eq!(caption("nota.pdfx", "nota.pdf"), "nota.pdfx");
        assert_eq!(photo_size(1600, 800), (320., 160.));
        assert_eq!(photo_size(0, 0), (240., 240.));
        assert_eq!(file_size(12_345), "12 KB");
    }

    #[test]
    fn small_helpers() {
        assert_eq!(initials("Pak Joko Susilo"), "PJ");
        assert_eq!(initials("+62 812"), "68");
        assert!(is_big_emoji("👋🏽") && !is_big_emoji("ok 👍") && !is_big_emoji(""));
    }

    #[test]
    fn unread_messages_are_marked_and_answers_shown() {
        let m = [message("x", 1, "a"), message("x", 2, "b")];
        let marks = Marks {
            unread: Some((m[1].cursor, 1)),
            answers: [(1, None), (2, Some("ok".into()))].into(),
            selected: [2].into(),
            ..Marks::default()
        };
        let (rows, index) = message_rows(&m, true, &marks, &jakarta(3));
        assert_eq!(index, [None, Some(0), None, Some(1)]);
        assert!(rows[2].unread && rows[2].day == "1 pesan belum dibaca");
        assert!(rows[3].starts_run && rows[3].selected && !rows[1].selected);
        assert_eq!((&*rows[1].answer, &*rows[3].answer), ("Sebentar…", "ok"));
    }

    #[test]
    fn a_status_is_listed_per_person() {
        let mut m = [
            message("a", 1, ""),
            message("b", 2, ""),
            message("", 3, ""),
            message("a", 4, ""),
        ];
        m[0].sender_name = "Ani".into();
        let people = status_people(&m, &jakarta(5));
        assert_eq!(people.len(), 2);
        let (ani, first, told) = &people[0];
        assert_eq!((&*ani.name, *first), ("Ani", m[0].cursor));
        assert!(told.starts_with("2 pembaruan"));
    }

    #[test]
    fn last_seen_is_told_in_words() {
        let now = jakarta(1_767_200_400 + 36_000);
        let seen = |t| presence_text(false, t, &now);
        assert_eq!(
            seen(Some(1_767_200_400)),
            "terakhir dilihat hari ini pukul 00.00"
        );
        assert_eq!(presence_text(true, Some(1), &now), "online");
        assert_eq!(seen(None), "Chat pribadi");
    }

    #[test]
    fn numbers_are_read_from_links() {
        for link in [
            "https://wa.me/6281234567890",
            "wa.me/+6281234567890?text=hai",
            "https://api.whatsapp.com/send?phone=6281234567890&text=a",
        ] {
            assert_eq!(number_in_link(link), Some("6281234567890"), "{link}");
        }
        assert_eq!(number_in_link("081234567890"), None);
        assert_eq!(number_in_link("https://wa.me/message/ABC"), None);
    }

    #[test]
    fn filters_and_searches_list_the_right_chats() {
        let chat = |id: &str, unread, is_group, archived| Chat {
            id: id.into(),
            name: id.into(),
            unread,
            is_group,
            archived,
            ..Chat::default()
        };
        let mut chats = vec![
            chat("Budi", 0, false, false),
            chat("Keluarga", 3, true, false),
            chat("Lama", 1, true, true),
        ];
        chats[0].muted_until = i64::MAX;
        let now = chrono::Utc::now();
        let shown = |query: &str, filter| {
            let rows = chat_rows(&chats, &HashMap::new(), query, filter, &now);
            rows.iter().map(|r| r.name.to_string()).collect::<Vec<_>>()
        };
        assert_eq!(shown("", Filter::All), ["Budi", "Keluarga"]);
        assert_eq!(shown("", Filter::Unread), ["Keluarga"]);
        assert_eq!(shown("", Filter::Groups), ["Keluarga"]);
        assert_eq!(shown("", Filter::Archived), ["Lama"]);
        assert!(shown("", Filter::Starred).is_empty());
        assert_eq!(
            shown("LAM", Filter::Unread),
            ["Lama"],
            "a search ignores it"
        );
        assert!(chat_rows(&chats, &HashMap::new(), "", Filter::All, &now)[0].muted);
    }

    #[test]
    fn lengths_and_numbers_are_readable() {
        assert_eq!(
            [length(0), length(83), length(3723)],
            ["0.00", "1.23", "1.02.03"]
        );
        assert_eq!(number("62811@s.whatsapp.net"), "+62811");
        assert_eq!(number("62811@lid"), "");
    }

    #[test]
    fn a_poll_shows_who_leads_and_what_we_chose() {
        let option = |name: &str, votes, mine| crate::model::PollOption {
            name: name.into(),
            votes,
            mine,
        };
        let mut poll = Poll {
            options: vec![option("Soto", 3, true), option("Bakso", 1, false)],
            many: false,
        };
        assert_eq!(
            poll_text("Makan apa?", &poll),
            "*Makan apa?*\nSoto ✓\n●●●●●●○○ 3\nBakso\n●●○○○○○○ 1"
        );
        poll.options.iter_mut().for_each(|o| o.votes = 0);
        assert!(poll_text("?", &poll).contains("○○○○○○○○ 0"));
    }

    #[test]
    fn a_new_poll_needs_a_question_and_different_options() {
        assert_eq!(
            poll_options("Kapan?", " Senin \n\nSelasa"),
            Ok(vec!["Senin".into(), "Selasa".into()])
        );
        assert!(poll_options(" ", "a\nb").is_err());
        assert!(poll_options("Kapan?", "a").is_err());
        assert!(poll_options("Kapan?", "a\na").is_err());
        let many: Vec<_> = (0..13).map(|i| i.to_string()).collect();
        assert!(poll_options("Kapan?", &many.join("\n")).is_err());
    }
}
