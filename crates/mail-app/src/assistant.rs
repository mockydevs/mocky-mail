//! Mail commands shaped for AI assistants (the MCP server) and scripts:
//! search, drafts, reply, forward and send with plain arguments, files
//! attached by their path, and the account's signature added as compose
//! would. They are built on the app's own commands (`save_draft`,
//! `send_message`, `move_messages`), so the same checks apply: sending goes
//! through the Outbox, where it can be undone, and only Full access may
//! change anything.
//!
//! A draft is named by its message id (from `list_drafts` or
//! `list_messages`) or, just after it is saved and before the next sync
//! brings it in, by the `draftMessageId` the save returned.

use serde::Serialize;
use serde_json::json;

use mail_core::compose::{
    ReplySource, forward_subject, parse_address_list, quote_for_reply, reply_recipients,
    reply_subject, thread_headers,
};
use mail_core::folders::FolderRole;
use mail_core::message::{Mailbox, parse_body};
use mail_core::sanitize::{RemoteContent, sanitize_html};
use mail_store::{Account, ListQuery, MessagePage};

use crate::Ctx;
use crate::error::{AppError, AppResult};
use crate::mail::DraftAttachment;
use crate::outbox::{self, Draft, OutboxDto};
use crate::sync;

/// Most results `search_messages` and `list_drafts` give at once.
const MAX_RESULTS: u32 = 100;
/// Results given when no limit is asked for.
const DEFAULT_RESULTS: u32 = 25;
/// Most files attached by path in one call.
const MAX_PATHS: usize = 20;
/// How long a just-saved draft is waited for before the sync brings it
/// in, when changing, sending or deleting it by its `draftMessageId`.
const DRAFT_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// What saving a draft gives back (`DraftResult` in `docs/ipc.md`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftResult {
    /// The saved draft's Message-ID: names it in `update_draft`,
    /// `send_draft` and `delete_draft` straight away.
    pub draft_message_id: String,
    /// The account it is in.
    pub account_id: String,
    /// Its recipients and subject, as saved.
    pub to: String,
    /// Cc, as saved.
    pub cc: String,
    /// The subject, as saved.
    pub subject: String,
    /// The names of the files attached.
    pub attachments: Vec<String>,
}

/// What a reply or forward did: saved a draft, or queued it to send.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposeResult {
    /// Saved as a draft (`send` was false).
    pub draft: Option<DraftResult>,
    /// Queued in the Outbox (`send` was true): sent once the undo time
    /// passes.
    pub queued: Option<OutboxDto>,
    /// The original's attachments left off because they can't be sent
    /// (programs and scripts).
    pub skipped_attachments: Vec<String>,
}

/// The account a new message is from: an account's id or address, or the
/// only account there is.
fn account_for(ctx: &Ctx, from: Option<&str>) -> AppResult<Account> {
    let accounts = ctx.state.store.list_accounts()?;
    if let Some(wanted) = from.map(str::trim).filter(|f| !f.is_empty()) {
        return accounts
            .into_iter()
            .find(|a| a.id == wanted || a.email.eq_ignore_ascii_case(wanted))
            .ok_or_else(|| {
                AppError::invalid(format!(
                    "There is no account {wanted}. list_accounts gives their ids and addresses."
                ))
            });
    }
    let mut accounts = accounts.into_iter();
    match (accounts.next(), accounts.next()) {
        (Some(only), None) => Ok(only),
        (None, _) => Err(AppError::invalid(
            "There are no accounts in Mocky Mail yet.",
        )),
        (Some(_), Some(_)) => Err(AppError::invalid(
            "Say which account to send from (from: an account's address or id; list_accounts gives them).",
        )),
    }
}

/// Check an address field now, so a mistake is reported before anything
/// is saved.
fn addresses(name: &str, value: Option<String>) -> AppResult<String> {
    let value = value.unwrap_or_default();
    parse_address_list(&value).map_err(|e| AppError::invalid(format!("{name}: {e}")))?;
    Ok(value)
}

/// Files named by path, ready to attach.
async fn attach_paths(ctx: &Ctx, paths: Option<Vec<String>>) -> AppResult<Vec<DraftAttachment>> {
    let paths = paths.unwrap_or_default();
    if paths.len() > MAX_PATHS {
        return Err(AppError::invalid(format!(
            "Attach at most {MAX_PATHS} files at once."
        )));
    }
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        out.push(crate::attachments::attach_path(ctx, &path).await?);
    }
    Ok(out)
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// The account's default signature for a new message or a reply, as the
/// block compose puts in the text (`-- ` and the signature), if it has one.
fn signature_block(
    ctx: &Ctx,
    account_id: &str,
    reply: bool,
    wanted: Option<bool>,
) -> AppResult<String> {
    if wanted == Some(false) {
        return Ok(String::new());
    }
    Ok(
        crate::signatures::load_default(&ctx.state, account_id, reply)?
            .filter(|s| !s.text.trim().is_empty())
            .map(|s| mail_core::signature::signature_block(&s.text))
            .unwrap_or_default(),
    )
}

/// Text and HTML for a message: what the caller wrote, the signature
/// block, and (a reply or forward) the original underneath, as compose
/// lays them out. `quoted` is the original's text block (already quoted
/// or headed); `quoted_html` its HTML.
fn bodies(
    body: &str,
    html: Option<&str>,
    signature: &str,
    quoted: &str,
    quoted_html: Option<&str>,
) -> (String, Option<String>) {
    let mut text = body.trim_end().to_owned();
    if !signature.is_empty() {
        text.push_str("\n\n");
        text.push_str(signature);
    }
    text.push_str(quoted);
    let html = html.map(|html| {
        // The signature goes just before the quoted original.
        format!("{html}{}", quoted_html.unwrap_or_default())
    });
    (text, html)
}

fn blank(account_id: String) -> Draft {
    Draft {
        account_id,
        to: String::new(),
        cc: String::new(),
        bcc: String::new(),
        subject: String::new(),
        body_text: String::new(),
        in_reply_to: None,
        references: Vec::new(),
        attachments: Vec::new(),
        reply_to_message_id: None,
        draft_message_id: None,
        importance: mail_core::importance::Importance::default(),
        body_html: None,
        request_read_receipt: false,
        sign: None,
        encrypt: None,
        security_kind: None,
        send_at: None,
    }
}

async fn save(ctx: &Ctx, draft: Draft) -> AppResult<DraftResult> {
    let summary = DraftResult {
        draft_message_id: String::new(),
        account_id: draft.account_id.clone(),
        to: draft.to.clone(),
        cc: draft.cc.clone(),
        subject: draft.subject.clone(),
        attachments: draft
            .attachments
            .iter()
            .map(|a| a.file_name.clone())
            .collect(),
    };
    let saved = Box::pin(outbox::save_draft(ctx, draft)).await?;
    Ok(DraftResult {
        draft_message_id: saved.draft_message_id,
        ..summary
    })
}

fn people(list: &[Mailbox]) -> String {
    list.iter()
        .map(|m| match &m.name {
            Some(name) => format!("\"{}\" <{}>", name.replace('"', ""), m.address),
            None => m.address.clone(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn when(date: Option<i64>) -> String {
    date.and_then(|d| chrono::DateTime::from_timestamp(d, 0))
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%a, %-d %b %Y at %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// `search_messages`: messages (or conversations) matching the app's
/// search words (`from:ann subject:invoice has:attachment after:2026-11-01`),
/// newest first, in every account or one, Trash and Junk left out.
pub fn search_messages(
    ctx: &Ctx,
    query: String,
    account_id: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
    threads: Option<bool>,
) -> AppResult<MessagePage> {
    let scope = if account_id.is_some() {
        "account"
    } else {
        "all"
    };
    let list: ListQuery = serde_json::from_value(json!({
        "accountId": account_id,
        "folderId": null,
        "role": null,
        "filter": "all",
        "search": query,
        "searchScope": scope,
        "offset": offset.unwrap_or(0),
        "limit": limit.unwrap_or(DEFAULT_RESULTS).clamp(1, MAX_RESULTS),
    }))
    .map_err(|e| AppError::internal(e.to_string()))?;
    crate::mail::list_messages(ctx, list, threads)
}

/// `list_drafts`: the saved drafts, newest first, in every account or one.
pub fn list_drafts(
    ctx: &Ctx,
    account_id: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> AppResult<MessagePage> {
    let list: ListQuery = serde_json::from_value(json!({
        "accountId": account_id,
        "folderId": null,
        "role": "drafts",
        "filter": "all",
        "search": null,
        "offset": offset.unwrap_or(0),
        "limit": limit.unwrap_or(DEFAULT_RESULTS).clamp(1, MAX_RESULTS),
    }))
    .map_err(|e| AppError::internal(e.to_string()))?;
    crate::mail::list_messages(ctx, list, Some(false))
}

/// The stored message id of a draft named by its message id or its
/// Message-ID; a draft saved a moment ago is waited for until the sync
/// brings it in.
async fn find_draft(ctx: &Ctx, id: &str) -> AppResult<String> {
    let state = &ctx.state;
    if let Ok(stored) = state.store.get_message(id) {
        let in_drafts = state
            .store
            .get_folder(&stored.item.folder_id)
            .is_ok_and(|f| f.role == FolderRole::Drafts);
        if !in_drafts {
            return Err(AppError::invalid(
                "That message isn't in a Drafts folder. Use reply_to_message or forward_message to answer it.",
            ));
        }
        return Ok(stored.item.id);
    }
    let header = id.trim().trim_start_matches('<').trim_end_matches('>');
    let deadline = tokio::time::Instant::now()
        .checked_add(DRAFT_WAIT)
        .unwrap_or_else(tokio::time::Instant::now);
    let mut woke = false;
    loop {
        for account in state.store.list_accounts()? {
            let drafts = state
                .store
                .list_folders(&account.id)?
                .into_iter()
                .find(|f| f.role == FolderRole::Drafts);
            if let Some(drafts) = drafts
                && let Some(found) =
                    state
                        .store
                        .find_by_message_id_header(&account.id, &drafts.id, header)?
            {
                return Ok(found);
            }
        }
        if !woke {
            state.wake_sync(None);
            woke = true;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(AppError::new(
                "not_found",
                "There is no such draft (or it hasn't synced yet). list_drafts gives the drafts there are.",
            ));
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

/// `get_draft`: a saved draft as a `Draft` (its attachments copied to the
/// cache, ready to send again), to read or change.
pub async fn get_draft(ctx: &Ctx, id: String) -> AppResult<Draft> {
    let found = find_draft(ctx, &id).await?;
    outbox::draft_from_saved(ctx, &found).await
}

/// `create_draft`: save a new message in the account's Drafts folder, with
/// files attached by path and the account's signature (unless `signature`
/// is false). Nothing is sent.
#[allow(clippy::too_many_arguments, reason = "one per field of the message")]
pub async fn create_draft(
    ctx: &Ctx,
    from: Option<String>,
    to: Option<String>,
    cc: Option<String>,
    bcc: Option<String>,
    subject: Option<String>,
    body: Option<String>,
    html: Option<String>,
    attachment_paths: Option<Vec<String>>,
    signature: Option<bool>,
) -> AppResult<DraftResult> {
    let account = account_for(ctx, from.as_deref())?;
    let mut draft = blank(account.id.clone());
    draft.to = addresses("To", to)?;
    draft.cc = addresses("Cc", cc)?;
    draft.bcc = addresses("Bcc", bcc)?;
    draft.subject = subject.unwrap_or_default();
    let block = signature_block(ctx, &account.id, false, signature)?;
    (draft.body_text, draft.body_html) =
        bodies(&body.unwrap_or_default(), html.as_deref(), &block, "", None);
    draft.attachments = attach_paths(ctx, attachment_paths).await?;
    save(ctx, draft).await
}

/// `update_draft`: change a saved draft. Fields left out stay as they
/// are; `body` (or `html`) replaces the whole text, signature and quoted
/// original included. `attachmentPaths` adds files; `removeAttachments`
/// takes off the attachments with those names. The new copy replaces the
/// old one; its new `draftMessageId` is returned.
#[allow(clippy::too_many_arguments, reason = "one per field of the message")]
pub async fn update_draft(
    ctx: &Ctx,
    id: String,
    to: Option<String>,
    cc: Option<String>,
    bcc: Option<String>,
    subject: Option<String>,
    body: Option<String>,
    html: Option<String>,
    attachment_paths: Option<Vec<String>>,
    remove_attachments: Option<Vec<String>>,
) -> AppResult<DraftResult> {
    let found = find_draft(ctx, &id).await?;
    let mut draft = outbox::draft_from_saved(ctx, &found).await?;
    if to.is_some() {
        draft.to = addresses("To", to)?;
    }
    if cc.is_some() {
        draft.cc = addresses("Cc", cc)?;
    }
    if bcc.is_some() {
        draft.bcc = addresses("Bcc", bcc)?;
    }
    if let Some(subject) = subject {
        draft.subject = subject;
    }
    match (body, html) {
        (Some(body), html) => {
            draft.body_text = body;
            draft.body_html = html;
        }
        (None, Some(html)) => {
            draft.body_text =
                mail_core::rich::html_to_text(&sanitize_html(&html, RemoteContent::Block).html);
            draft.body_html = Some(html);
        }
        (None, None) => {}
    }
    if let Some(names) = remove_attachments {
        draft
            .attachments
            .retain(|a| !names.iter().any(|n| n.eq_ignore_ascii_case(&a.file_name)));
    }
    draft
        .attachments
        .extend(attach_paths(ctx, attachment_paths).await?);
    save(ctx, draft).await
}

/// `delete_draft`: move a saved draft to Trash (where it can still be
/// restored).
pub async fn delete_draft(ctx: &Ctx, id: String) -> AppResult<()> {
    let found = find_draft(ctx, &id).await?;
    crate::mail::move_messages(
        ctx,
        vec![found],
        serde_json::from_value(json!({ "role": "trash" }))
            .map_err(|e| AppError::internal(e.to_string()))?,
    )
}

/// A send-later time as an assistant writes it: an ISO 8601 date and time
/// with a zone (`2026-12-10T09:00:00+03:00`, `…Z`), one without (taken as
/// this computer's local time, `2026-12-10T09:00` or `2026-12-10 09:00:00`),
/// or Unix seconds. Whether the time is sensible is checked when it is sent.
///
/// # Errors
/// `invalid` when the text is none of these.
pub fn parse_send_at(text: &str) -> AppResult<u64> {
    use chrono::TimeZone as _;
    let text = text.trim();
    let invalid = || {
        AppError::invalid(format!(
            "sendAt \"{text}\" isn't a date and time. Write it like 2026-12-10T09:00:00+03:00, or 2026-12-10T09:00 for this computer's time zone."
        ))
    };
    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse().map_err(|_| invalid());
    }
    let seconds = if let Ok(at) = chrono::DateTime::parse_from_rfc3339(text) {
        at.timestamp()
    } else {
        let local = [
            "%Y-%m-%dT%H:%M:%S",
            "%Y-%m-%dT%H:%M",
            "%Y-%m-%d %H:%M:%S",
            "%Y-%m-%d %H:%M",
        ]
        .iter()
        .find_map(|format| chrono::NaiveDateTime::parse_from_str(text, format).ok())
        .ok_or_else(invalid)?;
        // A time that a clock change skips or repeats: the earlier reading.
        chrono::Local
            .from_local_datetime(&local)
            .earliest()
            .ok_or_else(invalid)?
            .timestamp()
    };
    u64::try_from(seconds).map_err(|_| invalid())
}

fn send_time(send_at: Option<String>) -> AppResult<Option<u64>> {
    send_at.as_deref().map(parse_send_at).transpose()
}

/// `send_draft`: send a saved draft as it is, through the Outbox (Undo
/// Send applies), now or at `send_at`; the saved copy is removed once it is
/// queued.
pub async fn send_draft(ctx: &Ctx, id: String, send_at: Option<String>) -> AppResult<OutboxDto> {
    let at = send_time(send_at)?;
    let found = find_draft(ctx, &id).await?;
    let mut draft = outbox::draft_from_saved(ctx, &found).await?;
    draft.send_at = at;
    Box::pin(outbox::send_message(ctx, draft)).await
}

/// `send_email`: write and send a new message in one step, with files
/// attached by path and the account's signature (unless `signature` is
/// false). It waits in the Outbox, where it can be undone, then sends.
#[allow(clippy::too_many_arguments, reason = "one per field of the message")]
pub async fn send_email(
    ctx: &Ctx,
    from: Option<String>,
    to: String,
    cc: Option<String>,
    bcc: Option<String>,
    subject: String,
    body: String,
    html: Option<String>,
    attachment_paths: Option<Vec<String>>,
    signature: Option<bool>,
    send_at: Option<String>,
) -> AppResult<OutboxDto> {
    let at = send_time(send_at)?;
    let account = account_for(ctx, from.as_deref())?;
    let mut draft = blank(account.id.clone());
    draft.to = addresses("To", Some(to))?;
    draft.cc = addresses("Cc", cc)?;
    draft.bcc = addresses("Bcc", bcc)?;
    if draft.to.trim().is_empty() && draft.cc.trim().is_empty() && draft.bcc.trim().is_empty() {
        return Err(AppError::invalid("Say who the message is to."));
    }
    draft.subject = subject;
    let block = signature_block(ctx, &account.id, false, signature)?;
    (draft.body_text, draft.body_html) = bodies(&body, html.as_deref(), &block, "", None);
    draft.attachments = attach_paths(ctx, attachment_paths).await?;
    draft.send_at = at;
    Box::pin(outbox::send_message(ctx, draft)).await
}

/// The message being answered: its stored fields and its text.
struct Original {
    stored: mail_store::StoredMessage,
    text: String,
}

async fn original(ctx: &Ctx, id: &str) -> AppResult<Original> {
    let state = &ctx.state;
    let stored = state.store.get_message(id)?;
    let raw = sync::body_now(state, id).await?;
    let shown = crate::security::shown_bytes(state, id, raw)?;
    let body = parse_body(&shown)?;
    let text = match (&body.text, &body.html) {
        (Some(text), _) => text.clone(),
        (None, Some(html)) => {
            mail_core::rich::html_to_text(&sanitize_html(html, RemoteContent::Block).html)
        }
        (None, None) => String::new(),
    };
    Ok(Original { stored, text })
}

/// The original's attachments that may be sent, and the names of those
/// that may not (programs and scripts, which sending would refuse).
async fn sendable(attachments: Vec<DraftAttachment>) -> (Vec<DraftAttachment>, Vec<String>) {
    let mut kept = Vec::new();
    let mut skipped = Vec::new();
    for attachment in attachments {
        let allowed = match tokio::fs::read(&attachment.path).await {
            Ok(data) => {
                mail_core::attachment_policy::check_outgoing(&attachment.file_name, &data).is_ok()
            }
            Err(_) => false,
        };
        if allowed {
            kept.push(attachment);
        } else {
            skipped.push(attachment.file_name);
        }
    }
    (kept, skipped)
}

/// Save it as a draft, or queue it to send.
async fn finish(
    ctx: &Ctx,
    draft: Draft,
    send: bool,
    skipped_attachments: Vec<String>,
) -> AppResult<ComposeResult> {
    if send || draft.send_at.is_some() {
        if draft.to.trim().is_empty() && draft.cc.trim().is_empty() && draft.bcc.trim().is_empty() {
            return Err(AppError::invalid("Say who the message is to."));
        }
        Ok(ComposeResult {
            draft: None,
            queued: Some(Box::pin(outbox::send_message(ctx, draft)).await?),
            skipped_attachments,
        })
    } else {
        Ok(ComposeResult {
            draft: Some(save(ctx, draft).await?),
            queued: None,
            skipped_attachments,
        })
    }
}

/// `reply_to_message`: answer a message (everyone on it with `replyAll`),
/// in its conversation, with the original quoted underneath (unless
/// `quote` is false) and the account's reply signature. Saved as a draft
/// unless `send` is true; then it waits in the Outbox, where it can be
/// undone. `includeAttachments` sends the original's attachments back too.
#[allow(clippy::too_many_arguments, reason = "one per choice a reply offers")]
pub async fn reply_to_message(
    ctx: &Ctx,
    id: String,
    body: String,
    html: Option<String>,
    reply_all: Option<bool>,
    attachment_paths: Option<Vec<String>>,
    include_attachments: Option<bool>,
    quote: Option<bool>,
    signature: Option<bool>,
    send: Option<bool>,
    send_at: Option<String>,
) -> AppResult<ComposeResult> {
    let at = send_time(send_at)?;
    let source = original(ctx, &id).await?;
    let stored = &source.stored;
    let account = ctx.state.store.get_account(&stored.item.account_id)?;
    let mine: Vec<String> = ctx
        .state
        .store
        .list_accounts()?
        .into_iter()
        .map(|a| a.email)
        .collect();
    let recipients = reply_recipients(
        &ReplySource {
            from: stored.item.from.clone(),
            reply_to: stored.reply_to.clone(),
            to: stored.item.to.clone(),
            cc: stored.cc.clone(),
        },
        &mine,
        reply_all.unwrap_or(false),
    );
    let mut draft = blank(account.id.clone());
    draft.to = people(&recipients.to);
    draft.cc = people(&recipients.cc);
    draft.subject = reply_subject(&stored.item.subject);
    let (in_reply_to, references) =
        thread_headers(stored.message_id_header.as_deref(), &stored.references);
    draft.in_reply_to = in_reply_to;
    draft.references = references;
    draft.reply_to_message_id = Some(stored.item.id.clone());
    draft.send_at = at;
    let author = stored.item.from.as_ref().map_or_else(
        || "someone".to_owned(),
        |f| f.name.clone().unwrap_or_else(|| f.address.clone()),
    );
    let date = when(stored.item.date);
    let (quoted, quoted_html) = if quote.unwrap_or(true) {
        let header = format!("On {date}, {author} wrote:");
        (
            quote_for_reply(&source.text, &author, &date),
            Some(format!(
                "<blockquote {}><p>{}</p><div style=\"white-space:pre-wrap\">{}</div></blockquote>",
                mail_core::rich::QUOTE_MARKER,
                escape_html(&header),
                escape_html(&source.text)
            )),
        )
    } else {
        (String::new(), None)
    };
    let block = signature_block(ctx, &account.id, true, signature)?;
    (draft.body_text, draft.body_html) = bodies(
        &body,
        html.as_deref(),
        &block,
        &quoted,
        quoted_html.as_deref(),
    );
    let mut skipped = Vec::new();
    if include_attachments.unwrap_or(false) {
        (draft.attachments, skipped) =
            sendable(outbox::attachments_for_draft(ctx, stored.item.id.clone()).await?).await;
    }
    draft
        .attachments
        .extend(attach_paths(ctx, attachment_paths).await?);
    finish(ctx, draft, send.unwrap_or(false), skipped).await
}

/// `forward_message`: send a message on, with its attachments (unless
/// `includeAttachments` is false), the original underneath a "Forwarded
/// message" header, and the account's reply signature. Saved as a draft
/// unless `send` is true; then it waits in the Outbox, where it can be
/// undone.
#[allow(clippy::too_many_arguments, reason = "one per choice a forward offers")]
pub async fn forward_message(
    ctx: &Ctx,
    id: String,
    to: String,
    cc: Option<String>,
    bcc: Option<String>,
    body: Option<String>,
    html: Option<String>,
    attachment_paths: Option<Vec<String>>,
    include_attachments: Option<bool>,
    signature: Option<bool>,
    send: Option<bool>,
    send_at: Option<String>,
) -> AppResult<ComposeResult> {
    let at = send_time(send_at)?;
    let source = original(ctx, &id).await?;
    let stored = &source.stored;
    let account = ctx.state.store.get_account(&stored.item.account_id)?;
    let mut draft = blank(account.id.clone());
    draft.send_at = at;
    draft.to = addresses("To", Some(to))?;
    draft.cc = addresses("Cc", cc)?;
    draft.bcc = addresses("Bcc", bcc)?;
    draft.subject = forward_subject(&stored.item.subject);
    draft.references = thread_headers(stored.message_id_header.as_deref(), &stored.references).1;
    let from = stored
        .item
        .from
        .as_ref()
        .map(|f| people(std::slice::from_ref(f)))
        .unwrap_or_default();
    let date = when(stored.item.date);
    let header = mail_core::compose::forward_header(
        &from,
        &date,
        &stored.item.subject,
        &people(&stored.item.to),
    );
    let quoted = format!("{header}{}", source.text);
    let quoted_html = format!(
        "<div {}><div style=\"white-space:pre-wrap\">{}</div><div style=\"white-space:pre-wrap\">{}</div></div>",
        mail_core::rich::QUOTE_MARKER,
        escape_html(header.trim()),
        escape_html(&source.text)
    );
    let block = signature_block(ctx, &account.id, true, signature)?;
    (draft.body_text, draft.body_html) = bodies(
        &body.unwrap_or_default(),
        html.as_deref(),
        &block,
        &quoted,
        Some(&quoted_html),
    );
    let mut skipped = Vec::new();
    if include_attachments.unwrap_or(true) {
        (draft.attachments, skipped) =
            sendable(outbox::attachments_for_draft(ctx, stored.item.id.clone()).await?).await;
    }
    draft
        .attachments
        .extend(attach_paths(ctx, attachment_paths).await?);
    finish(ctx, draft, send.unwrap_or(false), skipped).await
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn bodies_put_the_signature_between_the_words_and_the_original() {
        let (text, html) = bodies(
            "Thanks!\n",
            None,
            "-- \nDon",
            "\n\nOn Mon, Ann wrote:\n> Hi\n",
            None,
        );
        assert_eq!(text, "Thanks!\n\n-- \nDon\n\nOn Mon, Ann wrote:\n> Hi\n");
        assert!(html.is_none());
        let (_, html) = bodies(
            "x",
            Some("<p>Thanks</p>"),
            "",
            "",
            Some("<blockquote data-mocky-quote>q</blockquote>"),
        );
        assert_eq!(
            html.as_deref(),
            Some("<p>Thanks</p><blockquote data-mocky-quote>q</blockquote>")
        );
    }

    #[test]
    fn html_is_escaped_for_the_quote() {
        assert_eq!(escape_html("<b>&\"x\""), "&lt;b&gt;&amp;&quot;x&quot;");
    }

    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use base64::Engine as _;
    use mail_core::outbox::OutboxState;
    use mail_store::{MessageFlags, NewAccount, NewFolder};

    use crate::extract::tests::{tiny_pdf, zip_of};

    /// An account with an Inbox, Drafts and Trash, a message from a client
    /// with a PDF, a Word file and a program attached, and a saved draft.
    pub(crate) struct Fixture {
        pub ctx: Ctx,
        pub message: String,
        pub draft: String,
        /// A folder for the user's own files, outside the app's.
        pub files: PathBuf,
    }

    fn wrapped(bytes: &[u8]) -> String {
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        encoded
            .as_bytes()
            .chunks(76)
            .map(|c| String::from_utf8_lossy(c).into_owned())
            .collect::<Vec<_>>()
            .join("\r\n")
    }

    fn part(name: &str, mime: &str, bytes: &[u8]) -> String {
        format!(
            "--b1\r\nContent-Type: {mime}; name=\"{name}\"\r\nContent-Disposition: attachment; filename=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
            wrapped(bytes)
        )
    }

    #[allow(clippy::too_many_lines, reason = "one message, built in full")]
    pub(crate) fn fixture() -> Fixture {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::temp_dir().join(format!(
            "mm-assistant-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&base);
        let files = base.join("files");
        std::fs::create_dir_all(&files).unwrap();
        let state = crate::AppState::new(
            mail_store::Store::open_in_memory().unwrap(),
            Arc::new(mail_sync::secrets::MemoryStore::default()),
            base.join("cache"),
        );
        let server = mail_store::ServerConfig {
            host: "mail.example".into(),
            port: 993,
            security: mail_store::Security::Tls,
        };
        let account = state
            .store
            .insert_account(&NewAccount {
                email: "don@mocky.co.ke".into(),
                display_name: "Don".into(),
                auth: mail_store::AuthKind::Password,
                color: "#2450c8".into(),
                imap: server.clone(),
                smtp: server,
                size_limit_bytes: None,
                created_at: 0,
            })
            .unwrap();
        let folder = |path: &str, role: FolderRole| {
            state
                .store
                .upsert_folder(
                    &account.id,
                    &NewFolder {
                        path,
                        name: path,
                        role,
                        delimiter: Some("/"),
                    },
                )
                .unwrap()
        };
        let inbox = folder("INBOX", FolderRole::Inbox);
        let drafts = folder("Drafts", FolderRole::Drafts);
        folder("Trash", FolderRole::Trash);
        let docx = zip_of(&[(
            "word/document.xml",
            "<w:document><w:body><w:p><w:r><w:t>Payment within 30 days</w:t></w:r></w:p></w:body></w:document>",
        )]);
        let raw = format!(
            "From: Ann Client <ann@client.example>\r\nTo: Don <don@mocky.co.ke>\r\nCc: Peter <peter@client.example>\r\nSubject: Quotation\r\nMessage-ID: <q1@client.example>\r\nDate: Mon, 07 Dec 2026 10:00:00 +0000\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n--b1\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nPlease see the attached quotation.\r\n{}{}{}{}--b1--\r\n",
            part(
                "quote.pdf",
                "application/pdf",
                &tiny_pdf("Total KES 120000")
            ),
            part(
                "terms.docx",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                &docx
            ),
            part(
                "setup.exe",
                "application/octet-stream",
                b"MZ\x90\x00\x03\x00\x00\x00"
            ),
            part("logo.png", "image/png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"),
        );
        let store = |folder: &str, uid: u32, raw: &[u8]| {
            let summary = mail_core::message::parse_summary(raw).unwrap();
            let id = state
                .store
                .upsert_message(
                    folder,
                    uid,
                    &summary,
                    MessageFlags::default(),
                    u64::try_from(raw.len()).unwrap(),
                )
                .unwrap();
            crate::sync::cache_body(&state, &id, raw).unwrap();
            id
        };
        let message = store(&inbox, 1, raw.as_bytes());
        let draft = store(
            &drafts,
            1,
            b"From: Don <don@mocky.co.ke>\r\nTo: ann@client.example\r\nSubject: Site visit\r\nMessage-ID: <d1@mocky.co.ke>\r\nDate: Mon, 07 Dec 2026 11:00:00 +0000\r\nContent-Type: text/plain\r\n\r\nSee you at ten.\r\n",
        );
        let ctx = Ctx::new(
            Arc::new(state),
            Arc::new(crate::host::NoHost),
            tokio::runtime::Handle::current(),
        );
        Fixture {
            ctx,
            message,
            draft,
            files,
        }
    }

    fn queued_at(ctx: &Ctx, id: &str) -> (u64, String) {
        let queued = ctx.state.store.get_outbox(id).unwrap();
        let OutboxState::Queued {
            next_attempt_at, ..
        } = queued.entry.item.state
        else {
            panic!("not queued");
        };
        (
            next_attempt_at.saturating_sub(queued.entry.created_at),
            String::from_utf8_lossy(&queued.raw).into_owned(),
        )
    }

    #[tokio::test]
    async fn a_reply_from_a_program_is_threaded_quoted_attached_and_can_be_undone() {
        let f = fixture();
        let brochure = f.files.join("brochure.pdf");
        std::fs::write(&brochure, tiny_pdf("Our brochure")).unwrap();
        let program = f.ctx.for_automation();
        let result = Box::pin(reply_to_message(
            &program,
            f.message.clone(),
            "Thanks Ann, the terms are fine.".into(),
            None,
            Some(true),
            Some(vec![brochure.display().to_string()]),
            None,
            None,
            None,
            Some(true),
            None,
        ))
        .await
        .unwrap();
        assert!(result.draft.is_none());
        let queued = result.queued.unwrap();
        let (wait, raw) = queued_at(&f.ctx, &queued.id);
        // Undo Send is 5 seconds by default; a program's message waits longer.
        assert_eq!(wait, crate::outbox::AUTOMATION_UNDO_SECS);
        assert!(raw.contains("In-Reply-To: <q1@client.example>"), "{raw}");
        assert!(raw.contains("Subject: Re: Quotation"));
        assert!(raw.contains("ann@client.example") && raw.contains("peter@client.example"));
        assert!(!raw.contains("To: Don") && !raw.contains("Cc: Don"));
        assert!(raw.contains("brochure.pdf"));
        assert!(raw.contains("> Please see the attached quotation."));
        // It can't be pushed out before its time by a program...
        let early = crate::outbox::outbox_send_now(&program, queued.id.clone());
        assert_eq!(early.err().map(|e| e.kind), Some("invalid"));
        // ...but the user can.
        crate::outbox::outbox_send_now(&f.ctx, queued.id).unwrap();
    }

    #[tokio::test]
    async fn the_apps_own_sends_keep_the_users_undo_time() {
        let f = fixture();
        let sent = send_email(
            &f.ctx,
            None,
            "ann@client.example".into(),
            None,
            None,
            "Hello".into(),
            "Hi".into(),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(queued_at(&f.ctx, &sent.id).0, 5);
    }

    #[test]
    fn send_later_times_are_read_as_assistants_write_them() {
        use chrono::TimeZone as _;
        assert_eq!(parse_send_at("1796800000").unwrap(), 1_796_800_000);
        assert_eq!(
            parse_send_at("2026-12-10T09:00:00+03:00").unwrap(),
            1_796_882_400
        );
        assert_eq!(
            parse_send_at(" 2026-12-10T06:00:00Z ").unwrap(),
            1_796_882_400
        );
        // Without a zone: this computer's time.
        let local = chrono::Local
            .with_ymd_and_hms(2026, 12, 10, 9, 0, 0)
            .earliest()
            .unwrap()
            .timestamp();
        let local = u64::try_from(local).unwrap();
        for text in [
            "2026-12-10T09:00",
            "2026-12-10T09:00:00",
            "2026-12-10 09:00",
            "2026-12-10 09:00:00",
        ] {
            assert_eq!(parse_send_at(text).unwrap(), local, "{text}");
        }
        for bad in [
            "",
            "tomorrow morning",
            "2026-13-40T09:00",
            "1960-01-01T00:00:00Z",
            "-5",
            "99999999999999999999999",
        ] {
            let error = parse_send_at(bad).unwrap_err();
            assert_eq!(error.kind, "invalid", "{bad}");
        }
    }

    #[tokio::test]
    async fn an_assistant_can_schedule_a_message_a_reply_and_a_saved_draft() {
        let f = fixture();
        let program = f.ctx.for_automation();
        let at = crate::state::now() + 86_400;
        let sent = send_email(
            &program,
            None,
            "ann@client.example".into(),
            None,
            None,
            "Tomorrow".into(),
            "Hi".into(),
            None,
            None,
            None,
            Some(at.to_string()),
        )
        .await
        .unwrap();
        assert_eq!(
            queued_at(&f.ctx, &sent.id).0,
            at - sent_created(&f.ctx, &sent.id)
        );
        // A reply with a time is sent, even without send: true.
        let replied = Box::pin(reply_to_message(
            &program,
            f.message.clone(),
            "Will do.".into(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(at.to_string()),
        ))
        .await
        .unwrap();
        assert!(replied.draft.is_none());
        let queued = replied.queued.unwrap();
        assert_eq!(
            serde_json::to_value(&queued).unwrap()["scheduledFor"],
            json!(at)
        );
        let draft = send_draft(&program, f.draft.clone(), Some(at.to_string()))
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(&draft).unwrap()["scheduledFor"],
            json!(at)
        );
        assert_eq!(f.ctx.state.store.list_outbox().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn a_bad_or_passed_time_from_an_assistant_sends_nothing() {
        let f = fixture();
        for when in ["next week".to_owned(), "2020-01-01T09:00:00Z".to_owned()] {
            let error = send_email(
                &f.ctx,
                None,
                "ann@client.example".into(),
                None,
                None,
                "x".into(),
                "y".into(),
                None,
                None,
                None,
                Some(when.clone()),
            )
            .await
            .unwrap_err();
            assert_eq!(error.kind, "invalid", "{when}");
            let forward = Box::pin(forward_message(
                &f.ctx,
                f.message.clone(),
                "peter@client.example".into(),
                None,
                None,
                None,
                None,
                None,
                Some(false),
                None,
                None,
                Some(when),
            ))
            .await;
            assert_eq!(forward.err().map(|e| e.kind), Some("invalid"));
        }
        assert!(f.ctx.state.store.list_outbox().unwrap().is_empty());
        // The draft is still in Drafts: nothing was sent from it.
        assert!(
            send_draft(&f.ctx, f.draft.clone(), Some("soon".into()))
                .await
                .is_err()
        );
        assert!(get_draft(&f.ctx, f.draft.clone()).await.is_ok());
    }

    fn sent_created(ctx: &Ctx, id: &str) -> u64 {
        ctx.state.store.get_outbox(id).unwrap().entry.created_at
    }

    #[tokio::test]
    async fn a_forward_carries_the_attachments_that_can_be_sent() {
        let f = fixture();
        let result = Box::pin(forward_message(
            &f.ctx.for_automation(),
            f.message.clone(),
            "accounts@mocky.co.ke".into(),
            None,
            None,
            Some("For your records.".into()),
            None,
            None,
            None,
            None,
            Some(true),
            None,
        ))
        .await
        .unwrap();
        assert_eq!(result.skipped_attachments, vec!["setup.exe".to_owned()]);
        let (_, raw) = queued_at(&f.ctx, &result.queued.unwrap().id);
        assert!(raw.contains("Subject: Fwd: Quotation"));
        assert!(raw.contains("quote.pdf") && raw.contains("terms.docx"));
        assert!(!raw.contains("setup.exe"));
        assert!(raw.contains("Forwarded message"));
    }

    #[tokio::test]
    async fn sending_needs_a_recipient_and_a_known_account() {
        let f = fixture();
        let none = send_email(
            &f.ctx,
            None,
            String::new(),
            None,
            None,
            "x".into(),
            "y".into(),
            None,
            None,
            None,
            None,
        )
        .await;
        assert_eq!(none.err().map(|e| e.kind), Some("invalid"));
        let unknown = send_email(
            &f.ctx,
            Some("nobody@else.example".into()),
            "ann@client.example".into(),
            None,
            None,
            "x".into(),
            "y".into(),
            None,
            None,
            None,
            None,
        )
        .await;
        assert_eq!(unknown.err().map(|e| e.kind), Some("invalid"));
        let bad = send_email(
            &f.ctx,
            None,
            "not an address".into(),
            None,
            None,
            "x".into(),
            "y".into(),
            None,
            None,
            None,
            None,
        )
        .await;
        assert_eq!(bad.err().map(|e| e.kind), Some("invalid"));
    }

    #[tokio::test]
    async fn drafts_are_found_by_id_or_message_id_and_others_are_refused() {
        let f = fixture();
        let by_id = get_draft(&f.ctx, f.draft.clone()).await.unwrap();
        assert_eq!(by_id.draft_message_id.as_deref(), Some("d1@mocky.co.ke"));
        assert_eq!(by_id.to, "ann@client.example");
        assert!(by_id.body_text.contains("See you at ten."));
        let by_header = get_draft(&f.ctx, "<d1@mocky.co.ke>".into()).await.unwrap();
        assert_eq!(by_header.subject, "Site visit");
        let not_a_draft = get_draft(&f.ctx, f.message.clone()).await;
        assert_eq!(not_a_draft.err().map(|e| e.kind), Some("invalid"));
        let listed = list_drafts(&f.ctx, None, None, None).unwrap();
        assert_eq!(listed.total, 1);
        assert_eq!(listed.items[0].id, f.draft);
        // Sending it queues it.
        let queued = send_draft(&f.ctx, f.draft.clone(), None).await.unwrap();
        assert!(
            queued_at(&f.ctx, &queued.id)
                .1
                .contains("Subject: Site visit")
        );
    }

    #[tokio::test]
    async fn deleting_a_draft_moves_it_to_trash() {
        let f = fixture();
        delete_draft(&f.ctx, f.draft.clone()).await.unwrap();
        let moved = f.ctx.state.store.get_message(&f.draft).unwrap();
        let folder = f.ctx.state.store.get_folder(&moved.item.folder_id).unwrap();
        assert_eq!(folder.role, FolderRole::Trash);
    }

    #[tokio::test]
    async fn search_finds_mail_in_every_account() {
        let f = fixture();
        let found =
            search_messages(&f.ctx, "subject:quotation".into(), None, None, None, None).unwrap();
        assert_eq!(found.total, 1);
        assert_eq!(found.items[0].id, f.message);
        let none =
            search_messages(&f.ctx, "from:nobody".into(), None, Some(500), None, None).unwrap();
        assert_eq!(none.total, 0);
    }
}
