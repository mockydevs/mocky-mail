//! Saved replies: words the user sends again and again ("Thanks, received
//! with thanks", a price list, directions to the office), kept once and put
//! into any message. One list for every account, stored as JSON in the
//! settings table.
//!
//! A saved reply may hold placeholders, filled in when it is used:
//! `{first_name}`, `{last_name}`, `{name}` and `{email}` of the person
//! written to, `{my_name}`, `{my_first_name}` and `{my_email}` of the
//! account it is sent from, and `{date}` and `{day}`. `{first_name|there}`
//! gives the words to use when the value isn't known. Anything else in
//! braces is left as it is.

use std::time::{SystemTime, UNIX_EPOCH};

use mail_core::compose::parse_address_list;
use mail_core::message::Mailbox;
use mail_core::rich::html_to_text;
use mail_core::sanitize::{RemoteContent, sanitize_html};
use serde::{Deserialize, Serialize};

use crate::Ctx;
use crate::error::{AppError, AppResult};
use crate::state::{AppState, now};

const KEY: &str = "saved_replies";
/// Most saved replies kept.
pub const MAX_SAVED_REPLIES: usize = 200;
/// Longest name, characters.
const MAX_NAME_CHARS: usize = 80;
/// Longest subject, characters.
const MAX_SUBJECT_CHARS: usize = 300;
/// Largest saved reply once cleaned, bytes of HTML.
pub const MAX_REPLY_BYTES: usize = 64 * 1024;
/// Longest `{name|words}` fallback, characters.
const MAX_FALLBACK_CHARS: usize = 60;

/// One saved reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedReply {
    /// Stable id.
    pub id: String,
    /// Shown in the compose picker and Settings.
    pub name: String,
    /// Used when the message has no subject yet.
    #[serde(default)]
    pub subject: Option<String>,
    /// The words, cleaned like incoming mail.
    pub html: String,
    /// The same as plain text.
    pub text: String,
    /// Last changed, Unix seconds.
    #[serde(default)]
    pub updated_at: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    items: Vec<SavedReply>,
}

/// A saved reply with its placeholders filled in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderedReply {
    /// The saved subject, filled in (null when it has none).
    pub subject: Option<String>,
    /// To put in a rich-text message.
    pub html: String,
    /// To put in a plain-text one.
    pub text: String,
}

fn load(state: &AppState) -> AppResult<Vec<SavedReply>> {
    Ok(state
        .store
        .get_setting(KEY)?
        // An unreadable stored value means no saved replies rather than a broken compose.
        .and_then(|json| serde_json::from_str::<Stored>(&json).ok())
        .unwrap_or_default()
        .items)
}

fn store(state: &AppState, mut items: Vec<SavedReply>) -> AppResult<Vec<SavedReply>> {
    items.sort_by_cached_key(|r| (r.name.to_lowercase(), r.id.clone()));
    let json =
        serde_json::to_string(&Stored { items }).map_err(|e| AppError::internal(e.to_string()))?;
    state.store.set_setting(KEY, &json)?;
    load(state)
}

fn new_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("r{nanos:x}")
}

fn not_found() -> AppError {
    AppError::new("not_found", "That saved reply no longer exists.")
}

/// One line, no control characters, at most `max` characters.
fn one_line(text: &str, max: usize) -> String {
    let joined = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    joined.chars().take(max).collect()
}

/// `list_saved_replies`: every saved reply, by name.
///
/// # Errors
/// Database errors.
pub fn list_saved_replies(ctx: &Ctx) -> AppResult<Vec<SavedReply>> {
    load(&ctx.state)
}

/// `save_saved_reply`: create (`id` null) or change a saved reply. The words
/// are cleaned like incoming mail; names are unique (ignoring case).
///
/// # Errors
/// `invalid` for a missing name or words, a taken name, too much text or too
/// many saved replies; `not_found` for an `id` that is gone.
pub fn save_saved_reply(
    ctx: &Ctx,
    id: Option<String>,
    name: String,
    html: String,
    subject: Option<String>,
) -> AppResult<Vec<SavedReply>> {
    let state = &ctx.state;
    let name = one_line(&name, MAX_NAME_CHARS);
    if name.is_empty() {
        return Err(AppError::invalid("Give the saved reply a name."));
    }
    // Pasted pictures can be huge; refuse before cleaning.
    if html.len() > MAX_REPLY_BYTES.saturating_mul(4) {
        return Err(too_long());
    }
    let html = sanitize_html(&html, RemoteContent::Allow)
        .html
        .trim()
        .to_owned();
    let text = html_to_text(&html).trim().to_owned();
    if text.is_empty() && !html.contains("<img") {
        return Err(AppError::invalid("Write the words to save first."));
    }
    if html.len() > MAX_REPLY_BYTES {
        return Err(too_long());
    }
    let subject = subject
        .map(|s| one_line(&s, MAX_SUBJECT_CHARS))
        .filter(|s| !s.is_empty());
    let mut items = load(state)?;
    if let Some(taken) = items
        .iter()
        .find(|r| r.name.to_lowercase() == name.to_lowercase() && Some(&r.id) != id.as_ref())
    {
        return Err(AppError::invalid(format!(
            "There is already a saved reply called {}. Pick another name.",
            taken.name
        )));
    }
    let reply = SavedReply {
        id: id.clone().unwrap_or_else(new_id),
        name,
        subject,
        html,
        text,
        updated_at: now(),
    };
    if let Some(id) = id {
        let slot = items
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or_else(not_found)?;
        *slot = reply;
    } else {
        if items.len() >= MAX_SAVED_REPLIES {
            return Err(AppError::invalid(format!(
                "You can keep up to {MAX_SAVED_REPLIES} saved replies. Delete one you no longer use first."
            )));
        }
        items.push(reply);
    }
    store(state, items)
}

fn too_long() -> AppError {
    AppError::invalid(format!(
        "This is too long for a saved reply (up to {} KB). Attach long documents instead.",
        MAX_REPLY_BYTES / 1024
    ))
}

/// `delete_saved_reply`: remove one.
///
/// # Errors
/// `not_found` when it is already gone.
pub fn delete_saved_reply(ctx: &Ctx, id: String) -> AppResult<Vec<SavedReply>> {
    let state = &ctx.state;
    let mut items = load(state)?;
    let before = items.len();
    items.retain(|r| r.id != id);
    if items.len() == before {
        return Err(not_found());
    }
    store(state, items)
}

/// `render_saved_reply`: the saved reply `id` with its placeholders filled
/// in, for a message to `to` (what the user typed in To; the first person
/// counts) or a reply to `message_id` (its Reply-To, else its sender), sent
/// from `account_id` (or the account `message_id` is in).
///
/// # Errors
/// `not_found` for a saved reply, account or message that is gone.
pub fn render_saved_reply(
    ctx: &Ctx,
    id: String,
    account_id: Option<String>,
    to: Option<String>,
    message_id: Option<String>,
) -> AppResult<RenderedReply> {
    let state = &ctx.state;
    let reply = load(state)?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(not_found)?;
    let mut recipient: Option<Mailbox> = None;
    let mut account_id = account_id;
    if let Some(message_id) = message_id {
        let message = state.store.get_message(&message_id)?;
        recipient = message
            .reply_to
            .first()
            .cloned()
            .or_else(|| message.item.from.clone());
        account_id.get_or_insert(message.item.account_id);
    }
    if let Some(to) = to.filter(|t| !t.trim().is_empty()) {
        // What is typed may still be half-written: use what can be read.
        let first = parse_address_list(&to)
            .ok()
            .and_then(|list| list.into_iter().next());
        recipient = first.or(recipient);
    }
    let me = match account_id {
        Some(id) => {
            let account = state.store.get_account(&id)?;
            Some(Mailbox {
                name: (!account.display_name.trim().is_empty()).then_some(account.display_name),
                address: account.email,
            })
        }
        None => None,
    };
    let values = Values::new(recipient.as_ref(), me.as_ref(), chrono::Local::now());
    Ok(RenderedReply {
        subject: reply.subject.as_deref().map(|s| fill(s, &values, false)),
        html: fill(&reply.html, &values, true),
        text: fill(&reply.text, &values, false),
    })
}

/// What placeholders stand for; empty when not known.
#[derive(Debug, Default)]
struct Values {
    first_name: String,
    last_name: String,
    name: String,
    email: String,
    my_name: String,
    my_first_name: String,
    my_email: String,
    date: String,
    day: String,
}

/// "Peter Mwangi" and "Mwangi, Peter" are both Peter (first) Mwangi (last).
fn split_name(name: &str) -> (String, String) {
    if let Some((last, first)) = name.split_once(',') {
        let first = first.split_whitespace().next().unwrap_or_default();
        return (first.to_owned(), last.trim().to_owned());
    }
    let words: Vec<&str> = name.split_whitespace().collect();
    match words.as_slice() {
        [] => (String::new(), String::new()),
        [only] => ((*only).to_owned(), String::new()),
        [first, .., last] => ((*first).to_owned(), (*last).to_owned()),
    }
}

impl Values {
    fn new<Tz: chrono::TimeZone>(
        to: Option<&Mailbox>,
        me: Option<&Mailbox>,
        today: chrono::DateTime<Tz>,
    ) -> Self
    where
        Tz::Offset: std::fmt::Display,
    {
        let clean = |name: Option<&String>| one_line(name.map_or("", String::as_str), 200);
        let name = clean(to.and_then(|m| m.name.as_ref()));
        let (first_name, last_name) = split_name(&name);
        let my_name = clean(me.and_then(|m| m.name.as_ref()));
        let (my_first_name, _) = split_name(&my_name);
        Self {
            first_name,
            last_name,
            name,
            email: to.map(|m| m.address.clone()).unwrap_or_default(),
            my_name,
            my_first_name,
            my_email: me.map(|m| m.address.clone()).unwrap_or_default(),
            date: today.format("%-d %B %Y").to_string(),
            day: today.format("%A").to_string(),
        }
    }

    fn get(&self, key: &str) -> Option<&str> {
        Some(match key {
            "first_name" => &self.first_name,
            "last_name" => &self.last_name,
            "name" => &self.name,
            "email" => &self.email,
            "my_name" => &self.my_name,
            "my_first_name" => &self.my_first_name,
            "my_email" => &self.my_email,
            "date" => &self.date,
            "day" => &self.day,
            _ => return None,
        })
    }
}

fn escape_html(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
}

/// Fill the placeholders in `template`. In HTML (`html`), values are escaped;
/// a fallback is already written as HTML there, and is used as it is.
fn fill(template: &str, values: &Values, html: bool) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let (before, from_brace) = rest.split_at(open);
        out.push_str(before);
        let inner_and_after = from_brace.get(1..).unwrap_or_default();
        let filled = inner_and_after.find('}').and_then(|close| {
            let inner = inner_and_after.get(..close)?;
            let (key, fallback) = match inner.split_once('|') {
                Some((key, fallback)) => (key, Some(fallback)),
                None => (inner, None),
            };
            if fallback.is_some_and(|f| f.contains('{') || f.chars().count() > MAX_FALLBACK_CHARS) {
                return None;
            }
            let value = values.get(key.trim())?;
            Some((value, fallback, close))
        });
        match filled {
            Some((value, fallback, close)) => {
                if value.is_empty() {
                    out.push_str(fallback.unwrap_or_default());
                } else if html {
                    escape_html(value, &mut out);
                } else {
                    out.push_str(value);
                }
                // Past "{", the inside, and "}".
                rest = inner_and_after
                    .get(close.saturating_add(1)..)
                    .unwrap_or_default();
            }
            None => {
                out.push('{');
                rest = inner_and_after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone as _;

    use super::*;
    use crate::assistant::tests::fixture;

    fn person(name: Option<&str>, address: &str) -> Mailbox {
        Mailbox {
            name: name.map(str::to_owned),
            address: address.to_owned(),
        }
    }

    fn values(to: Option<Mailbox>) -> Values {
        let today = chrono::FixedOffset::east_opt(3 * 3600)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 9, 10, 0, 0)
            .unwrap();
        Values::new(
            to.as_ref(),
            Some(&person(Some("Don Omondi"), "don@mocky.co.ke")),
            today,
        )
    }

    #[test]
    fn placeholders_are_filled_from_the_recipient_the_account_and_the_day() {
        let v = values(Some(person(Some("Peter Mwangi"), "peter@client.example")));
        assert_eq!(
            fill(
                "Hi {first_name} {last_name} ({email}), {name}. {my_first_name} / {my_name} <{my_email}>, {day} {date}",
                &v,
                false
            ),
            "Hi Peter Mwangi (peter@client.example), Peter Mwangi. Don / Don Omondi <don@mocky.co.ke>, Wednesday 9 December 2026"
        );
    }

    #[test]
    fn an_unknown_name_uses_the_fallback_or_nothing() {
        let v = values(Some(person(None, "info@client.example")));
        assert_eq!(fill("Hi {first_name|there},", &v, false), "Hi there,");
        assert_eq!(fill("Hi {first_name},", &v, false), "Hi ,");
        assert_eq!(
            fill("Dear {name|Sir or Madam}", &v, false),
            "Dear Sir or Madam"
        );
        // Known names ignore the fallback.
        let v = values(Some(person(Some("Ann"), "ann@client.example")));
        assert_eq!(fill("Hi {first_name|there},", &v, false), "Hi Ann,");
        assert_eq!(fill("{last_name|-}", &v, false), "-");
        // Nobody to write to yet.
        assert_eq!(
            fill("Hi {first_name|there}", &values(None), false),
            "Hi there"
        );
    }

    #[test]
    fn other_braces_are_left_alone() {
        let v = values(Some(person(Some("Ann"), "ann@client.example")));
        for text in [
            "Price {in KES}",
            "{ first_name",
            "{unknown}",
            "{}",
            "{|x}",
            "trailing {",
            "{first_name|a {nested} fallback}",
            "json {\"a\": 1}",
        ] {
            assert_eq!(fill(text, &v, false), text, "{text}");
        }
        assert_eq!(fill("{{first_name}}", &v, false), "{Ann}");
        assert_eq!(fill("{ first_name }", &v, false), "Ann");
        let long = format!("{{first_name|{}}}", "x".repeat(61));
        assert_eq!(fill(&long, &values(None), false), long);
        // Not ASCII around the braces.
        assert_eq!(
            fill("Habari {first_name} — karibu 😊", &v, false),
            "Habari Ann — karibu 😊"
        );
    }

    #[test]
    fn values_are_escaped_in_html_but_not_in_text() {
        let v = values(Some(person(Some("Tom <script>&"), "t@x.example")));
        assert_eq!(fill("<p>Hi {first_name}</p>", &v, true), "<p>Hi Tom</p>");
        assert_eq!(
            fill("<p>{name}</p>", &v, true),
            "<p>Tom &lt;script&gt;&amp;</p>"
        );
        assert_eq!(fill("{name}", &v, false), "Tom <script>&");
        // An HTML fallback is used as written.
        assert_eq!(fill("{email|&amp;}", &values(None), true), "&amp;");
    }

    #[test]
    fn names_split_into_first_and_last() {
        assert_eq!(
            split_name("Peter Mwangi"),
            ("Peter".into(), "Mwangi".into())
        );
        assert_eq!(
            split_name("Mwangi, Peter K."),
            ("Peter".into(), "Mwangi".into())
        );
        assert_eq!(
            split_name("Amina Wanjiru Hassan"),
            ("Amina".into(), "Hassan".into())
        );
        assert_eq!(split_name("Cher"), ("Cher".into(), String::new()));
        assert_eq!(split_name("  "), (String::new(), String::new()));
    }

    #[tokio::test]
    async fn saved_replies_are_cleaned_named_uniquely_and_kept_in_order() {
        let f = fixture();
        assert!(list_saved_replies(&f.ctx).unwrap().is_empty());
        let list = save_saved_reply(
            &f.ctx,
            None,
            "  Thanks,\n received ".into(),
            "<p>Thanks {first_name|there}!</p><script>alert(1)</script><img src=\"https://t.example/p.gif\" onerror=\"x()\">".into(),
            Some(" Re: your order \r\n".into()),
        )
        .unwrap();
        let first = list.first().unwrap().clone();
        assert_eq!(first.name, "Thanks, received");
        assert_eq!(first.subject.as_deref(), Some("Re: your order"));
        assert!(
            !first.html.contains("script") && !first.html.contains("onerror"),
            "{}",
            first.html
        );
        assert_eq!(first.text, "Thanks {first_name|there}!");
        assert!(first.updated_at > 0);

        let list = save_saved_reply(
            &f.ctx,
            None,
            "address".into(),
            "<p>Mocky, Nairobi</p>".into(),
            None,
        )
        .unwrap();
        assert_eq!(
            list.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["address", "Thanks, received"]
        );

        // Same name in other letters: refused, unless it is the one being changed.
        let taken = save_saved_reply(
            &f.ctx,
            None,
            "THANKS, RECEIVED".into(),
            "<p>x</p>".into(),
            None,
        )
        .unwrap_err();
        assert_eq!(taken.kind, "invalid");
        assert!(
            taken
                .message
                .contains("already a saved reply called Thanks, received"),
            "{}",
            taken.message
        );
        let renamed = save_saved_reply(
            &f.ctx,
            Some(first.id.clone()),
            "Thanks, Received".into(),
            "<p>Asante!</p>".into(),
            None,
        )
        .unwrap();
        let changed = renamed.iter().find(|r| r.id == first.id).unwrap();
        assert_eq!(
            (
                changed.name.as_str(),
                changed.text.as_str(),
                changed.subject.as_deref()
            ),
            ("Thanks, Received", "Asante!", None)
        );
        assert_eq!(renamed.len(), 2);

        // Deleting, then deleting again.
        let left = delete_saved_reply(&f.ctx, first.id.clone()).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(
            delete_saved_reply(&f.ctx, first.id.clone())
                .unwrap_err()
                .kind,
            "not_found"
        );
        assert_eq!(
            save_saved_reply(&f.ctx, Some(first.id), "x".into(), "<p>x</p>".into(), None)
                .unwrap_err()
                .kind,
            "not_found"
        );
    }

    #[tokio::test]
    async fn empty_too_long_or_too_many_saved_replies_are_refused() {
        let f = fixture();
        for (name, html) in [
            ("", "<p>x</p>"),
            ("   ", "<p>x</p>"),
            ("Empty", ""),
            ("Spaces", "<p> &nbsp; </p>"),
            ("Only script", "<script>x</script>"),
        ] {
            let error = save_saved_reply(&f.ctx, None, name.into(), html.into(), None).unwrap_err();
            assert_eq!(error.kind, "invalid", "{name:?} {html:?}");
        }
        let big = format!("<p>{}</p>", "a".repeat(MAX_REPLY_BYTES));
        assert!(
            save_saved_reply(&f.ctx, None, "Big".into(), big, None)
                .unwrap_err()
                .message
                .contains("64 KB")
        );
        let huge = "a".repeat(MAX_REPLY_BYTES * 4 + 1);
        assert_eq!(
            save_saved_reply(&f.ctx, None, "Huge".into(), huge, None)
                .unwrap_err()
                .kind,
            "invalid"
        );
        // A long name is cut, not refused.
        let long =
            save_saved_reply(&f.ctx, None, "n".repeat(200), "<p>x</p>".into(), None).unwrap();
        assert_eq!(long.first().unwrap().name.chars().count(), MAX_NAME_CHARS);

        for n in 1..MAX_SAVED_REPLIES {
            save_saved_reply(&f.ctx, None, format!("Reply {n}"), "<p>x</p>".into(), None).unwrap();
        }
        let full =
            save_saved_reply(&f.ctx, None, "One more".into(), "<p>x</p>".into(), None).unwrap_err();
        assert!(full.message.contains("up to 200"), "{}", full.message);
        // Changing one is still fine when full.
        let id = list_saved_replies(&f.ctx)
            .unwrap()
            .first()
            .unwrap()
            .id
            .clone();
        save_saved_reply(&f.ctx, Some(id), "Changed".into(), "<p>y</p>".into(), None).unwrap();
    }

    #[tokio::test]
    async fn a_damaged_stored_list_reads_as_empty() {
        let f = fixture();
        f.ctx.state.store.set_setting(KEY, "{not json").unwrap();
        assert!(list_saved_replies(&f.ctx).unwrap().is_empty());
        save_saved_reply(&f.ctx, None, "Fresh".into(), "<p>x</p>".into(), None).unwrap();
        assert_eq!(list_saved_replies(&f.ctx).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn rendering_fills_in_who_it_is_to_and_from() {
        let f = fixture();
        let list = save_saved_reply(
            &f.ctx,
            None,
            "Quote".into(),
            "<p>Hi {first_name|there}, here is the quote. {my_first_name}</p>".into(),
            Some("Quote for {name|you}".into()),
        )
        .unwrap();
        let id = list.first().unwrap().id.clone();
        let account = f
            .ctx
            .state
            .store
            .list_accounts()
            .unwrap()
            .first()
            .unwrap()
            .id
            .clone();
        let typed = render_saved_reply(
            &f.ctx,
            id.clone(),
            Some(account.clone()),
            Some("Peter Mwangi <peter@client.example>, ann@client.example".into()),
            None,
        )
        .unwrap();
        assert_eq!(typed.subject.as_deref(), Some("Quote for Peter Mwangi"));
        assert!(
            typed.html.starts_with("<p>Hi Peter, here is the quote. "),
            "{}",
            typed.html
        );
        assert!(
            typed.text.starts_with("Hi Peter, here is the quote. "),
            "{}",
            typed.text
        );

        // Half-typed To: nobody known yet.
        let half = render_saved_reply(&f.ctx, id.clone(), None, Some("pet".into()), None).unwrap();
        assert_eq!(half.subject.as_deref(), Some("Quote for you"));
        assert!(
            half.text.starts_with("Hi there, here is the quote. "),
            "{}",
            half.text
        );
        assert!(
            half.text.ends_with("quote. "),
            "no account, no name: {}",
            half.text
        );

        // Replying to a message: to its sender, from its account.
        let reply =
            render_saved_reply(&f.ctx, id.clone(), None, None, Some(f.message.clone())).unwrap();
        let sender = f
            .ctx
            .state
            .store
            .get_message(&f.message)
            .unwrap()
            .item
            .from
            .unwrap();
        let first = split_name(sender.name.as_deref().unwrap_or_default()).0;
        let expected = if first.is_empty() {
            "there".to_owned()
        } else {
            first
        };
        assert!(
            reply.text.starts_with(&format!("Hi {expected}, ")),
            "{}",
            reply.text
        );

        for (id, account, message) in [
            ("gone".to_owned(), None, None),
            (id.clone(), Some("no-such-account".to_owned()), None),
            (id, None, Some("no-such-message".to_owned())),
        ] {
            assert_eq!(
                render_saved_reply(&f.ctx, id, account, None, message)
                    .unwrap_err()
                    .kind,
                "not_found"
            );
        }
    }
}
