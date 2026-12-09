//! The text inside an attachment, for AI tools reading mail
//! (`read_attachment`): plain text and web pages, PDFs, Word, Excel and
//! `PowerPoint` files (`.docx`, `.xlsx`, `.pptx`), `OpenDocument` files, and
//! attached emails.
//!
//! Attachments come from other people, so everything here reads untrusted
//! bytes: pure Rust only, a cap on what is read from inside a zip (Office
//! files are zips) so a small file can't unpack into gigabytes, a cap on
//! the text kept, and PDFs are read by the caller on a thread of their own
//! with a time limit ([`pdf_text`]).

use std::fmt::Write as _;
use std::io::Read as _;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

/// Most text kept from one file, characters. `read_attachment` hands it
/// out in pages.
pub const MAX_TEXT_CHARS: usize = 2_000_000;
/// Largest file read for its text, bytes.
pub const MAX_INPUT_BYTES: usize = 50 * 1024 * 1024;
/// Most bytes unpacked from one part of a zip.
const MAX_PART_BYTES: u64 = 64 * 1024 * 1024;
/// Most bytes unpacked from one zip in all.
const MAX_UNZIPPED_BYTES: u64 = 192 * 1024 * 1024;
/// Most parts of one zip looked at (slides, sheets).
const MAX_PARTS: usize = 2_000;
/// Most elements read from one XML part.
const MAX_ELEMENTS: usize = 5_000_000;

/// What kind of file it is, for reading its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Format {
    /// Plain text, CSV, Markdown, JSON, XML, logs.
    Text,
    /// A web page (`.html`), read as text.
    Html,
    /// PDF.
    Pdf,
    /// Word (`.docx`, `.docm`).
    Word,
    /// Excel (`.xlsx`, `.xlsm`).
    Spreadsheet,
    /// `PowerPoint` (`.pptx`, `.ppsx`).
    Presentation,
    /// `OpenDocument` text, spreadsheet or presentation (`.odt`, `.ods`,
    /// `.odp`).
    OpenDocument,
    /// An attached email (`.eml`, `message/rfc822`).
    Email,
    /// A photo (PNG, JPEG, GIF, WebP): shown, not read.
    Image,
}

fn extension(file_name: &str) -> String {
    let name = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_name)
        .trim_end_matches(['.', ' '])
        .to_ascii_lowercase();
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_owned())
        .unwrap_or_default()
}

fn is_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
}

fn is_pdf(bytes: &[u8]) -> bool {
    bytes
        .get(..bytes.len().min(1024))
        .unwrap_or(bytes)
        .windows(5)
        .any(|w| w == b"%PDF-")
}

fn is_image(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"\xff\xd8\xff")
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
}

/// Text, not a binary file: no NUL bytes near the start (UTF-16 with its
/// byte-order mark counts as text).
fn looks_like_text(bytes: &[u8]) -> bool {
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return true;
    }
    let head = bytes.get(..bytes.len().min(8192)).unwrap_or(bytes);
    !head.contains(&0)
}

/// The image's type, from its bytes.
#[must_use]
pub fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

/// How to read a file, judged from its name and type and checked against
/// its bytes (a "PDF" that isn't one is not read as one). `None`: there is
/// no text to read in it here.
#[must_use]
pub fn format_of(file_name: &str, mime_type: &str, bytes: &[u8]) -> Option<Format> {
    let ext = extension(file_name);
    let mime = mime_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let zip_kind = match ext.as_str() {
        "docx" | "docm" | "dotx" => Some(Format::Word),
        "xlsx" | "xlsm" | "xltx" => Some(Format::Spreadsheet),
        "pptx" | "pptm" | "ppsx" | "potx" => Some(Format::Presentation),
        "odt" | "ods" | "odp" | "ott" => Some(Format::OpenDocument),
        _ => match mime.as_str() {
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => {
                Some(Format::Word)
            }
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => {
                Some(Format::Spreadsheet)
            }
            "application/vnd.openxmlformats-officedocument.presentationml.presentation" => {
                Some(Format::Presentation)
            }
            m if m.starts_with("application/vnd.oasis.opendocument.") => Some(Format::OpenDocument),
            _ => None,
        },
    };
    if let Some(kind) = zip_kind {
        return is_zip(bytes).then_some(kind);
    }
    if ext == "pdf" || mime == "application/pdf" {
        return is_pdf(bytes).then_some(Format::Pdf);
    }
    if is_image(bytes) {
        return Some(Format::Image);
    }
    if ext == "eml" || mime == "message/rfc822" || mime == "message/global" {
        return looks_like_text(bytes).then_some(Format::Email);
    }
    if matches!(ext.as_str(), "html" | "htm" | "xhtml") || mime == "text/html" {
        return looks_like_text(bytes).then_some(Format::Html);
    }
    let text_ext = matches!(
        ext.as_str(),
        "txt"
            | "text"
            | "csv"
            | "tsv"
            | "log"
            | "md"
            | "markdown"
            | "json"
            | "xml"
            | "yaml"
            | "yml"
            | "ini"
            | "cfg"
            | "conf"
            | "toml"
            | "ics"
            | "vcf"
            | "rtf"
            | "sql"
    );
    // Bounce, read-receipt and abuse reports are plain "field: value" text.
    let text_mime = mime.starts_with("text/")
        || matches!(
            mime.as_str(),
            "application/json"
                | "application/xml"
                | "application/csv"
                | "application/rtf"
                | "message/delivery-status"
                | "message/global-delivery-status"
                | "message/disposition-notification"
                | "message/global-disposition-notification"
                | "message/feedback-report"
                | "message/global-headers"
        );
    // A PDF with another name is still a PDF.
    if !text_ext && !text_mime && is_pdf(bytes) {
        return Some(Format::Pdf);
    }
    ((text_ext || text_mime) && looks_like_text(bytes)).then_some(Format::Text)
}

/// Bytes as text: UTF-8 (a byte-order mark dropped), UTF-16 with a
/// byte-order mark, else Windows-1252 (what older Windows programs write).
#[must_use]
pub fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return encoding_rs::UTF_16LE.decode(bytes).0.into_owned();
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return encoding_rs::UTF_16BE.decode(bytes).0.into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned(),
    }
}

/// Keep at most [`MAX_TEXT_CHARS`].
fn capped(mut text: String) -> String {
    if let Some((at, _)) = text.char_indices().nth(MAX_TEXT_CHARS) {
        text.truncate(at);
    }
    text
}

/// Tidy extracted text: no trailing spaces on lines, at most one empty
/// line in a row, nothing blank at either end.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank = 0usize;
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            blank = blank.saturating_add(1);
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim().to_owned()
}

/// Read the text of a file of a [`Format`] other than PDF (see
/// [`pdf_text`]) and images (which have none).
///
/// # Errors
/// A sentence saying why it couldn't be read.
pub fn text_of(format: Format, bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err("The file is too large to read here.".into());
    }
    let text = match format {
        Format::Text => decode_text(bytes),
        Format::Html => html_text(&decode_text(bytes)),
        Format::Email => email_text(bytes)?,
        Format::Word => word_text(bytes)?,
        Format::Spreadsheet => spreadsheet_text(bytes)?,
        Format::Presentation => presentation_text(bytes)?,
        Format::OpenDocument => open_document_text(bytes)?,
        Format::Pdf => pdf_text(bytes)?,
        Format::Image => return Err("A photo has no text to read here.".into()),
    };
    Ok(capped(tidy(&text)))
}

/// A PDF's text. Slow on big files and the parser is not ours: call it
/// on a blocking thread with a time limit (as `read_attachment` does).
///
/// # Errors
/// When the PDF can't be read (damaged, password-protected), or has no
/// text (a scan).
pub fn pdf_text(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err("The PDF is too large to read here.".into());
    }
    let text = pdf_extract::extract_text_from_mem(bytes).map_err(|e| {
        let detail = e.to_string();
        if detail.to_ascii_lowercase().contains("encrypt") {
            "The PDF is password-protected, so its text can't be read here.".to_owned()
        } else {
            format!("The PDF couldn't be read: {detail}")
        }
    })?;
    let text = capped(tidy(&text));
    if text.trim().is_empty() {
        return Err(
            "The PDF has no text to read (it may be a scan). Save it and open it to see it.".into(),
        );
    }
    Ok(text)
}

fn html_text(html: &str) -> String {
    let clean = mail_core::sanitize::sanitize_html(html, mail_core::sanitize::RemoteContent::Block);
    mail_core::rich::html_to_text(&clean.html)
}

fn email_text(bytes: &[u8]) -> Result<String, String> {
    let summary = mail_core::message::parse_summary(bytes).map_err(|e| e.to_string())?;
    let body = mail_core::message::parse_body(bytes).map_err(|e| e.to_string())?;
    let people = |list: &[mail_core::message::Mailbox]| {
        list.iter()
            .map(|m| match &m.name {
                Some(name) => format!("{name} <{}>", m.address),
                None => m.address.clone(),
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut out = String::new();
    if let Some(from) = &summary.from {
        let _ = writeln!(out, "From: {}", people(std::slice::from_ref(from)));
    }
    if !summary.to.is_empty() {
        let _ = writeln!(out, "To: {}", people(&summary.to));
    }
    if !summary.cc.is_empty() {
        let _ = writeln!(out, "Cc: {}", people(&summary.cc));
    }
    if let Some(date) = summary
        .date
        .and_then(|d| chrono::DateTime::from_timestamp(d, 0))
    {
        let _ = writeln!(out, "Date: {}", date.to_rfc2822());
    }
    let _ = writeln!(out, "Subject: {}\n", summary.subject);
    match (&body.text, &body.html) {
        (Some(text), _) => out.push_str(text),
        (None, Some(html)) => out.push_str(&html_text(html)),
        (None, None) => {}
    }
    if !body.attachments.is_empty() {
        out.push_str("\n\nAttachments: ");
        out.push_str(
            &body
                .attachments
                .iter()
                .map(|a| a.file_name.clone())
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    Ok(out)
}

/// An Office or `OpenDocument` file, opened as the zip it is.
struct Package {
    zip: zip::ZipArchive<std::io::Cursor<Vec<u8>>>,
    unzipped: u64,
}

impl Package {
    fn open(bytes: &[u8]) -> Result<Self, String> {
        let zip = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec()))
            .map_err(|_| "The file is damaged or isn't what its name says.".to_owned())?;
        Ok(Self { zip, unzipped: 0 })
    }

    fn names(&self) -> Vec<String> {
        self.zip
            .file_names()
            .filter_map(Result::ok)
            .take(MAX_PARTS.saturating_mul(10))
            .map(std::borrow::Cow::into_owned)
            .collect()
    }

    /// One part, as text; `None` if there is no such part. Stops at the
    /// caps, so a zip bomb is refused rather than unpacked.
    fn part(&mut self, name: &str) -> Result<Option<String>, String> {
        let Ok(file) = self.zip.by_name(name) else {
            return Ok(None);
        };
        let room = MAX_UNZIPPED_BYTES.saturating_sub(self.unzipped);
        let cap = MAX_PART_BYTES.min(room);
        let mut data = Vec::new();
        file.take(cap.saturating_add(1))
            .read_to_end(&mut data)
            .map_err(|_| "The file is damaged.".to_owned())?;
        let len = u64::try_from(data.len()).unwrap_or(u64::MAX);
        if len > cap {
            return Err("The file unpacks to too much to read here.".into());
        }
        self.unzipped = self.unzipped.saturating_add(len);
        Ok(Some(String::from_utf8_lossy(&data).into_owned()))
    }
}

fn local(name: &str) -> String {
    name.rsplit(':').next().unwrap_or_default().to_owned()
}

fn attr(e: &BytesStart<'_>, wanted: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| local(a.key.as_ref()) == wanted)
        .map(|a| unescape(&a.value))
}

/// XML's character references and the five named ones.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        let (before, tail) = rest.split_at(at);
        out.push_str(before);
        let after = tail.get(1..).unwrap_or_default();
        let decoded = after
            .find(';')
            .filter(|end| *end <= 10)
            .and_then(|end| Some((reference(after.get(..end)?)?, end)));
        if let Some((c, end)) = decoded {
            out.push(c);
            rest = after.get(end.saturating_add(1)..).unwrap_or_default();
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn reference(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

/// What a walk over an XML part sees.
enum Seen<'a> {
    /// An element starts (an empty one, `<x/>`, is also said to end).
    Start(&'a str, &'a BytesStart<'a>),
    /// An element ends.
    End(&'a str),
    /// Text inside the innermost open element, unescaped.
    Text(&'a str),
}

/// Walk an XML part, calling `visit` for each element and piece of text,
/// with the names of the open elements. Untrusted: element-capped.
fn walk(xml: &str, mut visit: impl FnMut(&[String], Seen<'_>)) -> Result<(), String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut open: Vec<String> = Vec::new();
    let mut count = 0usize;
    loop {
        let event = reader
            .read_event()
            .map_err(|_| "The file is damaged.".to_owned())?;
        match event {
            Event::Start(e) => {
                count = count.saturating_add(1);
                if count > MAX_ELEMENTS || open.len() > 256 {
                    return Err("The file is too large to read here.".into());
                }
                let name = local(e.name().as_ref());
                visit(&open, Seen::Start(&name, &e));
                open.push(name);
            }
            Event::Empty(e) => {
                count = count.saturating_add(1);
                if count > MAX_ELEMENTS {
                    return Err("The file is too large to read here.".into());
                }
                let name = local(e.name().as_ref());
                visit(&open, Seen::Start(&name, &e));
                visit(&open, Seen::End(&name));
            }
            Event::End(_) => {
                if let Some(name) = open.pop() {
                    visit(&open, Seen::End(&name));
                }
            }
            Event::Text(t) => {
                let raw: &str = t.as_ref();
                visit(&open, Seen::Text(&unescape(raw)));
            }
            Event::GeneralRef(r) => {
                let name: &str = r.as_ref();
                let text = unescape(&format!("&{name};"));
                visit(&open, Seen::Text(&text));
            }
            Event::CData(c) => {
                let data: &str = c.as_ref();
                visit(&open, Seen::Text(data));
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(())
}

/// The text of a `WordprocessingML` part (`word/document.xml`): runs of
/// `w:t`, paragraphs on lines, table cells split by tabs.
fn wordml_text(xml: &str) -> Result<String, String> {
    let mut out = String::new();
    walk(xml, |open, seen| match seen {
        Seen::Text(text) if open.last().is_some_and(|n| n == "t") => out.push_str(text),
        Seen::Start("tab", _) | Seen::End("tc") => out.push('\t'),
        Seen::Start("br" | "cr", _) | Seen::End("p" | "tr") => out.push('\n'),
        _ => {}
    })?;
    Ok(out)
}

fn word_text(bytes: &[u8]) -> Result<String, String> {
    let mut package = Package::open(bytes)?;
    let body = package
        .part("word/document.xml")?
        .ok_or("The Word file has no document in it.")?;
    let mut out = wordml_text(&body)?;
    for extra in ["word/footnotes.xml", "word/endnotes.xml"] {
        if let Some(xml) = package.part(extra)? {
            let text = wordml_text(&xml)?;
            if !text.trim().is_empty() {
                out.push_str("\n\n");
                out.push_str(&text);
            }
        }
    }
    Ok(out)
}

/// The number in a part name (`ppt/slides/slide12.xml` → 12), for order.
fn part_number(name: &str, prefix: &str) -> Option<u32> {
    name.strip_prefix(prefix)?
        .strip_suffix(".xml")?
        .parse()
        .ok()
}

fn presentation_text(bytes: &[u8]) -> Result<String, String> {
    let mut package = Package::open(bytes)?;
    let mut slides: Vec<(u32, String)> = package
        .names()
        .into_iter()
        .filter_map(|n| part_number(&n, "ppt/slides/slide").map(|k| (k, n)))
        .collect();
    slides.sort();
    slides.truncate(MAX_PARTS);
    let mut out = String::new();
    for (number, name) in slides {
        let Some(xml) = package.part(&name)? else {
            continue;
        };
        let _ = writeln!(out, "--- Slide {number} ---");
        walk(&xml, |open, seen| match seen {
            Seen::Text(text) if open.last().is_some_and(|n| n == "t") => out.push_str(text),
            Seen::Start("br", _) | Seen::End("p") => out.push('\n'),
            _ => {}
        })?;
        out.push('\n');
    }
    Ok(out)
}

/// A cell reference's column, from 0 (`C7` → 2).
fn column_of(reference: &str) -> Option<usize> {
    let mut column = 0usize;
    let mut any = false;
    for c in reference.chars().take_while(char::is_ascii_alphabetic) {
        any = true;
        let digit = usize::from(
            u8::try_from(c.to_ascii_uppercase())
                .ok()?
                .checked_sub(b'A')?,
        );
        column = column.checked_mul(26)?.checked_add(digit.checked_add(1)?)?;
    }
    any.then(|| column.saturating_sub(1))
}

/// The most empty columns filled in before a cell, so a far-off cell
/// (`XFD1`) can't make a line of 16,000 tabs.
const MAX_COLUMN_GAP: usize = 64;

fn sheet_text(xml: &str, shared: &[String]) -> Result<String, String> {
    let mut out = String::new();
    let mut column = 0usize;
    let mut cell_type = String::new();
    let mut value = String::new();
    let mut in_value = false;
    walk(xml, |open, seen| match seen {
        Seen::Start("c", e) => {
            cell_type = attr(e, "t").unwrap_or_default();
            value.clear();
            if let Some(target) = attr(e, "r").as_deref().and_then(column_of) {
                let gap = target.saturating_sub(column).min(MAX_COLUMN_GAP);
                for _ in 0..gap {
                    out.push('\t');
                }
                column = column.saturating_add(gap);
            }
        }
        Seen::Start("v", _) => in_value = true,
        Seen::End("v") => in_value = false,
        Seen::Text(text)
            if in_value || (open.last().is_some_and(|n| n == "t") && cell_type == "inlineStr") =>
        {
            value.push_str(text);
        }
        Seen::End("c") => {
            let shown = if cell_type == "s" {
                value
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| shared.get(i))
                    .cloned()
                    .unwrap_or_default()
            } else if cell_type == "b" {
                if value.trim() == "1" { "TRUE" } else { "FALSE" }.to_owned()
            } else {
                value.clone()
            };
            out.push_str(&shown.replace(['\t', '\n', '\r'], " "));
            out.push('\t');
            column = column.saturating_add(1);
        }
        Seen::End("row") => {
            while out.ends_with('\t') {
                out.pop();
            }
            out.push('\n');
            column = 0;
        }
        _ => {}
    })?;
    Ok(out)
}

fn spreadsheet_text(bytes: &[u8]) -> Result<String, String> {
    let mut package = Package::open(bytes)?;
    // Shared strings: each `si`, its `t` runs joined (phonetic runs left out).
    let mut shared = Vec::new();
    if let Some(xml) = package.part("xl/sharedStrings.xml")? {
        let mut current = String::new();
        walk(&xml, |open, seen| match seen {
            Seen::Start("si", _) => current.clear(),
            Seen::Text(text)
                if open.last().is_some_and(|n| n == "t") && !open.iter().any(|n| n == "rPh") =>
            {
                current.push_str(text);
            }
            Seen::End("si") => shared.push(std::mem::take(&mut current)),
            _ => {}
        })?;
    }
    // Sheets in the workbook's order, with their names.
    let mut relations = Vec::new();
    if let Some(xml) = package.part("xl/_rels/workbook.xml.rels")? {
        walk(&xml, |_, seen| {
            if let Seen::Start("Relationship", e) = seen
                && let (Some(id), Some(target)) = (attr(e, "Id"), attr(e, "Target"))
            {
                relations.push((id, target));
            }
        })?;
    }
    let mut sheets: Vec<(String, String)> = Vec::new();
    if let Some(xml) = package.part("xl/workbook.xml")? {
        walk(&xml, |_, seen| {
            if let Seen::Start("sheet", e) = seen {
                let name = attr(e, "name").unwrap_or_default();
                let target = attr(e, "id").and_then(|id| {
                    relations
                        .iter()
                        .find(|(rid, _)| *rid == id)
                        .map(|(_, t)| t.clone())
                });
                if let Some(target) = target {
                    let path = match target.strip_prefix('/') {
                        Some(absolute) => absolute.to_owned(),
                        None => format!("xl/{target}"),
                    };
                    sheets.push((name, path));
                }
            }
        })?;
    }
    if sheets.is_empty() {
        let mut numbered: Vec<(u32, String)> = package
            .names()
            .into_iter()
            .filter_map(|n| part_number(&n, "xl/worksheets/sheet").map(|k| (k, n)))
            .collect();
        numbered.sort();
        sheets = numbered
            .into_iter()
            .map(|(k, n)| (format!("Sheet{k}"), n))
            .collect();
    }
    sheets.truncate(MAX_PARTS);
    let mut out = String::new();
    for (name, path) in sheets {
        let Some(xml) = package.part(&path)? else {
            continue;
        };
        let _ = writeln!(out, "--- Sheet: {name} ---");
        out.push_str(&sheet_text(&xml, &shared)?);
        out.push('\n');
    }
    Ok(out)
}

fn open_document_text(bytes: &[u8]) -> Result<String, String> {
    let mut package = Package::open(bytes)?;
    let xml = package
        .part("content.xml")?
        .ok_or("The OpenDocument file has no content in it.")?;
    let mut out = String::new();
    walk(&xml, |_, seen| match seen {
        Seen::Text(text) => out.push_str(text),
        Seen::Start("tab", _) | Seen::End("table-cell") => out.push('\t'),
        Seen::Start("s", e) => {
            let count = attr(e, "c")
                .and_then(|c| c.parse::<usize>().ok())
                .unwrap_or(1)
                .min(64);
            for _ in 0..count {
                out.push(' ');
            }
        }
        Seen::Start("line-break", _) | Seen::End("p" | "h" | "table-row") => out.push('\n'),
        Seen::End("page") => out.push_str("\n\n"),
        _ => {}
    })?;
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Write as _;

    use super::*;

    pub(crate) fn zip_of(parts: &[(&str, &str)]) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut out);
            for (name, body) in parts {
                zip.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(body.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        }
        out.into_inner()
    }

    #[test]
    fn formats_come_from_names_and_are_checked_against_the_bytes() {
        let docx = zip_of(&[("word/document.xml", "<w:document/>")]);
        assert_eq!(format_of("a.docx", "", &docx), Some(Format::Word));
        // A "Word file" that isn't a zip isn't read as one.
        assert_eq!(format_of("a.docx", "", b"MZ\x90\x00"), None);
        assert_eq!(
            format_of("scan.pdf", "application/pdf", b"%PDF-1.7 ..."),
            Some(Format::Pdf)
        );
        assert_eq!(format_of("scan.pdf", "application/pdf", b"<html>"), None);
        assert_eq!(
            format_of("notes.txt", "text/plain", b"hello"),
            Some(Format::Text)
        );
        assert_eq!(format_of("blob.txt", "text/plain", b"a\0b"), None);
        assert_eq!(
            format_of(
                "photo",
                "application/octet-stream",
                b"\x89PNG\r\n\x1a\nrest"
            ),
            Some(Format::Image)
        );
        assert_eq!(format_of("page.html", "", b"<p>Hi</p>"), Some(Format::Html));
        assert_eq!(format_of("tool.exe", "", b"MZ\x90"), None);
        assert_eq!(
            format_of("report", "application/octet-stream", b"%PDF-1.4"),
            Some(Format::Pdf)
        );
    }

    #[test]
    fn bounce_and_receipt_reports_read_as_text() {
        let status = b"Reporting-MTA: dns; a.example\r\n\r\nFinal-Recipient: rfc822; x@y.example\r\nAction: failed\r\nStatus: 5.1.1\r\n";
        // Mail servers often give the part no file name at all.
        assert_eq!(
            format_of("attachment", "message/delivery-status", status),
            Some(Format::Text)
        );
        assert_eq!(
            format_of("", "Message/Global-Delivery-Status; charset=utf-8", status),
            Some(Format::Text)
        );
        assert_eq!(
            format_of(
                "",
                "message/disposition-notification",
                b"Disposition: manual-action/MDN-sent-manually; displayed\r\n"
            ),
            Some(Format::Text)
        );
        assert_eq!(
            format_of("", "message/feedback-report", b"Feedback-Type: abuse\r\n"),
            Some(Format::Text)
        );
        assert_eq!(
            format_of("", "message/global", b"Subject: Hi\r\n\r\nBody"),
            Some(Format::Email)
        );
        let text = text_of(Format::Text, status).unwrap();
        assert!(text.contains("Status: 5.1.1"), "{text}");
        // Still checked against the bytes.
        assert_eq!(format_of("", "message/delivery-status", b"a\0b"), None);
    }

    #[test]
    fn text_is_decoded_whatever_wrote_it() {
        assert_eq!(decode_text(b"\xEF\xBB\xBFcaf\xC3\xA9"), "café");
        assert_eq!(decode_text(b"caf\xE9"), "café");
        assert_eq!(decode_text(&[0xFF, 0xFE, b'h', 0, b'i', 0]), "hi");
    }

    #[test]
    fn word_documents_read_as_paragraphs() {
        let docx = zip_of(&[(
            "word/document.xml",
            r#"<w:document xmlns:w="x"><w:body>
              <w:p><w:r><w:t>Quotation for</w:t></w:r><w:r><w:t xml:space="preserve"> Granite &amp; Co</w:t></w:r></w:p>
              <w:p><w:r><w:t>Total</w:t><w:tab/><w:t>KES 1,200</w:t></w:r></w:p>
              <w:tbl><w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
            </w:body></w:document>"#,
        )]);
        let text = text_of(Format::Word, &docx).unwrap();
        assert!(
            text.starts_with("Quotation for Granite & Co\nTotal\tKES 1,200"),
            "{text}"
        );
        assert!(text.contains('A') && text.contains('B'));
    }

    #[test]
    fn spreadsheets_read_as_rows_with_sheet_names() {
        let xlsx = zip_of(&[
            (
                "xl/workbook.xml",
                r#"<workbook xmlns:r="r"><sheets><sheet name="Prices" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#,
            ),
            (
                "xl/sharedStrings.xml",
                r"<sst><si><t>Item</t></si><si><t>Cement</t></si><si><r><t>Pri</t></r><r><t>ce</t></r></si></sst>",
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<worksheet><sheetData>
                  <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>2</v></c></row>
                  <row r="2"><c r="A2" t="s"><v>1</v></c><c r="C2"><v>750</v></c><c r="D2" t="inlineStr"><is><t>bags</t></is></c></row>
                </sheetData></worksheet>"#,
            ),
        ]);
        let text = text_of(Format::Spreadsheet, &xlsx).unwrap();
        assert_eq!(
            text,
            "--- Sheet: Prices ---\nItem\tPrice\nCement\t\t750\tbags"
        );
    }

    #[test]
    fn far_off_cells_dont_make_endless_lines() {
        let xml =
            r#"<worksheet><sheetData><row><c r="XFD1"><v>1</v></c></row></sheetData></worksheet>"#;
        let text = sheet_text(xml, &[]).unwrap();
        assert!(text.len() < 100);
    }

    #[test]
    fn presentations_read_slide_by_slide_in_order() {
        let pptx = zip_of(&[
            (
                "ppt/slides/slide10.xml",
                "<p:sld><a:p><a:r><a:t>Last</a:t></a:r></a:p></p:sld>",
            ),
            (
                "ppt/slides/slide2.xml",
                "<p:sld><a:p><a:r><a:t>First</a:t></a:r></a:p></p:sld>",
            ),
        ]);
        let text = text_of(Format::Presentation, &pptx).unwrap();
        assert_eq!(text, "--- Slide 2 ---\nFirst\n\n--- Slide 10 ---\nLast");
    }

    #[test]
    fn open_documents_read_as_paragraphs() {
        let odt = zip_of(&[(
            "content.xml",
            r#"<office:document-content><office:body><office:text>
              <text:h>Site visit</text:h><text:p>Ten<text:s text:c="2"/>o'clock<text:tab/>Thika</text:p>
            </office:text></office:body></office:document-content>"#,
        )]);
        let text = text_of(Format::OpenDocument, &odt).unwrap();
        assert!(text.contains("Site visit\n"), "{text}");
        assert!(text.contains("Ten  o'clock\tThika"), "{text}");
    }

    #[test]
    fn web_pages_and_emails_read_as_text() {
        let html = text_of(
            Format::Html,
            b"<html><script>alert(1)</script><p>Hello <b>there</b></p></html>",
        )
        .unwrap();
        assert!(
            html.contains("Hello there") && !html.contains("alert"),
            "{html}"
        );
        let eml = b"From: Ann <ann@example.com>\r\nTo: don@example.com\r\nSubject: Plans\r\nContent-Type: text/plain\r\n\r\nSee attached.\r\n";
        let text = text_of(Format::Email, eml).unwrap();
        assert!(text.contains("From: Ann <ann@example.com>"), "{text}");
        assert!(text.contains("Subject: Plans") && text.contains("See attached."));
    }

    #[test]
    fn zip_bombs_and_damaged_files_are_refused() {
        // One part that unpacks past the cap.
        let mut out = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut out);
            zip.start_file(
                "word/document.xml",
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
            let chunk = vec![b'a'; 1024 * 1024];
            for _ in 0..65 {
                zip.write_all(&chunk).unwrap();
            }
            zip.finish().unwrap();
        }
        let bomb = out.into_inner();
        assert!(bomb.len() < 1024 * 1024);
        assert!(text_of(Format::Word, &bomb).is_err());
        assert!(text_of(Format::Word, b"PK\x03\x04 not really").is_err());
        assert!(text_of(Format::Spreadsheet, b"PK\x03\x04").is_err());
    }

    #[test]
    fn a_pdf_s_text_is_read() {
        let text = pdf_text(&tiny_pdf("Invoice 42 due Friday")).unwrap();
        assert!(text.contains("Invoice 42 due Friday"), "{text:?}");
        assert!(pdf_text(b"%PDF-1.4 garbage").is_err());
    }

    /// A one-page PDF showing `words` in Helvetica.
    pub(crate) fn tiny_pdf(words: &str) -> Vec<u8> {
        let stream = format!("BT /F1 12 Tf 72 720 Td ({words}) Tj ET");
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_owned(),
            format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_owned(),
        ];
        let size = objects.len().saturating_add(1);
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (number, body) in (1..).zip(objects.iter()) {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{number} 0 obj\n{body}\nendobj\n").as_bytes());
        }
        let xref = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n")
                .as_bytes(),
        );
        pdf
    }
}
