//! Which of mail-app's commands the browser may run (`POST /api/call/…`).
//!
//! Every command in `mail_app::registry` is in exactly one of three lists,
//! and a test checks it, so a new command can't reach the web until someone
//! decides it should:
//!
//! - [`REMOTE`]: commands the registry marks callable from outside the app
//!   that make sense in the browser;
//! - [`HOSTED`]: commands for the app's own window only, which the server's
//!   host carries out the web way: file pickers take the files the browser
//!   uploaded just before, saves become one-time downloads, and Google and
//!   Microsoft sign-in redirects the browser and comes back to
//!   `/oauth/callback`;
//! - [`EXCLUDED`]: everything else, with the reason.

/// Callable from outside the app, and sensible on the web.
pub const REMOTE: &[&str] = &[
    "suggest_servers",
    "list_accounts",
    "add_account",
    "update_account",
    "add_exchange_account",
    "remove_account",
    "preview_attachment",
    "list_calendars",
    "set_calendar_visible",
    "list_events",
    "get_event",
    "save_event",
    "delete_event",
    "get_free_busy",
    "sync_calendars",
    "resolve_recipients",
    "contact_card_attachment",
    "message_as_attachment",
    "list_contacts",
    "get_contact",
    "save_contact",
    "delete_contact",
    "list_contact_groups",
    "save_contact_group",
    "delete_contact_group",
    "sync_contacts",
    "create_folder",
    "rename_folder",
    "delete_folder",
    "answer_invitation",
    "remove_cancelled_event",
    "apply_invitation_reply",
    "list_folders",
    "list_messages",
    "set_focus_rule",
    "preview_body",
    "get_thread",
    "get_message",
    "set_flags",
    "suggest_recipients",
    "move_messages",
    "delete_forever",
    "sync_now",
    "parse_mailto",
    "message_source",
    "copy_messages",
    "mark_junk",
    "list_categories",
    "save_category",
    "delete_category",
    "set_categories",
    "set_folder_favorite",
    "reorder_accounts",
    "check_draft",
    "send_message",
    "save_draft",
    "list_outbox",
    "outbox_send_now",
    "outbox_cancel",
    "outbox_edit",
    "attachments_for_draft",
    "get_out_of_office",
    "set_out_of_office",
    "answer_read_receipt",
    "list_due_reminders",
    "dismiss_reminder",
    "snooze_reminder",
    "parse_search",
    "list_rules",
    "save_rule",
    "delete_rule",
    "reorder_rules",
    "run_rules",
    "preview_rule",
    "list_image_senders",
    "trust_image_sender",
    "untrust_image_sender",
    "list_keys",
    "remove_key",
    "set_key_trusted",
    "set_account_key",
    "get_account_keys",
    "set_preferred_kind",
    "check_encryption",
    "get_settings",
    "set_settings",
    "get_signature",
    "list_signatures",
    "save_signature",
    "delete_signature",
    "list_saved_replies",
    "save_saved_reply",
    "delete_saved_reply",
    "render_saved_reply",
    "set_signature_defaults",
    "set_signature_image_width",
    "remove_signature_image",
    "list_task_lists",
    "list_tasks",
    "save_task",
    "delete_task",
    "sync_tasks",
];

/// For the app's own window only; the server's host does the
/// host-interactive part the web way.
pub const HOSTED: &[&str] = &[
    // Google and Microsoft sign-in: a redirect to the provider and back.
    "add_oauth_account",
    "reconnect_account",
    "connect_calendar_and_contacts",
    // File pickers: the files the browser uploaded just before.
    "pick_attachments",
    "import_mail_files",
    "import_calendar_file",
    "import_contacts_file",
    "import_pst",
    "import_key",
    "set_signature_image",
    // Saves: a one-time download.
    "save_attachment",
    "save_message",
    "export_mail",
    "export_calendar",
    "export_contacts",
    "export_public_key",
];

/// Not on the web, and why.
pub const EXCLUDED: &[(&str, &str)] = &[
    (
        "read_attachment",
        "for AI tools on the user's own computer; reading PDFs on a shared server would let one user slow it for all",
    ),
    (
        "download_attachment",
        "writes a copy for programs on the same computer; the browser downloads attachments itself",
    ),
    (
        "save_attachment_to",
        "writes to a path on the computer, which on a server is the server's disk",
    ),
    (
        "attach_file",
        "reads a path on the computer, which on a server is the server's disk",
    ),
    (
        "search_messages",
        "a shortcut for AI tools; the web interface searches with list_messages",
    ),
    (
        "list_drafts",
        "a shortcut for AI tools; the web interface lists Drafts with list_messages",
    ),
    (
        "get_draft",
        "a shortcut for AI tools; the web interface continues drafts with get_message and attachments_for_draft",
    ),
    (
        "create_draft",
        "for AI tools; takes files by path, and the web interface saves drafts with save_draft",
    ),
    (
        "update_draft",
        "for AI tools; takes files by path, and the web interface saves drafts with save_draft",
    ),
    (
        "delete_draft",
        "a shortcut for AI tools; the web interface uses move_messages",
    ),
    (
        "send_draft",
        "a shortcut for AI tools; the web interface sends with send_message",
    ),
    (
        "send_email",
        "for AI tools; takes files by path, and the web interface sends with send_message",
    ),
    (
        "reply_to_message",
        "for AI tools; takes files by path, and the web interface writes replies itself",
    ),
    (
        "forward_message",
        "for AI tools; takes files by path, and the web interface writes forwards itself",
    ),
    (
        "open_attachment",
        "opens a file on the computer; the browser downloads it instead",
    ),
    (
        "open_external",
        "opens a link on the computer; the browser opens links itself",
    ),
    (
        "open_message_window",
        "a window of its own; the browser opens a tab itself",
    ),
    (
        "open_compose_window",
        "a window of its own; the browser opens a tab itself",
    ),
    (
        "take_compose_draft",
        "hands a draft to a desktop window; the browser hands it to its tab itself",
    ),
    (
        "print_html",
        "Android's print screen; the browser prints the page",
    ),
    (
        "take_mailto",
        "what the desktop app was started with (shared by the whole process)",
    ),
    (
        "take_opened_files",
        "files the desktop app was asked to open (shared by the whole process)",
    ),
    (
        "read_message_file",
        "reads a path on the computer running the app",
    ),
    (
        "import_message_file",
        "reads a path on the computer running the app",
    ),
    (
        "import_opened_file",
        "reads a path on the computer running the app",
    ),
    (
        "get_automation_info",
        "the automation channel is for programs on the user's own computer",
    ),
    (
        "reset_automation_token",
        "the automation channel is for programs on the user's own computer",
    ),
    (
        "get_ai_settings",
        "in-app AI keeps the user's own API key on their own device",
    ),
    (
        "save_ai_settings",
        "in-app AI keeps the user's own API key on their own device",
    ),
    (
        "test_ai_key",
        "in-app AI keeps the user's own API key on their own device",
    ),
    (
        "ai_summarize",
        "in-app AI keeps the user's own API key on their own device",
    ),
    (
        "ai_translate",
        "in-app AI keeps the user's own API key on their own device",
    ),
    (
        "ai_check_message",
        "in-app AI keeps the user's own API key on their own device",
    ),
    (
        "ai_find_actions",
        "in-app AI keeps the user's own API key on their own device",
    ),
    (
        "ai_ask_attachments",
        "in-app AI keeps the user's own API key on their own device",
    ),
    (
        "ai_draft_reply",
        "in-app AI keeps the user's own API key on their own device",
    ),
    (
        "check_for_update",
        "the server's operator updates it, not each user",
    ),
    (
        "install_update",
        "the server's operator updates it, not each user",
    ),
];

/// Whether the browser may run `command`.
#[must_use]
pub fn allowed(command: &str) -> bool {
    REMOTE.contains(&command) || HOSTED.contains(&command)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn every_command_is_decided_once() {
        let registered: HashSet<&str> = mail_app::registry::commands()
            .iter()
            .map(|c| c.name)
            .collect();
        let mut seen = HashSet::new();
        for name in REMOTE
            .iter()
            .chain(HOSTED)
            .chain(EXCLUDED.iter().map(|(n, _)| n))
        {
            assert!(registered.contains(name), "{name} isn't a command");
            assert!(seen.insert(*name), "{name} is listed twice");
        }
        for name in &registered {
            assert!(
                seen.contains(name),
                "{name} is new: put it in REMOTE, HOSTED or EXCLUDED"
            );
        }
    }

    #[test]
    fn remote_commands_are_marked_remote_and_hosted_ones_are_not() {
        for name in REMOTE {
            let info = mail_app::registry::command(name).unwrap();
            assert!(info.remote, "{name} is for the app's window only");
        }
        for name in HOSTED {
            let info = mail_app::registry::command(name).unwrap();
            assert!(!info.remote, "{name} belongs in REMOTE");
        }
    }

    #[test]
    fn desktop_only_and_risky_commands_are_refused() {
        for name in [
            "open_message_window",
            "open_compose_window",
            "take_compose_draft",
            "install_update",
            "check_for_update",
            "get_automation_info",
            "reset_automation_token",
            "print_html",
            "open_external",
            "open_attachment",
            "read_message_file",
            "import_message_file",
            "import_opened_file",
            "take_mailto",
            "take_opened_files",
            "launch_rockets",
        ] {
            assert!(!allowed(name), "{name}");
        }
        for name in [
            "list_messages",
            "send_message",
            "pick_attachments",
            "save_attachment",
            "add_oauth_account",
        ] {
            assert!(allowed(name), "{name}");
        }
    }
}
