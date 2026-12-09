# Scripts and AI tools: the command line and the MCP server

Mocky Mail on a computer can be used by scripts and AI assistants on the
same computer, through the `mocky-mail` command line and the MCP server
built into it (`mocky-mail mcp`). They talk to the running app; the app does
the work, with the accounts, rules and security settings it already has.

## Turning it on

Open **Settings › Automation** in Mocky Mail and choose:

- **Off** (the default): nothing can reach the app.
- **Read only**: programs can list and read mail, folders, contacts,
  calendars and settings, and search. They can't send, move, delete or
  change anything.
- **Full access**: programs can also send mail (through the Outbox, so Undo
  Send still applies), move, flag, delete, and change contacts, events,
  rules and settings, save attachments to a folder, and attach files from
  your computer to the mail they write.

Some things always need you at the computer, whatever the setting: file
pickers and save dialogs, signing in with Google or Microsoft in the
browser, opening links and files, printing, installing updates, and making a
new automation secret. A program can't change the automation setting
itself.

Settings › Automation also shows where the command line is, and a
ready-made MCP configuration to copy.

## The command line

The installers put `mocky-mail` next to the app:

| System | Where |
|---|---|
| Windows | `C:\Program Files\Mocky Mail\mocky-mail.exe` (the app's install folder) |
| macOS | `/Applications/Mocky Mail.app/Contents/MacOS/mocky-mail` |
| Linux (`.deb`, `.rpm`) | `/usr/bin/mocky-mail` |

```text
mocky-mail accounts                     the accounts
mocky-mail folders don@example.com      an account's folders (id or address)
mocky-mail list                         the newest mail in every inbox
mocky-mail list --folder <id> --unread --limit 50
mocky-mail search from:ann invoice      search every account
mocky-mail read <message-id>            show a message (attachments numbered [0], [1], …)
mocky-mail attachment <message-id> 0    print the text of its first attachment (PDF, Word, Excel, …)
mocky-mail attachment <message-id> 0 --save ~/Downloads
mocky-mail send --from don@example.com --to ann@example.com \
    --subject "Site visit" --body "See you at 10." [--cc …] [--bcc …] [--html page.html] \
    [--attach quote.pdf --attach plan.png] [--at 2026-12-10T09:00]
mocky-mail commands                     every command the app allows now
mocky-mail call get_message '{"id":"<message-id>","allowRemote":false}'
mocky-mail mcp                          the MCP server (for AI tools)
```

`--json` prints any result as JSON. `call` runs any command of
[`docs/ipc.md`](ipc.md) with its camelCase arguments; `commands` lists them
with their arguments.

When the app isn't running, or automation is off, the command line says so
("Turn on Settings › Automation in Mocky Mail") and exits with status 1.

## MCP: Claude Desktop and other AI tools

The MCP server speaks the Model Context Protocol (version 2025-06-18) over
standard input and output. Its tools are the commands the app allows in its
current mode, each with a description and a JSON schema for its arguments;
errors from the app come back as tool errors the model can read.

**Claude Desktop**: Settings › Developer › Edit Config, then add (with the
path from Settings › Automation in Mocky Mail):

```json
{
  "mcpServers": {
    "mocky-mail": {
      "command": "C:\\Program Files\\Mocky Mail\\mocky-mail.exe",
      "args": ["mcp"]
    }
  }
}
```

On macOS the command is
`/Applications/Mocky Mail.app/Contents/MacOS/mocky-mail`; on Linux
`/usr/bin/mocky-mail`. Restart Claude Desktop; the Mocky Mail tools appear
while the app is running with automation on.

**Claude Code**: `claude mcp add mocky-mail -- /usr/bin/mocky-mail mcp` (with
your system's path).

**Other MCP clients** (Cursor, VS Code, …): add a stdio server whose command
is the `mocky-mail` program and whose argument is `mcp`.

### What an AI assistant can do

Every command the mode allows is a tool. Besides the app's own commands
(`list_messages`, `get_message`, `move_messages`, `set_flags`, …), there are
tools shaped for assistants, much like the ones mail connectors for AI
assistants offer:

| To… | Tool | Mode |
|---|---|---|
| Search mail, as conversations or messages | `search_messages` (`threads: true`) | Read only |
| Read a message, or its whole conversation | `get_message`, `get_thread` | Read only |
| Read an attachment: the text of a PDF, Word, Excel, PowerPoint, OpenDocument, text or CSV file, a web page or an attached email; or see a photo | `read_attachment` (a page at a time; `nextOffset` says where more starts) | Read only |
| Keep a copy of an attachment and get its path | `download_attachment` (in Mocky Mail's cache folder, emptied when the app starts) | Read only |
| Save an attachment to a folder | `save_attachment_to` | Full access |
| List, read, write, change, send or delete drafts | `list_drafts`, `get_draft`, `create_draft`, `update_draft`, `send_draft`, `delete_draft` | `create`/`update`/`send`/`delete`: Full access |
| Write and send a message, now or later (`sendAt`) | `send_email` | Full access |
| Reply (or reply to all), forward | `reply_to_message`, `forward_message` (saved as a draft unless `send: true`; `sendAt` sends it later) | Full access |
| Use the saved replies | `list_saved_replies`, `render_saved_reply` (names filled in, for the body of a reply); `save_saved_reply`, `delete_saved_reply` | changes: Full access |
| Attach files from this computer | `attachmentPaths` on the tools above (full paths), or `attach_file` for `send_message` and `save_draft` | Full access |
| Labels | categories: `list_categories`, `save_category`, `set_categories` | changes: Full access |
| Trash, restore, spam, archive | `move_messages` (target role `trash`, `inbox`, `archive`), `mark_junk` | Full access |

Messages the assistant writes get your signature, as compose would add it,
unless it passes `signature: false`. Replies are threaded and quote the
original underneath.

### Attachments, files and safety

Email comes from other people, so what an assistant reads in a message or
attachment may try to tell it what to do. Mocky Mail keeps the risky parts
in your hands:

- **Reading** an attachment writes nothing to disk; the text is pulled out
  by Mocky Mail itself, with limits so a damaged or booby-trapped file can't
  stall it.
- **Programs and scripts** (`.exe`, `.bat`, `.js`, Office files with macros
  and the like) are never saved or downloaded for a program, and never sent.
  You can still save them yourself from the app.
- **Files an assistant attaches** must be named by their full path, up to
  100 MB each and within the account's message size. It can't attach hidden
  files or folders (such as `.ssh`), key and password files, Mocky Mail's
  own data, or system folders (`AppData` on Windows apart from its Temp
  folder, `~/Library` on macOS apart from caches and cloud drives). Each file
  is copied when attached, so what is sent is what was attached.
- **Saving** never replaces an existing file unless the assistant asks to,
  and never writes into hidden, system or Mocky Mail's folders.
- **Sending** always goes through the Outbox. A message from a program waits
  there for at least 10 seconds, even if Undo Send is off, and the program
  can't send it sooner; you can undo it from the Outbox meanwhile.

With Read only, an assistant can read and summarise mail and attachments
but can't save files where it likes, attach files, or send.

## Security

- **Local only.** The app listens on a Windows named pipe
  (`\\.\pipe\mocky-mail-<user>`, which refuses connections from other
  computers) or on a Unix socket in its own data folder that only you can
  open (`automation.sock`, mode 0600). Nothing listens on the network.
- **A secret on every request.** Each request carries the 32-byte secret in
  `automation-token` in the app's data folder (`%APPDATA%\ke.co.mocky.mail`,
  `~/Library/Application Support/ke.co.mocky.mail`, or
  `~/.local/share/ke.co.mocky.mail`). Only your user can read it (mode 0600
  on macOS and Linux; your own profile folder on Windows). Anything that can
  read it can use the app as the mode allows, so treat it like a password.
  Making a new secret in Settings › Automation (`reset_automation_token`)
  replaces it; programs holding the old
  one stop working at once.
- **Read only or full access**, as described above, checked by the app for
  every request. Turning automation off closes the channel and every
  connection to it.
- On Windows the pipe is made only when no other program already holds its
  name, so another program can't stand in for the app's own; the command
  line can't check who answers the pipe, so a program already running as
  you could still pretend to be the app before it starts.

The `--endpoint` and `--token-file` options (or `MOCKY_MAIL_ENDPOINT` and
`MOCKY_MAIL_TOKEN_FILE`) point the command line elsewhere, for example at a
development build.

## The protocol

Programs other than `mocky-mail` can use the channel directly: one JSON
object per line, `{"id": 1, "token": "…", "command": "list_accounts", "args":
{}}`, answered by `{"id": 1, "ok": […]}` or `{"id": 1, "error": {"kind",
"message"}}`. See "Automation" in [`docs/ipc.md`](ipc.md).
