//! Attachments of received mail: preview inside the app, open in another
//! app, save; and picking files to attach to a new message.
//!
//! Picking, saving and opening go through the [`Host`](crate::Host):
//! desktop uses normal file dialogs and paths; Android's file screens hand
//! back `content://` links instead, so there the host uses the system's own
//! pick, save and open screens, with copies in the cache.

use std::path::{Path, PathBuf};

use mail_core::attachment_policy;
use mail_core::message::{AttachmentInfo, attachment_bytes, safe_file_name};
use mail_core::preview::{self, PreviewKind};

use crate::Ctx;
use crate::error::{AppError, AppResult};
use crate::host::{FilePick, SaveChoice};
use crate::mail::DraftAttachment;
use crate::state::{AppState, lock};
use crate::sync;

/// Largest file that may be attached (`outbox` checks it again at send).
pub const MAX_ATTACHMENT_BYTES: u64 = 100 * 1024 * 1024;

/// Cache folders holding copies made for opening or saving. Emptied when
/// the app starts; files picked to attach live elsewhere because queued
/// messages may still need them.
const OPENED_DIR: &str = "opened";
/// Cache folder holding attachments copied out for a draft.
pub const DRAFT_COPIES_DIR: &str = "attachments";

async fn load(
    state: &AppState,
    message_id: &str,
    index: usize,
) -> AppResult<(AttachmentInfo, Vec<u8>)> {
    let raw = sync::body_now(state, message_id).await?;
    // An encrypted message's attachments are inside what is decrypted.
    let shown = crate::security::shown_bytes(state, message_id, raw)?;
    attachment_bytes(&shown, index)?
        .ok_or_else(|| AppError::new("not_found", "That attachment no longer exists."))
}

/// Write a copy to `cache/opened/<slot>/<name>` and return its path.
async fn write_copy(
    state: &AppState,
    slot: &str,
    info: &AttachmentInfo,
    bytes: &[u8],
) -> AppResult<PathBuf> {
    let dir = state.cache_dir.join(OPENED_DIR).join(safe_file_name(slot));
    tokio::fs::create_dir_all(&dir).await?;
    let path = dir.join(&info.file_name);
    tokio::fs::write(&path, bytes).await?;
    Ok(path)
}

/// Empty the copies left from the last run. Called once at start-up.
///
/// That includes the attachments copied out for a draft (a forward, an
/// edited Outbox message): queued messages carry their own bytes, and the
/// list of files a draft may attach starts empty on every run, so nothing
/// can still use them. Left alone they pile up, including for accounts
/// that have since been removed.
pub fn clear_opened(cache_dir: &Path) {
    let _ = std::fs::remove_dir_all(cache_dir.join(OPENED_DIR));
    let _ = std::fs::remove_dir_all(cache_dir.join(DRAFT_COPIES_DIR));
}

/// `preview_attachment`: the attachment's bytes, for the in-app preview.
/// Refused (`invalid`) unless the file really is a photo, PDF or plain
/// text, whatever its name says. The interface receives the bytes as they
/// are (an `ArrayBuffer`), not as JSON.
pub async fn preview_attachment(ctx: &Ctx, message_id: String, index: usize) -> AppResult<Vec<u8>> {
    let state = &ctx.state;
    let (info, bytes) = load(state, &message_id, index).await?;
    let kind = preview::preview_kind(&info.file_name, &info.mime_type, info.size);
    match kind {
        Some(kind) if preview::content_is(kind, &bytes) => Ok(bytes),
        _ => Err(AppError::invalid(format!(
            "{} can't be shown here. Open it in another app or save it.",
            info.file_name
        ))),
    }
}

/// Programs and scripts are never opened from an email; they may be saved.
fn check_openable(info: &AttachmentInfo, bytes: &[u8]) -> AppResult<()> {
    attachment_policy::check_outgoing(&info.file_name, bytes).map_err(|_| {
        AppError::invalid(format!(
            "{} is a program or script, so Mocky Mail won't open it. Save it only if you trust the sender.",
            info.file_name
        ))
    })?;
    if attachment_policy::opens_with_care(&info.file_name) {
        return Err(AppError::invalid(format!(
            "{} can run code or show a web page when opened, so Mocky Mail won't open it from the message. Save it, and open it yourself only if you trust the sender.",
            info.file_name
        )));
    }
    Ok(())
}

/// `open_attachment`: open the file in the app the device uses for its
/// type (PDF reader, Word, photo viewer).
pub async fn open_attachment(ctx: &Ctx, message_id: String, index: usize) -> AppResult<()> {
    let state = &ctx.state;
    let (info, bytes) = load(state, &message_id, index).await?;
    check_openable(&info, &bytes)?;
    let path = write_copy(state, &format!("{message_id}-{index}"), &info, &bytes).await?;
    open_path(ctx, &path, &info).await
}

async fn open_path(ctx: &Ctx, path: &Path, info: &AttachmentInfo) -> AppResult<()> {
    ctx.host
        .open_file(path, &info.file_name, &info.mime_type)
        .await
}

/// `save_attachment`: ask where to save it, then write it there. The place
/// it was saved, or `None` if the user cancelled.
pub async fn save_attachment(
    ctx: &Ctx,
    message_id: String,
    index: usize,
) -> AppResult<Option<String>> {
    let state = &ctx.state;
    let (info, bytes) = load(state, &message_id, index).await?;
    save(ctx, state, &format!("{message_id}-{index}"), &info, bytes).await
}

/// Save a file the user asked for: where the save dialog says, or (Android)
/// through a copy in the cache and the system's "Save to" screen. Where (or
/// under what name) it was saved, or `None` if cancelled.
pub(crate) async fn save(
    ctx: &Ctx,
    state: &AppState,
    slot: &str,
    info: &AttachmentInfo,
    bytes: Vec<u8>,
) -> AppResult<Option<String>> {
    match ctx.host.save_dialog(&info.file_name).await? {
        SaveChoice::Cancelled => Ok(None),
        SaveChoice::Path(path) => {
            tokio::fs::write(&path, bytes).await?;
            Ok(Some(path.display().to_string()))
        }
        SaveChoice::AfterWrite => {
            let path = write_copy(state, slot, info, &bytes).await?;
            ctx.host
                .save_from_cache(&path, &info.file_name, &info.mime_type)
                .await
        }
    }
}

/// `pick_attachments`: the open-file dialog. Only files picked here may be
/// attached to a message.
pub async fn pick_attachments(ctx: &Ctx) -> AppResult<Vec<DraftAttachment>> {
    let state = &ctx.state;
    let mut out = Vec::new();
    for path in pick_paths(ctx).await? {
        let metadata = tokio::fs::metadata(&path).await?;
        if !metadata.is_file() {
            continue;
        }
        let file_name = safe_file_name(
            &path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
        // Checked before reading: a disc image or a long video must not
        // be loaded into memory only to be refused afterwards.
        if metadata.len() > MAX_ATTACHMENT_BYTES {
            return Err(AppError::new(
                "too_large",
                format!("{file_name} is too large to attach. The limit is 100 MB."),
            ));
        }
        // Programs and scripts can't be sent; say so now, not at Send.
        let data = tokio::fs::read(&path).await?;
        attachment_policy::check_outgoing(&file_name, &data)
            .map_err(|refusal| AppError::invalid(format!("{file_name}: {refusal}")))?;
        lock(&state.picked_files).insert(path.clone());
        out.push(DraftAttachment {
            path: path.display().to_string(),
            file_name,
            size: metadata.len(),
        });
    }
    Ok(out)
}

/// The files picked to attach. Android's picker copies each one into the
/// app's cache.
async fn pick_paths(ctx: &Ctx) -> AppResult<Vec<PathBuf>> {
    ctx.host
        .pick_files(FilePick {
            filter: None,
            many: true,
            max_bytes: MAX_ATTACHMENT_BYTES,
            not_local: "That file can't be attached. Pick a file on this computer.",
        })
        .await
}

/// The preview offered for an attachment in the reading pane.
#[must_use]
pub fn preview_for(info: &AttachmentInfo) -> Option<PreviewKind> {
    preview::preview_kind(&info.file_name, &info.mime_type, info.size)
}

/// Choose one picture (signature images). `None` if cancelled.
pub async fn pick_image(ctx: &Ctx) -> AppResult<Option<PathBuf>> {
    Ok(ctx
        .host
        .pick_files(FilePick {
            filter: Some(("Pictures", &["png", "jpg", "jpeg", "gif"])),
            many: false,
            // A little over the 1 MB limit, so a too-big file gets the clear message.
            max_bytes: 2 * 1024 * 1024,
            not_local: "Pick a picture on this computer.",
        })
        .await?
        .into_iter()
        .next())
}

// ---------------------------------------------------------------------------
// For AI tools and scripts (the automation channel): read an attachment's
// text, keep a copy, save it where asked, and attach files by path. A file
// path from a program is handled with more care than one the user picked:
// see [`check_program_path`].

/// Characters of text `read_attachment` gives at once unless asked for
/// fewer or more.
const DEFAULT_READ_CHARS: usize = 100_000;
/// The most characters `read_attachment` gives at once.
const MAX_READ_CHARS: usize = 400_000;
/// The largest photo `read_attachment` hands back to look at, bytes (it
/// grows by a third as base64; AI tools take about 5 MB).
const MAX_IMAGE_BYTES: usize = 3_750_000;
/// How long a PDF may take to read.
const PDF_TIME_LIMIT: std::time::Duration = std::time::Duration::from_secs(45);
/// PDFs read at once. One that runs past its time limit keeps its slot
/// until it finishes, so a run of bad files can't pile up threads.
const PDF_SLOTS: usize = 2;
static PDF_RUNNING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Cache folder (under [`OPENED_DIR`], emptied at start-up) holding copies
/// made by `download_attachment`.
const DOWNLOADS_SLOT: &str = "downloads";

/// A photo, as base64, for an AI tool to look at.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageData {
    /// `image/png`, `image/jpeg`, `image/gif` or `image/webp`, from its bytes.
    pub mime_type: String,
    /// The picture, base64.
    pub data: String,
}

/// What `read_attachment` found in an attachment (`AttachmentContent` in
/// `docs/ipc.md`).
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentContent {
    /// The message it came from.
    pub message_id: String,
    /// Its place among the message's attachments.
    pub index: usize,
    /// Its name.
    pub file_name: String,
    /// Its type as the sender gave it.
    pub mime_type: String,
    /// Its size in bytes.
    pub size: u64,
    /// How it was read; `None`: there is no text in it to read here.
    pub format: Option<crate::extract::Format>,
    /// Its text from `offset`, at most `maxChars` characters.
    pub text: Option<String>,
    /// Where `text` starts in the whole text, characters.
    pub offset: usize,
    /// The whole text's length, characters.
    pub total_chars: usize,
    /// More text follows: ask again with this `offset`.
    pub next_offset: Option<usize>,
    /// A photo, to look at.
    pub image: Option<ImageData>,
    /// Why there is no text, or what else to know.
    pub note: Option<String>,
}

/// A copy of an attachment written to disk (`SavedAttachment` in
/// `docs/ipc.md`).
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedAttachment {
    /// Where it was written.
    pub path: String,
    /// Its name.
    pub file_name: String,
    /// Its type as the sender gave it.
    pub mime_type: String,
    /// Its size in bytes.
    pub size: u64,
}

/// Holds a PDF slot until dropped (when the reading thread ends).
struct PdfSlot;

impl PdfSlot {
    fn take() -> Option<Self> {
        use std::sync::atomic::Ordering;
        PDF_RUNNING
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |running| {
                (running < PDF_SLOTS).then(|| running.saturating_add(1))
            })
            .ok()
            .map(|_| Self)
    }
}

impl Drop for PdfSlot {
    fn drop(&mut self) {
        PDF_RUNNING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A PDF's text, read on a thread of its own with a time limit.
pub(crate) async fn pdf_text(bytes: Vec<u8>) -> Result<String, String> {
    let Some(slot) = PdfSlot::take() else {
        return Err("Other PDFs are being read right now. Try again in a minute.".into());
    };
    let reading = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        crate::extract::pdf_text(&bytes)
    });
    match tokio::time::timeout(PDF_TIME_LIMIT, reading).await {
        Ok(Ok(result)) => result,
        // The parser gave up badly on a damaged file.
        Ok(Err(_)) => Err("The PDF is damaged and couldn't be read.".into()),
        Err(_) => Err("The PDF took too long to read. Save it and open it instead.".into()),
    }
}

/// A page of `text`: from `offset` characters, at most `max` of them.
/// The page, the total length, and where the next page starts.
fn page_of(text: &str, offset: usize, max: usize) -> (String, usize, Option<usize>) {
    let total = text.chars().count();
    let start = offset.min(total);
    let page: String = text.chars().skip(start).take(max).collect();
    let end = start.saturating_add(page.chars().count());
    (page, total, (end < total).then_some(end))
}

/// `read_attachment`: the text inside an attachment (PDF, Word, Excel,
/// `PowerPoint`, `OpenDocument`, text, web page, attached email), a page at a
/// time, or a photo to look at. Nothing is written to disk.
pub async fn read_attachment(
    ctx: &Ctx,
    message_id: String,
    index: usize,
    offset: Option<usize>,
    max_chars: Option<usize>,
) -> AppResult<AttachmentContent> {
    use base64::Engine as _;
    let (info, bytes) = load(&ctx.state, &message_id, index).await?;
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let mut content = AttachmentContent {
        message_id,
        index,
        file_name: info.file_name.clone(),
        mime_type: info.mime_type.clone(),
        size,
        format: None,
        text: None,
        offset: 0,
        total_chars: 0,
        next_offset: None,
        image: None,
        note: None,
    };
    let Some(format) = crate::extract::format_of(&info.file_name, &info.mime_type, &bytes) else {
        content.note = Some(format!(
            "{} has no text Mocky Mail can read. Use download_attachment to keep a copy and open it another way.",
            info.file_name
        ));
        return Ok(content);
    };
    content.format = Some(format);
    if format == crate::extract::Format::Image {
        match crate::extract::image_mime(&bytes) {
            Some(mime) if bytes.len() <= MAX_IMAGE_BYTES => {
                content.image = Some(ImageData {
                    mime_type: mime.to_owned(),
                    data: base64::engine::general_purpose::STANDARD.encode(&bytes),
                });
            }
            _ => {
                content.note = Some(
                    "The photo is too large to show here. Use download_attachment to keep a copy."
                        .into(),
                );
            }
        }
        return Ok(content);
    }
    if bytes.len() > crate::extract::MAX_INPUT_BYTES {
        content.note = Some(
            "The file is too large to read here. Use download_attachment to keep a copy.".into(),
        );
        return Ok(content);
    }
    let text = if format == crate::extract::Format::Pdf {
        pdf_text(bytes).await
    } else {
        // Unzipping and parsing take a moment on big files.
        tokio::task::spawn_blocking(move || crate::extract::text_of(format, &bytes))
            .await
            .unwrap_or_else(|_| Err("The file is damaged and couldn't be read.".into()))
    };
    match text {
        Ok(text) => {
            let start = offset.unwrap_or(0);
            let max = max_chars
                .unwrap_or(DEFAULT_READ_CHARS)
                .clamp(1, MAX_READ_CHARS);
            let (page, total, next) = page_of(&text, start, max);
            content.offset = start.min(total);
            content.total_chars = total;
            content.next_offset = next;
            if total >= crate::extract::MAX_TEXT_CHARS {
                content.note = Some(format!(
                    "Only the first {} characters are read.",
                    crate::extract::MAX_TEXT_CHARS
                ));
            }
            content.text = Some(page);
        }
        Err(why) => content.note = Some(why),
    }
    Ok(content)
}

/// Refuse programs and scripts, and files that run code when opened: an
/// AI tool working from an email must not be talked into putting one on
/// disk. The user can still save them from the app's own window.
fn check_not_program(file_name: &str, bytes: &[u8]) -> AppResult<()> {
    let refused = attachment_policy::check_outgoing(file_name, bytes).is_err()
        || attachment_policy::opens_with_care(file_name);
    if refused {
        return Err(AppError::invalid(format!(
            "{file_name} is a program, script or file that can run code, so it isn't saved for other programs. Save it from Mocky Mail's own window if you trust the sender."
        )));
    }
    Ok(())
}

/// `download_attachment`: a copy of the attachment in Mocky Mail's cache
/// folder (emptied when the app starts), for opening with other tools;
/// where it is. Programs and scripts are refused.
pub async fn download_attachment(
    ctx: &Ctx,
    message_id: String,
    index: usize,
) -> AppResult<SavedAttachment> {
    let state = &ctx.state;
    let (info, bytes) = load(state, &message_id, index).await?;
    check_not_program(&info.file_name, &bytes)?;
    let slot = format!("{DOWNLOADS_SLOT}-{message_id}-{index}");
    let path = write_copy(state, &slot, &info, &bytes).await?;
    Ok(SavedAttachment {
        path: path.display().to_string(),
        file_name: info.file_name,
        mime_type: info.mime_type,
        size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
    })
}

/// File names that hold keys and passwords, which a program is never given
/// to attach and never writes over.
const SECRET_EXTENSIONS: &[&str] = &[
    "pem",
    "key",
    "p12",
    "pfx",
    "ppk",
    "kdbx",
    "kdb",
    "jks",
    "keystore",
    "keychain",
    "keychain-db",
];
const SECRET_NAMES: &[&str] = &[
    "credentials",
    "credentials.json",
    "known_hosts",
    "authorized_keys",
    "ntuser.dat",
    crate::automation::TOKEN_FILE,
];

fn is_secret_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let extension = name.rsplit_once('.').map(|(_, ext)| ext);
    name.starts_with("id_rsa")
        || name.starts_with("id_dsa")
        || name.starts_with("id_ecdsa")
        || name.starts_with("id_ed25519")
        || SECRET_NAMES.contains(&name.as_str())
        || extension.is_some_and(|ext| SECRET_EXTENSIONS.contains(&ext))
}

/// The folder, made absolute and real (links followed), or `None`.
fn real(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

/// Whether `path` is `dir` or inside it.
fn inside(path: &Path, dir: Option<&PathBuf>) -> bool {
    dir.is_some_and(|dir| path.starts_with(dir))
}

/// What a program may name: a real, absolute path (links followed) that
/// is not hidden (no part starting with a dot: `.ssh`, `.aws`, `.config`),
/// not a key or password file, not in Mocky Mail's own data folder, not in
/// the system's settings folders (`AppData` on Windows apart from its Temp
/// folder, `~/Library` on macOS apart from its caches and cloud drives,
/// `/proc` and `/sys`), and in Mocky Mail's cache only where copies for
/// drafts and downloads live (`allow_copies`).
fn check_program_path(ctx: &Ctx, path: &Path, allow_copies: bool) -> AppResult<()> {
    let refuse = |why: &str| {
        Err(AppError::invalid(format!(
            "{} can't be used by other programs: {why}.",
            path.display()
        )))
    };
    let parts: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let cache = real(&ctx.state.cache_dir);
    let copies = [OPENED_DIR, DRAFT_COPIES_DIR].map(|dir| real(&ctx.state.cache_dir.join(dir)));
    let in_copies = allow_copies && copies.iter().any(|dir| inside(path, dir.as_ref()));
    if in_copies {
        return Ok(());
    }
    if parts.iter().any(|part| part.starts_with('.')) {
        return refuse("it is in a hidden folder or is a hidden file");
    }
    if parts.last().is_some_and(|name| is_secret_name(name)) {
        return refuse("it looks like a key or password file");
    }
    let data = ctx.host.data_dir().ok().and_then(|dir| real(&dir));
    if inside(path, data.as_ref()) || inside(path, cache.as_ref()) {
        return refuse("it is in Mocky Mail's own folders");
    }
    let lower: Vec<String> = parts.iter().map(|p| p.to_ascii_lowercase()).collect();
    if let Some(at) = lower.iter().position(|p| p == "appdata") {
        let next = |n: usize| lower.get(at.saturating_add(n)).map(String::as_str);
        if !(next(1) == Some("local") && next(2) == Some("temp")) {
            return refuse("it is in the system's AppData folder");
        }
    }
    if cfg!(target_os = "macos")
        && lower.first().map(String::as_str) == Some("users")
        && lower.get(2).map(String::as_str) == Some("library")
        && !matches!(
            lower.get(3).map(String::as_str),
            Some("caches" | "mobile documents" | "cloudstorage")
        )
    {
        return refuse("it is in the Library folder");
    }
    if cfg!(unix)
        && matches!(
            lower.first().map(String::as_str),
            Some("proc" | "sys" | "dev")
        )
    {
        return refuse("it is a system folder");
    }
    Ok(())
}

/// `save_attachment_to`: write the attachment to a file or folder a
/// program names (a folder: under the attachment's own name). Never over
/// an existing file unless `overwrite`, never a program or script, and
/// never into hidden, system or Mocky Mail's own folders.
pub async fn save_attachment_to(
    ctx: &Ctx,
    message_id: String,
    index: usize,
    path: String,
    overwrite: Option<bool>,
) -> AppResult<SavedAttachment> {
    let state = &ctx.state;
    let asked = PathBuf::from(&path);
    if !asked.is_absolute() {
        return Err(AppError::invalid(
            "Give the full path of a folder or file to save to.",
        ));
    }
    let (info, bytes) = load(state, &message_id, index).await?;
    check_not_program(&info.file_name, &bytes)?;
    // A folder: the attachment's own name inside it.
    let (dir, name) = if tokio::fs::metadata(&asked).await.is_ok_and(|m| m.is_dir()) {
        (asked.clone(), info.file_name.clone())
    } else {
        let name = asked
            .file_name()
            .map(|n| safe_file_name(&n.to_string_lossy()))
            .ok_or_else(|| {
                AppError::invalid("Give the full path of a folder or file to save to.")
            })?;
        let dir = asked.parent().map(Path::to_path_buf).ok_or_else(|| {
            AppError::invalid("Give the full path of a folder or file to save to.")
        })?;
        (dir, name)
    };
    let dir = real(&dir)
        .ok_or_else(|| AppError::invalid(format!("The folder {} doesn't exist.", dir.display())))?;
    // The name it is saved under must not make it a program either.
    check_not_program(&name, &bytes)?;
    let target = dir.join(&name);
    check_program_path(ctx, &target, false)?;
    let overwrite = overwrite.unwrap_or(false);
    match tokio::fs::symlink_metadata(&target).await {
        Ok(existing) if !overwrite || !existing.is_file() => {
            return Err(AppError::invalid(format!(
                "{} already exists. Choose another name, or pass overwrite: true to replace the file.",
                target.display()
            )));
        }
        _ => {}
    }
    if overwrite {
        tokio::fs::write(&target, &bytes).await?;
    } else {
        use tokio::io::AsyncWriteExt as _;
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .await?;
        file.write_all(&bytes).await?;
        file.flush().await?;
    }
    Ok(SavedAttachment {
        path: target.display().to_string(),
        file_name: name,
        mime_type: info.mime_type,
        size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
    })
}

/// A file a program names, ready to attach to a draft: checked like a
/// picked file (size, not a program or script) and like any path a
/// program names ([`check_program_path`]), then copied into the cache
/// where draft attachments live, so a later change to the file can't
/// change what is sent.
///
/// # Errors
/// `invalid` for a path that may not be used or a file that can't be
/// sent; `too_large` past 100 MB.
pub async fn attach_path(ctx: &Ctx, path: &str) -> AppResult<DraftAttachment> {
    let asked = PathBuf::from(path);
    if !asked.is_absolute() {
        return Err(AppError::invalid(format!(
            "{path}: give the full path of the file to attach."
        )));
    }
    let real_path = real(&asked)
        .ok_or_else(|| AppError::invalid(format!("{path} doesn't exist or can't be read.")))?;
    check_program_path(ctx, &real_path, true)?;
    let metadata = tokio::fs::metadata(&real_path).await?;
    if !metadata.is_file() {
        return Err(AppError::invalid(format!("{path} isn't a file.")));
    }
    let file_name = safe_file_name(
        &real_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    );
    if metadata.len() > MAX_ATTACHMENT_BYTES {
        return Err(AppError::new(
            "too_large",
            format!("{file_name} is too large to attach. The limit is 100 MB."),
        ));
    }
    let data = tokio::fs::read(&real_path).await?;
    attachment_policy::check_outgoing(&file_name, &data)
        .map_err(|refusal| AppError::invalid(format!("{file_name}: {refusal}")))?;
    let label = format!(
        "attached-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    );
    crate::outbox::cache_for_draft(&ctx.state, &label, &file_name, &data).await
}

/// `attach_file`: a file on this computer, by its full path, ready to put
/// in a `Draft`'s attachments (see [`attach_path`]).
pub async fn attach_file(ctx: &Ctx, path: String) -> AppResult<DraftAttachment> {
    attach_path(ctx, &path).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::tests::fixture;
    use crate::extract::Format;

    #[tokio::test]
    async fn attachments_are_read_as_text_a_page_at_a_time() {
        let f = fixture();
        let pdf = read_attachment(&f.ctx, f.message.clone(), 0, None, None)
            .await
            .unwrap();
        assert_eq!(pdf.format, Some(Format::Pdf));
        assert!(
            pdf.text.as_deref().unwrap().contains("Total KES 120000"),
            "{pdf:?}"
        );
        let word = read_attachment(&f.ctx, f.message.clone(), 1, None, None)
            .await
            .unwrap();
        assert_eq!(word.text.as_deref(), Some("Payment within 30 days"));
        assert_eq!(word.next_offset, None);
        // Pages.
        let first = read_attachment(&f.ctx, f.message.clone(), 1, None, Some(7))
            .await
            .unwrap();
        assert_eq!(first.text.as_deref(), Some("Payment"));
        assert_eq!((first.total_chars, first.next_offset), (22, Some(7)));
        let rest = read_attachment(&f.ctx, f.message.clone(), 1, Some(7), None)
            .await
            .unwrap();
        assert_eq!(rest.text.as_deref(), Some(" within 30 days"));
        // A program has no text, and says so.
        let program = read_attachment(&f.ctx, f.message.clone(), 2, None, None)
            .await
            .unwrap();
        assert!(program.text.is_none() && program.format.is_none());
        assert!(program.note.is_some());
        // A photo comes back to look at.
        let photo = read_attachment(&f.ctx, f.message.clone(), 3, None, None)
            .await
            .unwrap();
        assert_eq!(
            photo.image.map(|i| i.mime_type).as_deref(),
            Some("image/png")
        );
        let missing = read_attachment(&f.ctx, f.message.clone(), 9, None, None).await;
        assert_eq!(missing.err().map(|e| e.kind), Some("not_found"));
    }

    #[tokio::test]
    async fn downloads_go_to_the_cache_and_programs_are_refused() {
        let f = fixture();
        let saved = download_attachment(&f.ctx, f.message.clone(), 0)
            .await
            .unwrap();
        let path = PathBuf::from(&saved.path);
        assert!(path.starts_with(&f.ctx.state.cache_dir));
        assert!(std::fs::read(&path).unwrap().starts_with(b"%PDF-"));
        assert_eq!(saved.file_name, "quote.pdf");
        let program = download_attachment(&f.ctx, f.message.clone(), 2).await;
        assert_eq!(program.err().map(|e| e.kind), Some("invalid"));
    }

    #[tokio::test]
    async fn saving_to_a_path_never_overwrites_or_writes_programs_or_hidden_files() {
        let f = fixture();
        let folder = f.files.display().to_string();
        let saved = save_attachment_to(&f.ctx, f.message.clone(), 0, folder.clone(), None)
            .await
            .unwrap();
        assert_eq!(PathBuf::from(&saved.path).file_name().unwrap(), "quote.pdf");
        assert!(f.files.join("quote.pdf").is_file());
        let again = save_attachment_to(&f.ctx, f.message.clone(), 0, folder.clone(), None).await;
        assert_eq!(again.err().map(|e| e.kind), Some("invalid"));
        save_attachment_to(&f.ctx, f.message.clone(), 0, folder, Some(true))
            .await
            .unwrap();
        let renamed = f.files.join("Quote December.pdf");
        save_attachment_to(
            &f.ctx,
            f.message.clone(),
            0,
            renamed.display().to_string(),
            None,
        )
        .await
        .unwrap();
        assert!(renamed.is_file());
        let hidden = f.files.join(".config");
        std::fs::create_dir_all(&hidden).unwrap();
        let refused = [
            "quote.pdf".to_owned(),
            hidden.display().to_string(),
            f.files.join("run.exe").display().to_string(),
            f.files.join("missing").join("x.pdf").display().to_string(),
            f.ctx.state.cache_dir.display().to_string(),
        ];
        std::fs::create_dir_all(&f.ctx.state.cache_dir).unwrap();
        for path in refused {
            let result = save_attachment_to(&f.ctx, f.message.clone(), 0, path.clone(), None).await;
            assert_eq!(result.err().map(|e| e.kind), Some("invalid"), "{path}");
        }
        assert!(!hidden.join("quote.pdf").exists());
        // Programs aren't written anywhere.
        let program = save_attachment_to(
            &f.ctx,
            f.message.clone(),
            2,
            f.files.display().to_string(),
            None,
        )
        .await;
        assert_eq!(program.err().map(|e| e.kind), Some("invalid"));
        assert!(!f.files.join("setup.exe").exists());
    }

    #[tokio::test]
    async fn files_are_attached_by_path_as_copies_and_secrets_are_refused() {
        let f = fixture();
        let brochure = f.files.join("brochure.pdf");
        std::fs::write(&brochure, crate::extract::tests::tiny_pdf("Brochure")).unwrap();
        let attached = attach_file(&f.ctx, brochure.display().to_string())
            .await
            .unwrap();
        assert_eq!(attached.file_name, "brochure.pdf");
        let copy = PathBuf::from(&attached.path);
        assert!(copy.starts_with(f.ctx.state.cache_dir.join(DRAFT_COPIES_DIR)));
        assert!(lock(&f.ctx.state.picked_files).contains(&copy));
        // A copy: changing the file afterwards doesn't change what is sent.
        std::fs::write(&brochure, b"changed").unwrap();
        assert!(std::fs::read(&copy).unwrap().starts_with(b"%PDF-"));

        let hidden = f.files.join(".ssh");
        std::fs::create_dir_all(&hidden).unwrap();
        std::fs::write(hidden.join("notes.txt"), b"x").unwrap();
        std::fs::write(f.files.join("id_ed25519"), b"x").unwrap();
        std::fs::write(f.files.join("server.pem"), b"x").unwrap();
        std::fs::write(f.files.join("tool.exe"), b"MZ\x90\x00").unwrap();
        std::fs::create_dir_all(&f.ctx.state.cache_dir).unwrap();
        std::fs::write(f.ctx.state.cache_dir.join("other.txt"), b"x").unwrap();
        for path in [
            "brochure.pdf".to_owned(),
            hidden.join("notes.txt").display().to_string(),
            f.files.join("id_ed25519").display().to_string(),
            f.files.join("server.pem").display().to_string(),
            f.files.join("tool.exe").display().to_string(),
            f.files.join("nothing.pdf").display().to_string(),
            f.files.display().to_string(),
            f.ctx
                .state
                .cache_dir
                .join("other.txt")
                .display()
                .to_string(),
        ] {
            let result = attach_file(&f.ctx, path.clone()).await;
            assert_eq!(result.err().map(|e| e.kind), Some("invalid"), "{path}");
        }
    }

    #[test]
    fn key_and_password_files_are_known_by_name() {
        for name in [
            "id_rsa",
            "id_ed25519.pub",
            "Server.PEM",
            "vault.kdbx",
            "automation-token",
        ] {
            assert!(is_secret_name(name), "{name}");
        }
        for name in ["quotation.pdf", "keynote.pptx", "monkey.png"] {
            assert!(!is_secret_name(name), "{name}");
        }
    }

    #[test]
    fn pages_are_counted_in_characters() {
        assert_eq!(page_of("héllo", 1, 3), ("éll".to_owned(), 5, Some(4)));
        assert_eq!(page_of("héllo", 9, 3), (String::new(), 5, None));
    }
}
