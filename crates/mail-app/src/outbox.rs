//! Sending: drafts become outbox entries, and one background worker sends
//! them with `mail-core`'s retry rules. Every state change is saved before
//! the next network step, so a crash can't lose or double-send a message.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use mail_core::compose::parse_address_list;
use mail_core::folders::FolderRole;
use mail_core::importance::Importance;
use mail_core::limits::estimate_message_size;
use mail_core::message::{
    Mailbox, attachment_bytes, make_preview, parse_body, parse_summary, safe_file_name,
};
use mail_core::outbox::{OutboxItem, OutboxState, RetryPolicy, SendOutcome};
use mail_core::sanitize::{RemoteContent, embed_inline_images, sanitize_html};
use mail_core::signature::html_with_signature;
use mail_store::{Account, AuthKind, NewOutbox, OutboxEntry};
use mail_sync::imap::ImapConnection;
use mail_sync::outgoing::{
    InlineImage, OutgoingAttachment, OutgoingMessage, build, mime_for_file_name, with_bcc_header,
};
use mail_sync::smtp;
use serde::{Deserialize, Serialize};

use crate::Ctx;
use crate::attachments::MAX_ATTACHMENT_BYTES;
use crate::convert::to_sync;
use crate::credentials;
use crate::error::{AppError, AppResult};
use crate::events;
use crate::mail::DraftAttachment;
use crate::state::{AppState, lock, now};
use crate::sync::{self, Op};

/// Size limit when the account doesn't say (most providers allow 25 MB).
const DEFAULT_LIMIT: u64 = 25 * 1024 * 1024;
/// Largest single attachment read from disk.
/// Longest the worker sleeps between checks.
const MAX_IDLE: Duration = Duration::from_secs(30);

/// A message as written in compose (`Draft` in `docs/ipc.md`).
#[allow(
    clippy::struct_field_names,
    reason = "field names mirror the IPC contract"
)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub(crate) account_id: String,
    pub(crate) to: String,
    pub(crate) cc: String,
    pub(crate) bcc: String,
    pub(crate) subject: String,
    pub(crate) body_text: String,
    pub(crate) in_reply_to: Option<String>,
    pub(crate) references: Vec<String>,
    pub(crate) attachments: Vec<DraftAttachment>,
    pub(crate) reply_to_message_id: Option<String>,
    /// Message-ID of the saved draft this replaces.
    #[serde(default)]
    pub(crate) draft_message_id: Option<String>,
    /// High or low importance, sent as headers; normal sends none.
    #[serde(default)]
    pub(crate) importance: Importance,
    /// Rich-text compose: the HTML as written. Sent cleaned, with a
    /// plain-text part made from it; `body_text` is then only a fallback.
    #[serde(default)]
    pub(crate) body_html: Option<String>,
    /// Ask for a read receipt (`Disposition-Notification-To`: the account).
    #[serde(default)]
    pub(crate) request_read_receipt: bool,
    /// Sign it; left out: as Settings `signByDefault` says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sign: Option<bool>,
    /// Encrypt it to every recipient and the sender; left out: as Settings
    /// `encryptWhenPossible` says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) encrypt: Option<bool>,
    /// S/MIME or `OpenPGP`; left out: the account's preferred kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) security_kind: Option<mail_sync::security::SecurityKind>,
    /// Send later: when to send it (Unix seconds, or a date and time as text,
    /// as [`crate::assistant::parse_send_at`] reads it). Left out: at once.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "send_at_from"
    )]
    pub(crate) send_at: Option<u64>,
}

/// `sendAt` as seconds or as text (from the command line or an assistant).
fn send_at_from<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error as _;
    match Option::<serde_json::Value>::deserialize(deserializer)? {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::Number(n)) => n
            .as_u64()
            .map(Some)
            .ok_or_else(|| D::Error::custom("sendAt must be a time from 1970 on.")),
        Some(serde_json::Value::String(text)) => crate::assistant::parse_send_at(&text)
            .map(Some)
            .map_err(|e| D::Error::custom(e.message)),
        Some(_) => Err(D::Error::custom(
            "sendAt must be a date and time, or Unix seconds.",
        )),
    }
}

impl Draft {
    /// What it asks of signing and encrypting.
    fn security(&self) -> crate::security::Choice {
        crate::security::Choice {
            sign: self.sign,
            encrypt: self.encrypt,
            kind: self.security_kind,
        }
    }

    /// The subject as typed.
    #[must_use]
    pub fn subject(&self) -> &str {
        &self.subject
    }
}

/// What a rich-text draft sends: the HTML document, its plain text, and
/// the pictures inside it (pasted ones and the signature's).
struct RichParts {
    html: String,
    text: String,
    inline_images: Vec<InlineImage>,
}

/// Whether `haystack` already has `needle`'s lines, whole and one after
/// another (spacing ignored): the signature written into the HTML as text.
fn has_lines(haystack: &str, needle: &str) -> bool {
    let lines = |s: &str| -> Vec<String> {
        s.lines()
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|line| !line.is_empty())
            .collect()
    };
    let needle = lines(needle);
    !needle.is_empty() && lines(haystack).windows(needle.len()).any(|w| w == needle)
}

/// The rich-text body: compose HTML cleaned, the signature put in (the one
/// its `data-mocky-signature` place names, else one whose plain block is
/// still in `body_text`, unless the HTML already shows it), and a text part.
fn rich_parts(
    state: &AppState,
    account_id: &str,
    draft: &Draft,
    html: &str,
) -> AppResult<RichParts> {
    let clean = mail_core::rich::clean(html);
    let named = match clean.signature_placeholder().filter(|id| !id.is_empty()) {
        Some(id) => crate::signatures::by_id(state, account_id, &id)?,
        None => None,
    };
    let named = match named {
        Some(named) => Some(named),
        None => {
            crate::signatures::in_body_named(state, account_id, &draft.body_text)?.filter(|named| {
                clean.signature_placeholder().is_some()
                    || !has_lines(&clean.text(), &named.signature.text)
            })
        }
    };
    let rich = mail_core::rich::finish(
        &clean,
        named
            .as_ref()
            .map(|named| (&named.signature, Some(named.id.as_str()))),
    )
    .map_err(|e| AppError::new("too_large", e.to_string()))?;
    let mut inline_images: Vec<InlineImage> = rich
        .inline_images
        .into_iter()
        .map(|image| InlineImage {
            content_id: image.content_id,
            mime_type: image.mime_type,
            data: image.data,
        })
        .collect();
    if let Some(named) = &named {
        inline_images.extend(crate::signatures::inline_image(&named.signature));
    }
    Ok(RichParts {
        html: rich.html,
        text: rich.text,
        inline_images,
    })
}

/// An outbox row for the interface (`OutboxEntry` in `docs/ipc.md`).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxDto {
    pub(crate) id: String,
    account_id: String,
    to: Vec<Mailbox>,
    subject: String,
    preview: String,
    created_at: u64,
    attempts: u32,
    status: OutboxState,
    progress: Option<f64>,
    /// Send later, still waiting for its time: that time. Null otherwise
    /// (sent at once, sent early with Send now, or being retried).
    scheduled_for: Option<u64>,
}

/// Convert a stored entry for the interface.
#[must_use]
pub fn dto(entry: &OutboxEntry) -> OutboxDto {
    OutboxDto {
        id: entry.id.clone(),
        account_id: entry.account_id.clone(),
        to: entry.to.clone(),
        subject: entry.subject.clone(),
        preview: entry.preview.clone(),
        created_at: entry.created_at,
        attempts: entry.item.attempts,
        status: entry.item.state.clone(),
        progress: None,
        scheduled_for: entry.item.waiting_for_time(),
    }
}

/// Send later: the furthest ahead a message can be scheduled.
pub const MAX_SEND_LATER_SECS: u64 = 366 * 24 * 60 * 60;
/// Send later: how far in the past a chosen time may be (the clock moved on
/// while the message was being finished) and still send, at once.
pub const SEND_LATER_GRACE_SECS: u64 = 5 * 60;

/// Check a send-later time against `now`.
///
/// # Errors
/// `invalid` when the time has clearly passed or is more than a year away.
pub fn check_send_at(at: u64, now: u64) -> AppResult<()> {
    if at.saturating_add(SEND_LATER_GRACE_SECS) < now {
        return Err(AppError::invalid(
            "That time has already passed. Pick a later time, or send it now.",
        ));
    }
    if at > now.saturating_add(MAX_SEND_LATER_SECS) {
        return Err(AppError::invalid(
            "Messages can be scheduled up to a year ahead. Pick an earlier time.",
        ));
    }
    Ok(())
}

fn limit_for(account: &Account) -> u64 {
    account.size_limit_bytes.unwrap_or(DEFAULT_LIMIT)
}

fn field(name: &str, value: &str) -> AppResult<Vec<Mailbox>> {
    parse_address_list(value).map_err(|e| AppError::invalid(format!("{name}: {e}")))
}

async fn check_picked(state: &AppState, attachment: &DraftAttachment) -> AppResult<(PathBuf, u64)> {
    let path = PathBuf::from(&attachment.path);
    if !lock(&state.picked_files).contains(&path) {
        return Err(AppError::invalid("Attach files with the Attach button."));
    }
    let size = tokio::fs::metadata(&path)
        .await
        .map_err(|_| {
            AppError::invalid(format!("{} can't be read any more.", attachment.file_name))
        })?
        .len();
    if size > MAX_ATTACHMENT_BYTES {
        return Err(AppError::new(
            "too_large",
            format!("{} is too large to attach.", attachment.file_name),
        ));
    }
    Ok((path, size))
}

fn size_error(estimated: u64, limit: u64) -> AppError {
    let mb = |b: u64| b.div_ceil(1024 * 1024);
    AppError::new(
        "too_large",
        format!(
            "This message is about {} MB once sent; this account accepts up to {} MB.",
            mb(estimated),
            mb(limit)
        ),
    )
}

fn byte_len(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(u64::MAX)
}

/// Estimated size of a draft and the limit, checked. A rich-text draft's
/// body is made here (it is what gets measured) and handed back.
async fn measure(
    state: &AppState,
    draft: &Draft,
) -> AppResult<(Account, u64, u64, Option<RichParts>)> {
    let account = state.store.get_account(&draft.account_id)?;
    let limit = limit_for(&account);
    let mut sizes = Vec::new();
    for attachment in &draft.attachments {
        sizes.push(check_picked(state, attachment).await?.1);
    }
    let (body_len, rich) = if let Some(html) = draft.body_html.as_deref() {
        // Far too big to be worth cleaning first.
        let raw = byte_len(html.len());
        if raw > limit.saturating_mul(2) {
            return Err(size_error(estimate_message_size(raw, &sizes), limit));
        }
        let rich = rich_parts(state, &account.id, draft, html)?;
        sizes.extend(rich.inline_images.iter().map(|i| byte_len(i.data.len())));
        (
            byte_len(rich.html.len()).saturating_add(byte_len(rich.text.len())),
            Some(rich),
        )
    } else {
        // The signature picture travels inside the message.
        if let Some(image) =
            crate::signatures::in_body(state, &account.id, &draft.body_text)?.and_then(|s| s.image)
        {
            sizes.push(byte_len(image.data.len()));
        }
        (byte_len(draft.body_text.len()), None)
    };
    let estimated = estimate_message_size(body_len, &sizes);
    if estimated > limit {
        return Err(size_error(estimated, limit));
    }
    Ok((account, estimated, limit, rich))
}

async fn prepare(state: &AppState, draft: &Draft) -> AppResult<(Account, OutgoingMessage)> {
    let (account, _, _, rich) = measure(state, draft).await?;
    let mut attachments = Vec::new();
    for attachment in &draft.attachments {
        let (path, _) = check_picked(state, attachment).await?;
        let file_name = safe_file_name(&attachment.file_name);
        let data = tokio::fs::read(&path).await?;
        // Again here: forwarded attachments and restored drafts weren't picked.
        mail_core::attachment_policy::check_outgoing(&file_name, &data)
            .map_err(|refusal| AppError::invalid(refusal.to_string()))?;
        attachments.push(OutgoingAttachment {
            mime_type: mime_for_file_name(&file_name).to_owned(),
            file_name,
            data,
        });
    }
    let (body_text, body_html, inline_images) = if let Some(rich) = rich {
        (rich.text, Some(rich.html), rich.inline_images)
    } else {
        // The account signature whose block is still in the body as compose put it.
        let signature = crate::signatures::in_body(state, &account.id, &draft.body_text)?;
        let body_html = signature
            .as_ref()
            .and_then(|signature| html_with_signature(&draft.body_text, signature))
            // No signature: formatted writing still goes out as HTML too.
            .or_else(|| {
                mail_core::formatting::has_formatting(&draft.body_text)
                    .then(|| mail_core::formatting::html_document(&draft.body_text))
            });
        let inline_images = match (&body_html, &signature) {
            (Some(_), Some(signature)) => crate::signatures::inline_image(signature)
                .into_iter()
                .collect(),
            _ => Vec::new(),
        };
        (draft.body_text.clone(), body_html, inline_images)
    };
    let message = OutgoingMessage {
        from: Mailbox {
            name: Some(account.display_name.clone()),
            address: account.email.clone(),
        },
        to: field("To", &draft.to)?,
        cc: field("Cc", &draft.cc)?,
        bcc: field("Bcc", &draft.bcc)?,
        subject: draft.subject.clone(),
        body_text,
        body_html,
        in_reply_to: draft.in_reply_to.clone(),
        references: draft.references.clone(),
        attachments,
        inline_images,
        importance: draft.importance,
        read_receipt_to: draft.request_read_receipt.then(|| account.email.clone()),
    };
    Ok((account, message))
}

/// Size estimate for compose.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftCheck {
    estimated_bytes: u64,
    limit_bytes: u64,
}

/// `check_draft`: validates recipients and size before sending.
pub async fn check_draft(ctx: &Ctx, draft: Draft) -> AppResult<DraftCheck> {
    let state = &ctx.state;
    for (name, value) in [("To", &draft.to), ("Cc", &draft.cc), ("Bcc", &draft.bcc)] {
        field(name, value)?;
    }
    if let Some(at) = draft.send_at {
        check_send_at(at, now())?;
    }
    let (_, estimated_bytes, limit_bytes, _) = measure(state, &draft).await?;
    Ok(DraftCheck {
        estimated_bytes,
        limit_bytes,
    })
}

pub(crate) fn folder_path(
    state: &AppState,
    account_id: &str,
    role: FolderRole,
) -> AppResult<Option<String>> {
    Ok(state
        .store
        .list_folders(account_id)?
        .into_iter()
        .find(|f| f.role == role)
        .map(|f| f.path))
}

/// The shortest time a program's message waits in the Outbox, seconds,
/// whatever Settings › Undo Send says: an AI tool's message can always be
/// taken back.
pub const AUTOMATION_UNDO_SECS: u64 = 10;

/// How long a new message waits before sending: Undo Send's setting, and
/// at least [`AUTOMATION_UNDO_SECS`] for a program's.
fn undo_delay(ctx: &Ctx) -> AppResult<u64> {
    let chosen = u64::from(crate::settings::load(&ctx.state)?.undo_send_secs);
    Ok(if ctx.from_automation() {
        chosen.max(AUTOMATION_UNDO_SECS)
    } else {
        chosen
    })
}

/// `send_message`: queue it; the worker sends it.
pub async fn send_message(ctx: &Ctx, draft: Draft) -> AppResult<OutboxDto> {
    let state = &ctx.state;
    // Checked first: a time that has passed must not queue anything.
    if let Some(at) = draft.send_at {
        check_send_at(at, now())?;
    }
    let (account, message) = prepare(state, &draft).await?;
    let built = build(&message)?;
    // Signed and encrypted (as asked) before it is queued: the Outbox and
    // the copy in Sent hold only what was sent.
    let raw = crate::security::protect_outgoing(
        state,
        &account,
        draft.security(),
        (&message.to, &message.cc, &message.bcc),
        built.raw,
        false,
    )
    .await?;
    let created_at = now();
    let id = state.store.insert_outbox(&NewOutbox {
        account_id: account.id.clone(),
        created_at,
        to: message.to.iter().chain(&message.cc).cloned().collect(),
        subject: message.subject.clone(),
        preview: make_preview(&message.body_text, mail_core::message::PREVIEW_CHARS),
        raw,
        recipients: built.recipients,
        message_id_header: Some(built.message_id),
        reply_to_message_id: draft.reply_to_message_id.clone(),
        sent_folder_hint: folder_path(state, &account.id, FolderRole::Sent)?,
        item: match draft.send_at {
            Some(at) => OutboxItem::send_later(created_at, at, undo_delay(ctx)?),
            None => OutboxItem::scheduled(created_at, undo_delay(ctx)?),
        },
    })?;
    // The message is queued. A failure tidying up the saved draft must not
    // be reported as a failed send, or the user sends it a second time.
    if let Some(old) = draft.draft_message_id.as_deref()
        && let Err(error) = remove_saved_draft(ctx, state, &account.id, old)
    {
        eprintln!("couldn't remove the saved draft of a queued message: {error}");
    }
    state.outbox_wake.notify_one();
    events::outbox_changed(ctx, state);
    Ok(dto(&state.store.get_outbox(&id)?.entry))
}

/// Forget a saved draft locally at once and remove it on the server (now,
/// or when back online).
pub(crate) fn remove_saved_draft(
    ctx: &Ctx,
    state: &AppState,
    account_id: &str,
    message_id: &str,
) -> AppResult<()> {
    let Some(drafts) = state
        .store
        .list_folders(account_id)?
        .into_iter()
        .find(|f| f.role == FolderRole::Drafts)
    else {
        return Ok(());
    };
    if let Some(local) = state
        .store
        .find_by_message_id_header(account_id, &drafts.id, message_id)?
    {
        state.store.delete_messages(&[local])?;
        events::changed(ctx, account_id, std::slice::from_ref(&drafts.id));
    }
    sync::enqueue(
        state,
        account_id,
        &Op::DeleteByMessageId {
            folder: drafts.path,
            message_id: message_id.to_owned(),
        },
    )
}

/// How a draft is marked when saved over IMAP.
const DRAFT_FLAGS: &str = "(\\Draft \\Seen)";

/// Result of `save_draft`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftSaved {
    pub(crate) draft_message_id: String,
}

/// `save_draft`: stores it in the account's Drafts folder on the server,
/// replacing the earlier saved copy, so there is only ever one.
pub async fn save_draft(ctx: &Ctx, draft: Draft) -> AppResult<DraftSaved> {
    let state = &ctx.state;
    if crate::settings::working_offline(state) {
        // The same answer as without a network, so compose keeps the draft.
        return Err(AppError::new(
            "connect",
            "You're working offline. Drafts are saved to the server once Work Offline is off.",
        ));
    }
    let (account, mut message) = prepare(state, &draft).await?;
    let bcc: Vec<String> = message.bcc.iter().map(|m| m.address.clone()).collect();
    if message.to.is_empty() && message.cc.is_empty() && message.bcc.is_empty() {
        // Drafts may have no recipients yet; the builder needs one, and Bcc
        // never reaches the stored headers.
        message.bcc.push(message.from.clone());
    }
    let built = build(&message)?;
    let path = folder_path(state, &account.id, FolderRole::Drafts)?
        .ok_or_else(|| AppError::invalid("This account has no Drafts folder."))?;
    // A draft of an encrypted message is saved encrypted to the sender
    // only (and never signed).
    let raw = crate::security::protect_outgoing(
        state,
        &account,
        draft.security(),
        (&message.to, &message.cc, &message.bcc),
        built.raw,
        true,
    )
    .await?;
    // The saved copy names the Bcc recipients, or reopening the draft
    // would lose them.
    let saved = with_bcc_header(&raw, &bcc);
    if account.is_ews() {
        crate::ews_sync::save_draft(state, &account, &path, &saved).await?;
    } else {
        let credentials = credentials::for_account(state, &account).await?;
        let mut conn = ImapConnection::connect(&to_sync(&account.imap), &credentials).await?;
        conn.append(&path, &saved, DRAFT_FLAGS).await?;
        conn.logout().await;
    }
    if let Some(old) = draft
        .draft_message_id
        .as_deref()
        .filter(|old| *old != built.message_id)
    {
        remove_saved_draft(ctx, state, &account.id, old)?;
    }
    state.wake_sync(Some(&account.id));
    Ok(DraftSaved {
        draft_message_id: built.message_id,
    })
}

/// `list_outbox`.
pub fn list_outbox(ctx: &Ctx) -> AppResult<Vec<OutboxDto>> {
    let state = &ctx.state;
    Ok(state.store.list_outbox()?.iter().map(dto).collect())
}

fn update(ctx: &Ctx, state: &AppState, id: &str, item: &OutboxItem) -> AppResult<()> {
    state.store.update_outbox_item(id, item)?;
    events::outbox_changed(ctx, state);
    Ok(())
}

/// Save `item` in place of `before`, unless something else changed it first
/// (the worker started sending, or the user acted in another view).
fn replace(
    ctx: &Ctx,
    state: &AppState,
    id: &str,
    before: &OutboxItem,
    item: &OutboxItem,
) -> AppResult<bool> {
    let replaced = state.store.replace_outbox_item(id, before, item)?;
    if replaced {
        events::outbox_changed(ctx, state);
    }
    Ok(replaced)
}

fn transition(result: Result<(), mail_core::outbox::TransitionError>) -> AppResult<()> {
    result.map_err(|e| AppError::invalid(format!("That isn't possible right now: {e}.")))
}

fn changed_meanwhile() -> AppError {
    AppError::invalid("This message changed a moment ago (it may be sending now). Try again.")
}

/// `outbox_send_now`: skip the retry wait, or retry a failed message.
pub fn outbox_send_now(ctx: &Ctx, id: String) -> AppResult<()> {
    let state = &ctx.state;
    let before = state.store.get_outbox(&id)?.entry.item;
    // A program may retry a message, but not cut short the time the user
    // has to undo it.
    if ctx.from_automation()
        && before.attempts == 0
        && matches!(before.state, OutboxState::Queued { next_attempt_at, .. } if next_attempt_at > now())
    {
        return Err(AppError::invalid(if before.waiting_for_time().is_some() {
            "This message is scheduled to send later and sends by itself at that time. Only Mocky Mail's own window can send it sooner."
        } else {
            "This message is still waiting so it can be undone; it sends by itself in a few seconds. Only Mocky Mail's own window can send it sooner."
        }));
    }
    let mut item = before.clone();
    transition(item.send_now(now()))?;
    if !replace(ctx, state, &id, &before, &item)? {
        return Err(changed_meanwhile());
    }
    state.outbox_wake.notify_one();
    Ok(())
}

/// `outbox_cancel`.
pub fn outbox_cancel(ctx: &Ctx, id: String) -> AppResult<()> {
    let state = &ctx.state;
    let before = state.store.get_outbox(&id)?.entry.item;
    let mut item = before.clone();
    transition(item.cancel())?;
    // Only if it is still exactly as checked: a send that started a moment
    // ago can't be cancelled, and must not vanish from the Outbox.
    if !state.store.delete_outbox_if(&id, &before)? {
        return Err(changed_meanwhile());
    }
    events::outbox_changed(ctx, state);
    Ok(())
}

fn join(list: &[Mailbox]) -> String {
    list.iter()
        .map(|m| match &m.name {
            Some(name) => format!("\"{}\" <{}>", name.replace('"', ""), m.address),
            None => m.address.clone(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The envelope recipients that are in neither To nor Cc: the Bcc list,
/// which the message itself never carries.
pub(crate) fn hidden_recipients(
    recipients: &[String],
    to: &[Mailbox],
    cc: &[Mailbox],
) -> Vec<String> {
    recipients
        .iter()
        .filter(|address| {
            !to.iter()
                .chain(cc)
                .any(|shown| shown.address.eq_ignore_ascii_case(address))
        })
        .cloned()
        .collect()
}

/// The Bcc recipients recorded in a message saved to Drafts or Sent (see
/// `with_bcc_header`). Messages from other people never have any.
pub(crate) fn bcc_in(raw: &[u8]) -> Vec<Mailbox> {
    let end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or(raw.len());
    let headers = String::from_utf8_lossy(raw.get(..end).unwrap_or_default());
    let mut value = String::new();
    let mut inside = false;
    for line in headers.split("\r\n") {
        if inside {
            // A folded header carries on over lines that start with a space.
            if !line.starts_with([' ', '\t']) {
                break;
            }
            value.push_str(line.trim());
        } else if let (Some(name), Some(rest)) = (line.get(..4), line.get(4..))
            && name.eq_ignore_ascii_case("bcc:")
        {
            value.push_str(rest.trim());
            inside = true;
        }
    }
    parse_address_list(&value).unwrap_or_default()
}

/// `outbox_edit`: take a queued or failed message back into compose.
/// Attachments are restored as files in the app's cache folder.
pub async fn outbox_edit(ctx: &Ctx, id: String) -> AppResult<Draft> {
    let state = &ctx.state;
    let message = state.store.get_outbox(&id)?;
    let mut item = message.entry.item.clone();
    transition(item.cancel())?;
    // Signed or encrypted when it was queued: opened with the sender's keys.
    let (shown, signed, encrypted) = crate::security::open_own_copy(state, &message.raw)?;
    let summary = parse_summary(&shown)?;
    let body = parse_body(&shown)?;
    let attachments = copy_attachments(state, &shown, &format!("outbox-{id}")).await?;
    // If sending started meanwhile, editing would make a second copy.
    if !state.store.delete_outbox_if(&id, &message.entry.item)? {
        return Err(changed_meanwhile());
    }
    events::outbox_changed(ctx, state);
    Ok(Draft {
        account_id: message.entry.account_id,
        to: join(&summary.to),
        cc: join(&summary.cc),
        bcc: hidden_recipients(&message.recipients, &summary.to, &summary.cc).join(", "),
        subject: summary.subject,
        body_text: body.text.clone().unwrap_or_default(),
        in_reply_to: summary.in_reply_to,
        references: summary.references,
        attachments,
        reply_to_message_id: message.entry.reply_to_message_id,
        draft_message_id: None,
        // Editing a queued message keeps the importance it was sent with.
        importance: summary.importance,
        body_html: rich_html_of(&body),
        request_read_receipt: mail_core::receipts::requested(&message.raw).is_some(),
        sign: signed.map(|_| true),
        encrypt: encrypted.map(|_| true),
        security_kind: encrypted.or(signed),
        // Editing a message scheduled for later keeps its time.
        send_at: message.entry.item.waiting_for_time(),
    })
}

/// A message saved in Drafts, as a [`Draft`] to change or send: saving or
/// sending it replaces that saved copy. Its attachments are copied to the
/// app's cache, as for a forward.
///
/// # Errors
/// `not_found` for an unknown message; download and parsing errors.
pub async fn draft_from_saved(ctx: &Ctx, message_id: &str) -> AppResult<Draft> {
    let state = &ctx.state;
    let stored = state.store.get_message(message_id)?;
    let raw = sync::body_now(state, message_id).await?;
    // Encrypted drafts are saved encrypted to the sender.
    let (shown, signed, encrypted) = crate::security::open_own_copy(state, &raw)?;
    let summary = parse_summary(&shown)?;
    let body = parse_body(&shown)?;
    let attachments = copy_attachments(state, &shown, &format!("draft-{message_id}")).await?;
    let text = match (&body.text, &body.html) {
        (Some(text), _) => text.clone(),
        (None, Some(html)) => {
            mail_core::rich::html_to_text(&sanitize_html(html, RemoteContent::Block).html)
        }
        (None, None) => String::new(),
    };
    Ok(Draft {
        account_id: stored.item.account_id,
        to: join(&summary.to),
        cc: join(&summary.cc),
        bcc: join(&bcc_in(&raw)),
        subject: summary.subject,
        body_text: text,
        in_reply_to: summary.in_reply_to,
        references: summary.references,
        attachments,
        reply_to_message_id: None,
        draft_message_id: stored.message_id_header,
        importance: summary.importance,
        body_html: rich_html_of(&body),
        request_read_receipt: mail_core::receipts::requested(&raw).is_some(),
        sign: signed.map(|_| true),
        encrypt: encrypted.map(|_| true),
        security_kind: encrypted.or(signed),
        send_at: None,
    })
}

/// The HTML of a message written in rich-text compose, as compose shows it
/// (cleaned, its pictures inline as `data:`); `None` for one written as
/// plain text, whose HTML part the app made itself.
fn rich_html_of(body: &mail_core::message::MessageBody) -> Option<String> {
    let html = body
        .html
        .as_deref()
        .filter(|html| html.contains(mail_core::rich::RICH_MARKER))?;
    let clean = sanitize_html(html, RemoteContent::Allow);
    Some(embed_inline_images(&clean.html, &body.inline_images))
}

/// Write a message's attachments to the app's cache as files the user may
/// attach (forwarding, editing a queued message, continuing a draft).
async fn copy_attachments(
    state: &AppState,
    raw: &[u8],
    label: &str,
) -> AppResult<Vec<DraftAttachment>> {
    let body = parse_body(raw)?;
    let dir = state
        .cache_dir
        .join(crate::attachments::DRAFT_COPIES_DIR)
        .join(safe_file_name(label));
    tokio::fs::create_dir_all(&dir).await?;
    let mut out = Vec::new();
    for index in 0..body.attachments.len() {
        if let Some((info, bytes)) = attachment_bytes(raw, index)? {
            // Prefix with the index so two attachments with one name don't collide.
            let path = dir.join(format!("{index}-{}", info.file_name));
            tokio::fs::write(&path, &bytes).await?;
            lock(&state.picked_files).insert(path.clone());
            out.push(DraftAttachment {
                path: path.display().to_string(),
                file_name: info.file_name,
                size: info.size,
            });
        }
    }
    Ok(out)
}

/// Write a file made for a draft (a contact card, a message attached
/// whole) to the app's cache, where draft attachments live, and allow it
/// to be attached.
pub(crate) async fn cache_for_draft(
    state: &AppState,
    label: &str,
    file_name: &str,
    bytes: &[u8],
) -> AppResult<DraftAttachment> {
    let file_name = safe_file_name(file_name);
    let dir = state
        .cache_dir
        .join(crate::attachments::DRAFT_COPIES_DIR)
        .join(safe_file_name(label));
    tokio::fs::create_dir_all(&dir).await?;
    let path = dir.join(&file_name);
    tokio::fs::write(&path, bytes).await?;
    lock(&state.picked_files).insert(path.clone());
    Ok(DraftAttachment {
        path: path.display().to_string(),
        file_name,
        size: byte_len(bytes.len()),
    })
}

/// `attachments_for_draft`: a message's attachments, ready to attach.
pub async fn attachments_for_draft(
    ctx: &Ctx,
    message_id: String,
) -> AppResult<Vec<DraftAttachment>> {
    let state = &ctx.state;
    let raw = sync::body_now(state, &message_id).await?;
    let shown = crate::security::shown_bytes(state, &message_id, raw)?;
    copy_attachments(state, &shown, &message_id).await
}

/// The worker: runs for the life of the app.
pub async fn run(ctx: Ctx, state: Arc<AppState>) {
    loop {
        let offline = crate::settings::working_offline(&state);
        let wait = match Box::pin(process(&ctx, &state, offline)).await {
            Ok(wait) => wait,
            Err(error) => {
                eprintln!("outbox: {error}");
                MAX_IDLE
            }
        };
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = state.outbox_wake.notified() => {}
        }
    }
}

/// One pass over the Outbox. With Work Offline on, nothing goes out (no
/// network at all); only cancelled messages are cleared away.
async fn process(ctx: &Ctx, state: &AppState, offline: bool) -> AppResult<Duration> {
    let mut wait = MAX_IDLE;
    for entry in state.store.list_outbox()? {
        let t = now();
        if offline {
            if matches!(entry.item.state, OutboxState::Cancelled)
                && let Err(error) = forget(ctx, state, &entry.id)
            {
                eprintln!("outbox: {error}");
            }
            continue;
        }
        let result = match entry.item.state {
            OutboxState::Queued {
                next_attempt_at, ..
            } if next_attempt_at > t => {
                wait = wait.min(Duration::from_secs(next_attempt_at.saturating_sub(t)));
                Ok(())
            }
            OutboxState::Queued {
                maybe_sent: true, ..
            } => resolve_duplicate(ctx, state, &entry).await,
            OutboxState::Queued { .. } => Box::pin(send_one(ctx, state, &entry)).await,
            // Delivered, but its copy hasn't reached Sent yet.
            OutboxState::Sent { at } => match finish_sent(ctx, state, &entry, at, t).await {
                Ok(true) => Ok(()),
                Ok(false) => {
                    wait = wait.min(SENT_COPY_RETRY);
                    Ok(())
                }
                Err(error) => Err(error),
            },
            OutboxState::Cancelled => forget(ctx, state, &entry.id),
            OutboxState::Sending { .. } | OutboxState::Failed { .. } => Ok(()),
        };
        // One message that can't be handled (an unreadable entry, a
        // database hiccup) must not hold up every message behind it.
        if let Err(error) = result {
            eprintln!("outbox: skipping one message for now: {error}");
        }
    }
    Ok(wait.max(Duration::from_secs(1)))
}

/// Remove a finished entry (sent or cancelled) from the Outbox.
fn forget(ctx: &Ctx, state: &AppState, id: &str) -> AppResult<()> {
    state.store.delete_outbox(id)?;
    events::outbox_changed(ctx, state);
    Ok(())
}

/// How long a delivered message waits for its copy to reach Sent before
/// the app stops trying.
const SENT_COPY_GIVE_UP_SECS: u64 = 24 * 60 * 60;
/// How soon a failed save to Sent is tried again.
const SENT_COPY_RETRY: Duration = Duration::from_mins(1);

/// A delivered message still in the Outbox is waiting for its copy in Sent
/// (the save failed, or the app closed first). Returns whether it is done
/// and gone from the Outbox.
async fn finish_sent(
    ctx: &Ctx,
    state: &AppState,
    entry: &OutboxEntry,
    sent_at: u64,
    t: u64,
) -> AppResult<bool> {
    let filed = if t.saturating_sub(sent_at) >= SENT_COPY_GIVE_UP_SECS {
        true
    } else {
        match (
            state.store.get_account(&entry.account_id),
            state.store.get_outbox(&entry.id),
        ) {
            (Ok(account), Ok(message)) => file_sent_copy(state, &account, entry, &message).await,
            // The account or the message is gone: nothing left to file.
            _ => true,
        }
    };
    if filed {
        forget(ctx, state, &entry.id)?;
    }
    Ok(filed)
}

/// After a crash mid-send: look in Sent before sending again. If there is
/// no way to look, the message waits for the user instead of being resent
/// (it might arrive twice) or left "checking" for ever.
async fn resolve_duplicate(ctx: &Ctx, state: &AppState, entry: &OutboxEntry) -> AppResult<()> {
    let mut item = entry.item.clone();
    match check_sent(state, entry).await? {
        SentCheck::TryLater => return Ok(()),
        SentCheck::Done(found) => transition(item.resolve_duplicate_check(found, now()))?,
        SentCheck::Impossible(why) => transition(item.cannot_confirm(why.to_owned()))?,
    }
    // Cancelled or edited meanwhile: nothing left to resolve.
    replace(ctx, state, &entry.id, &entry.item, &item)?;
    Ok(())
}

/// What looking for a message in Sent found out.
#[derive(Debug, PartialEq, Eq)]
enum SentCheck {
    /// Looked: whether it is there.
    Done(bool),
    /// Offline, signed out or a server hiccup: look again on the next round.
    TryLater,
    /// Looking can't work. The reason is shown to the user.
    Impossible(&'static str),
}

const NO_SENT_FOLDER: &str = "Mocky Mail closed while sending this message and there is no Sent folder to check whether it went out.";
const SENT_UNREADABLE: &str = "Mocky Mail closed while sending this message and the server wouldn't open the Sent folder to check whether it went out.";
const NO_MESSAGE_ID: &str =
    "Mocky Mail closed while sending this message and can't look it up in Sent.";

/// What to do when one Sent folder can't be searched.
fn after_search_error(error: &mail_sync::SyncError) -> Option<SentCheck> {
    match error {
        // Renamed or removed: try the next candidate folder.
        mail_sync::SyncError::Refused(_) => None,
        mail_sync::SyncError::Invalid(_) => Some(SentCheck::Impossible(NO_MESSAGE_ID)),
        _ => Some(SentCheck::TryLater),
    }
}

async fn check_sent(state: &AppState, entry: &OutboxEntry) -> AppResult<SentCheck> {
    let Some(message_id) = entry.message_id_header.as_deref() else {
        return Ok(SentCheck::Impossible(NO_MESSAGE_ID));
    };
    let account = state.store.get_account(&entry.account_id)?;
    // The folder named when it was queued, then today's Sent folder in case
    // that one has been renamed since.
    let mut folders: Vec<String> = entry.sent_folder_hint.iter().cloned().collect();
    if let Some(path) = folder_path(state, &account.id, FolderRole::Sent)?
        && !folders.contains(&path)
    {
        folders.push(path);
    }
    if folders.is_empty() {
        return Ok(SentCheck::Impossible(NO_SENT_FOLDER));
    }
    if account.is_ews() {
        for path in &folders {
            match crate::ews_sync::folder_has_message(state, &account, path, message_id).await {
                Ok(true) => return Ok(SentCheck::Done(true)),
                Ok(false) => {}
                Err(_) => return Ok(SentCheck::TryLater),
            }
        }
        return Ok(SentCheck::Done(false));
    }
    let Ok(credentials) = credentials::for_account(state, &account).await else {
        return Ok(SentCheck::TryLater);
    };
    let Ok(mut conn) = ImapConnection::connect(&to_sync(&account.imap), &credentials).await else {
        return Ok(SentCheck::TryLater);
    };
    let mut outcome = SentCheck::Impossible(SENT_UNREADABLE);
    for path in &folders {
        match conn.contains_message_id(path, message_id).await {
            Ok(found) => {
                outcome = SentCheck::Done(found);
                break;
            }
            Err(error) => {
                if let Some(stop) = after_search_error(&error) {
                    outcome = stop;
                    break;
                }
            }
        }
    }
    conn.logout().await;
    Ok(outcome)
}

async fn send_one(ctx: &Ctx, state: &AppState, entry: &OutboxEntry) -> AppResult<()> {
    let account = state.store.get_account(&entry.account_id)?;
    let mut message = match state.store.get_outbox(&entry.id) {
        Ok(message) => message,
        // Cancelled or edited since the list was read: skip it.
        Err(mail_store::StoreError::NotFound(_)) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let mut item: OutboxItem = entry.item.clone();
    let estimated = u64::try_from(message.raw.len()).unwrap_or(u64::MAX);
    if estimated > limit_for(&account) {
        transition(item.fail_too_large(mail_core::limits::TooLarge {
            estimated,
            limit: limit_for(&account),
        }))?;
        replace(ctx, state, &entry.id, &entry.item, &item)?;
        return Ok(());
    }
    // Saved before the network call: if the app dies now, restart recovery
    // knows this message may have gone out. Claimed only if nobody cancelled
    // or edited it since the list was read.
    let dated = entry.item.needs_send_date();
    transition(item.begin_send(now()))?;
    let claimed = if dated {
        // Sent later: dated now, as it goes. Saved with the claim, so a retry
        // and the copy in Sent carry the same Date.
        let raw = mail_sync::outgoing::with_date(&message.raw, now());
        let claimed =
            state
                .store
                .replace_outbox_item_and_raw(&entry.id, &entry.item, &item, &raw)?;
        if claimed {
            message.raw = raw;
            events::outbox_changed(ctx, state);
        }
        claimed
    } else {
        replace(ctx, state, &entry.id, &entry.item, &item)?
    };
    if !claimed {
        return Ok(());
    }

    let outcome = if account.is_ews() {
        // Exchange takes the whole MIME message and files the Sent copy.
        match crate::ews_sync::send(state, &account, &message.raw, &message.recipients).await {
            Ok(()) => SendOutcome::Delivered,
            Err(mail_sync::SyncError::Refused(why)) => SendOutcome::Permanent(why),
            Err(error) => SendOutcome::Transient(error.to_string()),
        }
    } else {
        match credentials::for_account(state, &account).await {
            Err(error) => SendOutcome::Transient(error.message),
            Ok(credentials) => {
                match smtp::send(
                    &to_sync(&account.smtp),
                    &credentials,
                    &account.email,
                    &message.recipients,
                    &message.raw,
                )
                .await
                {
                    Ok(()) => SendOutcome::Delivered,
                    Err(mail_sync::SyncError::Send {
                        message,
                        permanent: true,
                    }) => SendOutcome::Permanent(message),
                    // The hand-over broke off part-way. Where the provider files
                    // sent mail itself, Sent can tell whether it went through.
                    Err(error @ mail_sync::SyncError::SendUnconfirmed { .. })
                        if account.auth != AuthKind::Password =>
                    {
                        SendOutcome::Uncertain(error.to_string())
                    }
                    Err(error) => SendOutcome::Transient(error.to_string()),
                }
            }
        }
    };
    let delivered = outcome == SendOutcome::Delivered;
    transition(item.finish(outcome, now(), &RetryPolicy::default()))?;
    update(ctx, state, &entry.id, &item)?;
    if delivered {
        mark_replied(state, &account, entry);
        if file_sent_copy(state, &account, entry, &message).await {
            state.store.delete_outbox(&entry.id)?;
        } else {
            // It stays in the Outbox, marked sent, until its copy is saved.
            state.outbox_wake.notify_one();
        }
        events::outbox_changed(ctx, state);
    }
    Ok(())
}

/// Save a copy of a delivered message to Sent, for providers that don't do
/// that themselves. Returns false when it should be tried again later: the
/// message is on its way, but would otherwise exist nowhere in the mailbox.
async fn file_sent_copy(
    state: &AppState,
    account: &Account,
    entry: &OutboxEntry,
    message: &mail_store::OutboxMessage,
) -> bool {
    // Gmail and Microsoft 365 file sent mail themselves; others need a copy.
    if account.auth != AuthKind::Password {
        return true;
    }
    let sent = entry.sent_folder_hint.clone().or_else(|| {
        folder_path(state, &account.id, FolderRole::Sent)
            .ok()
            .flatten()
    });
    let Some(path) = sent else {
        return true;
    };
    let Ok(credentials) = credentials::for_account(state, account).await else {
        return false;
    };
    let mut conn = match ImapConnection::connect(&to_sync(&account.imap), &credentials).await {
        Ok(conn) => conn,
        Err(error) => {
            eprintln!("couldn't save a copy to Sent yet: {error}");
            return false;
        }
    };
    // A copy saved just before the connection dropped or the app closed
    // must not be saved a second time.
    let already_there = match entry.message_id_header.as_deref() {
        Some(id) => conn.contains_message_id(&path, id).await.unwrap_or(false),
        None => false,
    };
    // The copy in Sent says who was Bcc'd; the message that was delivered
    // never does.
    let bcc = parse_summary(&message.raw)
        .map(|shown| hidden_recipients(&message.recipients, &shown.to, &shown.cc))
        .unwrap_or_default();
    let copy = with_bcc_header(&message.raw, &bcc);
    let filed = already_there
        || match conn.append(&path, &copy, "(\\Seen)").await {
            Ok(()) => true,
            Err(error) => {
                eprintln!("couldn't save a copy to Sent: {error}");
                // A refusal (no such folder, over quota) won't change by
                // asking again; a dropped connection will.
                !error.is_transient()
            }
        };
    conn.logout().await;
    filed
}

/// Mark the message this one answers as replied to, here and on the server.
fn mark_replied(state: &AppState, account: &Account, entry: &OutboxEntry) {
    if let Some(original) = &entry.reply_to_message_id
        && let Ok(stored) = state.store.get_message(original)
    {
        let _ = state.store.set_flags(&[original], None, None, Some(true));
        if let (Some(uid), Ok(folder)) =
            (stored.uid, state.store.get_folder(&stored.item.folder_id))
        {
            let op = Op::SetFlags {
                folder: folder.path,
                uids: vec![uid],
                seen: None,
                flagged: None,
                answered: Some(true),
            };
            let _ = sync::enqueue(state, &account.id, &op);
        }
    }
    state.wake_sync(Some(&account.id));
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use mail_sync::SyncError;

    #[test]
    fn editing_a_queued_message_brings_back_its_bcc() {
        let shown = |address: &str| Mailbox {
            name: None,
            address: address.to_owned(),
        };
        let envelope = [
            "a@x.co".to_owned(),
            "Boss@x.co".to_owned(),
            "c@x.co".to_owned(),
            "audit@x.co".to_owned(),
        ];
        assert_eq!(
            hidden_recipients(&envelope, &[shown("A@x.co")], &[shown("c@x.co")]),
            ["Boss@x.co", "audit@x.co"]
        );
        let only_to = ["a@x.co".to_owned()];
        assert!(hidden_recipients(&only_to, &[shown("a@x.co")], &[]).is_empty());
    }

    #[test]
    fn a_saved_copy_remembers_its_bcc_and_a_delivered_one_never_has_any() {
        let delivered =
            b"From: me@x.co\r\nTo: a@x.co\r\nSubject: Hi\r\n\r\nBcc: not-a-header@x.co\r\n";
        assert!(bcc_in(delivered).is_empty());
        let saved = with_bcc_header(
            delivered,
            &["boss@x.co".to_owned(), "audit@x.co".to_owned()],
        );
        let addresses: Vec<String> = bcc_in(&saved).into_iter().map(|m| m.address).collect();
        assert_eq!(addresses, ["boss@x.co", "audit@x.co"]);
        // The rest of the message is untouched.
        assert!(saved.ends_with(delivered));
        assert_eq!(with_bcc_header(delivered, &[]), delivered);
    }

    #[test]
    fn a_signature_already_written_out_is_not_added_twice() {
        let body = "Hi Don,\n\nThanks.\n\nDon  Onyango\nMocky Digital\n\n> quoted";
        assert!(has_lines(body, "Don Onyango\nMocky Digital"));
        assert!(has_lines(body, "Mocky Digital"));
        // Words inside other lines don't count.
        assert!(!has_lines(body, "Don"));
        assert!(!has_lines(body, "Mocky Digital\nNairobi"));
        assert!(!has_lines(body, " "));
        let draft: Draft = serde_json::from_value(serde_json::json!({
            "accountId": "a", "to": "", "cc": "", "bcc": "", "subject": "S",
            "bodyText": "x", "inReplyTo": null, "references": [], "attachments": [],
            "replyToMessageId": null
        }))
        .unwrap();
        // Drafts from before 0.7.0 are plain text and ask for no receipt.
        assert!(draft.body_html.is_none() && !draft.request_read_receipt);
        let json = serde_json::to_value(&draft).unwrap();
        assert!(json["bodyHtml"].is_null());
        assert_eq!(json["requestReadReceipt"], false);
    }

    #[test]
    fn a_missing_sent_folder_ends_the_check_instead_of_looping() {
        // A renamed or removed folder: move on to the next candidate.
        assert_eq!(
            after_search_error(&SyncError::Refused("NO no such mailbox".into())),
            None
        );
        // Offline or a hiccup: try again later.
        assert_eq!(
            after_search_error(&SyncError::Dropped),
            Some(SentCheck::TryLater)
        );
        // A Message-ID that can't be searched for never will be.
        assert_eq!(
            after_search_error(&SyncError::Invalid("line break".into())),
            Some(SentCheck::Impossible(NO_MESSAGE_ID))
        );
    }

    #[test]
    fn send_later_times_must_be_ahead_but_within_a_year() {
        let now = 1_800_000_000;
        assert!(check_send_at(now + 3_600, now).is_ok());
        // A few minutes late (the clock moved on while finishing it): fine.
        assert!(check_send_at(now - SEND_LATER_GRACE_SECS, now).is_ok());
        let passed = check_send_at(now - SEND_LATER_GRACE_SECS - 1, now).unwrap_err();
        assert_eq!(passed.kind, "invalid");
        assert!(
            passed.message.contains("already passed"),
            "{}",
            passed.message
        );
        assert!(check_send_at(now + MAX_SEND_LATER_SECS, now).is_ok());
        let far = check_send_at(now + MAX_SEND_LATER_SECS + 1, now).unwrap_err();
        assert!(far.message.contains("a year"), "{}", far.message);
        // Extremes don't overflow.
        assert!(check_send_at(0, u64::MAX).is_err());
        assert!(check_send_at(u64::MAX, 0).is_err());
        assert!(check_send_at(u64::MAX, u64::MAX).is_ok());
    }

    mod send_later {
        use super::super::*;
        use crate::assistant::tests::fixture;

        fn draft(ctx: &Ctx, send_at: Option<u64>) -> Draft {
            let account = ctx.state.store.list_accounts().unwrap().remove(0);
            serde_json::from_value(serde_json::json!({
                "accountId": account.id,
                "to": "ann@client.example",
                "cc": "",
                "bcc": "",
                "subject": "Proposal",
                "bodyText": "Hi Ann, the proposal is attached.",
                "inReplyTo": null,
                "references": [],
                "attachments": [],
                "replyToMessageId": null,
                "draftMessageId": null,
                "sendAt": send_at,
            }))
            .unwrap()
        }

        #[test]
        fn send_at_comes_as_seconds_or_as_text() {
            let with = |value: serde_json::Value| {
                let mut json = serde_json::json!({
                    "accountId": "a", "to": "x@y.example", "cc": "", "bcc": "",
                    "subject": "", "bodyText": "", "inReplyTo": null, "references": [],
                    "attachments": [], "replyToMessageId": null, "draftMessageId": null,
                });
                json["sendAt"] = value;
                serde_json::from_value::<Draft>(json)
            };
            assert_eq!(
                with(serde_json::json!(1_796_800_000)).unwrap().send_at,
                Some(1_796_800_000)
            );
            assert_eq!(
                with(serde_json::json!("2026-12-10T06:00:00Z"))
                    .unwrap()
                    .send_at,
                Some(1_796_882_400)
            );
            assert_eq!(with(serde_json::Value::Null).unwrap().send_at, None);
            for bad in [
                serde_json::json!("whenever"),
                serde_json::json!(-1),
                serde_json::json!(1.5),
                serde_json::json!(true),
            ] {
                let error = with(bad.clone()).unwrap_err().to_string();
                assert!(error.contains("sendAt"), "{bad}: {error}");
            }
            // Left out entirely, and not written back when empty.
            let mut plain = with(serde_json::Value::Null).unwrap();
            plain.send_at = None;
            assert!(
                serde_json::to_value(&plain)
                    .unwrap()
                    .get("sendAt")
                    .is_none()
            );
        }

        fn next_attempt(ctx: &Ctx, id: &str) -> u64 {
            match ctx.state.store.get_outbox(id).unwrap().entry.item.state {
                OutboxState::Queued {
                    next_attempt_at, ..
                } => next_attempt_at,
                other => panic!("not queued: {other:?}"),
            }
        }

        #[tokio::test]
        async fn a_message_sent_later_waits_for_its_time_and_editing_keeps_it() {
            let f = fixture();
            let at = now() + 3 * 3_600;
            let queued = Box::pin(send_message(&f.ctx, draft(&f.ctx, Some(at))))
                .await
                .unwrap();
            assert_eq!(queued.scheduled_for, Some(at));
            assert_eq!(next_attempt(&f.ctx, &queued.id), at);
            let json = serde_json::to_value(&queued).unwrap();
            assert_eq!(json["scheduledFor"], serde_json::json!(at));
            // The Outbox lists it with its time.
            let listed = list_outbox(&f.ctx).unwrap();
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].scheduled_for, Some(at));
            // Taking it back into compose keeps the time it was set for.
            let back = Box::pin(outbox_edit(&f.ctx, queued.id.clone()))
                .await
                .unwrap();
            assert_eq!(back.send_at, Some(at));
            assert!(list_outbox(&f.ctx).unwrap().is_empty());
            // A message sent at once has no time.
            let plain = Box::pin(send_message(&f.ctx, draft(&f.ctx, None)))
                .await
                .unwrap();
            assert_eq!(plain.scheduled_for, None);
            let json = serde_json::to_value(&plain).unwrap();
            assert!(json["scheduledFor"].is_null());
        }

        #[tokio::test]
        async fn a_passed_or_far_off_time_queues_nothing() {
            let f = fixture();
            for at in [now() - 3_600, now() + MAX_SEND_LATER_SECS + 3_600] {
                let error = Box::pin(send_message(&f.ctx, draft(&f.ctx, Some(at))))
                    .await
                    .unwrap_err();
                assert_eq!(error.kind, "invalid");
                let checked = Box::pin(check_draft(&f.ctx, draft(&f.ctx, Some(at)))).await;
                assert_eq!(checked.err().map(|e| e.kind), Some("invalid"));
            }
            assert!(list_outbox(&f.ctx).unwrap().is_empty());
            // A minute late: sent after the usual undo wait, not refused.
            let late = Box::pin(send_message(&f.ctx, draft(&f.ctx, Some(now() - 60))))
                .await
                .unwrap();
            assert_eq!(late.scheduled_for, None);
            let wait = next_attempt(&f.ctx, &late.id).saturating_sub(late.created_at);
            assert_eq!(wait, 5);
        }

        #[tokio::test]
        async fn only_the_user_can_send_a_scheduled_message_early() {
            let f = fixture();
            let queued = Box::pin(send_message(&f.ctx, draft(&f.ctx, Some(now() + 86_400))))
                .await
                .unwrap();
            let program = f.ctx.for_automation();
            let early = outbox_send_now(&program, queued.id.clone()).unwrap_err();
            assert!(early.message.contains("scheduled"), "{}", early.message);
            outbox_send_now(&f.ctx, queued.id.clone()).unwrap();
            let entry = f.ctx.state.store.get_outbox(&queued.id).unwrap().entry;
            assert_eq!(dto(&entry).scheduled_for, None);
            assert!(entry.item.is_due(now()));
            // A program's own scheduled message also waits for its time.
            let mine = Box::pin(send_message(&program, draft(&f.ctx, Some(now() + 600))))
                .await
                .unwrap();
            assert_eq!(mine.scheduled_for.map(|at| at > now()), Some(true));
        }

        #[tokio::test]
        async fn it_is_dated_when_it_first_goes_and_keeps_that_date() {
            let f = fixture();
            let account = f.ctx.state.store.list_accounts().unwrap().remove(0);
            let due = now() - 30;
            let id = f
                .ctx
                .state
                .store
                .insert_outbox(&NewOutbox {
                    account_id: account.id.clone(),
                    created_at: due - 3_600,
                    to: vec![Mailbox {
                        name: None,
                        address: "ann@client.example".into(),
                    }],
                    subject: "Proposal".into(),
                    preview: "Hi".into(),
                    raw: b"From: don@mocky.co.ke\r\nTo: ann@client.example\r\nDate: Mon, 1 Jan 2024 10:00:00 +0000\r\nMessage-ID: <later@mocky.co.ke>\r\nSubject: Proposal\r\n\r\nHi\r\n".to_vec(),
                    recipients: vec!["ann@client.example".into()],
                    message_id_header: Some("later@mocky.co.ke".into()),
                    reply_to_message_id: None,
                    sent_folder_hint: None,
                    item: OutboxItem::send_later(due - 3_600, due, 0),
                })
                .unwrap();
            let entry = f.ctx.state.store.get_outbox(&id).unwrap().entry;
            // No password is stored, so the attempt stops before the network
            // and the message waits to be retried.
            Box::pin(send_one(&f.ctx, &f.ctx.state, &entry))
                .await
                .unwrap();
            let after = f.ctx.state.store.get_outbox(&id).unwrap();
            assert_eq!(after.entry.item.attempts, 1);
            let raw = String::from_utf8_lossy(&after.raw).into_owned();
            assert!(!raw.contains("1 Jan 2024"), "{raw}");
            let date_line = raw.lines().find(|l| l.starts_with("Date: ")).unwrap();
            let dated = chrono::DateTime::parse_from_rfc2822(&date_line[6..])
                .unwrap()
                .timestamp();
            let sent = i64::try_from(now()).unwrap();
            assert!((sent - 5..=sent).contains(&dated), "{dated} vs {sent}");
            assert!(raw.ends_with("Subject: Proposal\r\n\r\nHi\r\n"));
            // The retry keeps that Date.
            outbox_send_now(&f.ctx, id.clone()).unwrap();
            let entry = f.ctx.state.store.get_outbox(&id).unwrap().entry;
            Box::pin(send_one(&f.ctx, &f.ctx.state, &entry))
                .await
                .unwrap();
            let again = f.ctx.state.store.get_outbox(&id).unwrap();
            assert_eq!(again.raw, after.raw);
            assert_eq!(again.entry.item.attempts, 2);
        }
    }
}
