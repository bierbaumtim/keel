# Plugin protocol 0.2: hardening, correct messages, tasks and secrets

## Intent

A plugin that is broken, careless or flooding must not crash, hang or exhaust
Keel. The messages between them say what they mean, so that neither side has to
guess. Plugins can show work in progress and keep secrets.

## Goals

- Every weakness listed here has a test that fails before its fix.
- Nothing a plugin sends is silently cut or dropped where that changes what the
  user sees; Keel either handles it or says why not.
- Protocol 0.2 is a clean break. Plugins built for 0.1 are refused with
  "rebuild it for protocol 0.2".

## Non-goals

- Sandboxing. A later topic.
- Protecting secrets from other programs of the same user. On Windows any such
  program can list the stored credentials; the separation is between plugins
  going through Keel.

## Approaches

| Question | Chosen | Not chosen |
|---|---|---|
| Hardening | Limits where the plugin is read and where trees are changed | Fixing each case on its own: every new message type needs its own care again |
| Framing | Keep one JSON message per line | A length header: validity still needs a full parse, and it breaks the format for no gain |
| Registration | `register` declares the skeleton once, `update` carries the content | Throttling repeated `register`; splitting it into two messages with the same lists |
| Many patches | Apply a message's patches in one pass over the tree | A cap on patches (odd, hard to trace UI); a kept index (more to get out of step) |

## Order

Four phases, each with its own plan, each leaving Keel working. The protocol and
SDK are released as 0.2 after phase 4, so plugins are broken once.

1. Hardening
2. Messages: registration and the seven fixes
3. Progress tasks
4. Secrets

## Phase 1: Hardening

| Weakness | Fix |
|---|---|
| Patches can nest a tree without end (stack overflow) | At most 60 levels, checked while a view or patch is taken. A view above about 62 cannot be parsed at all, so the limit sits below that |
| Very large trees | At most 10,000 nodes (measured: patching all of 20,000 took 20 ms) |
| Each patch searches the whole tree | Group by id, apply in one pass: cost is tree plus patches. No cap on patches |
| A flood keeps the reading task from yielding | Handle messages for at most 8 ms, then yield (my call) |
| 64 queued lines of 8 MiB each | Bound the queue by bytes too, 32 MiB (my call); the plugin waits |
| A line over 8 MiB is read as several messages | Discard up to the next newline, count it as one unreadable line |
| Endless unreadable lines | Show it once; stop the plugin after 1,000 in a row (my call) |
| Folder pickers and page openings without limit | One picker at a time; `open_page` and `open_repo` at most once a second (my call) |

A tree over a limit is not cut: the surface shows an error naming the limit.

**Performance:** patching every node of a full tree takes under 16 ms in a
release build (measured: 9 to 11 ms), a tenth of it under 8 ms. A test that is
run by hand checks the first.

**The depth limit is unproven.** A test draws 60 levels on macOS and Windows,
whose main thread has a smaller stack. If it overflows, lower the limit or give
the UI thread more stack.

**No message that changes what is shown is ever dropped** to limit a rate. Views
and patches build on each other; the only brake is that the plugin waits.

**Tests** must run on Windows too. Today's fake plugins are shell scripts and
unix only. Cases for Keel's handling feed it messages directly; cases for the
pipe (long lines, invalid UTF-8, floods, never reading, exiting mid-line) use a
small hostile program built for the tests.

## Phase 2: Messages

### Registration

| Part | `register`, once | `update`, on change |
|---|---|---|
| Plugin | name, plugin version, protocol version | |
| Section | id, title, icon, collapsible | collapsed, entries (id, title, tone, detail, button) |
| Fixed pages | id, title | tone, detail |
| Overview entries | id, title | detail |
| Settings | id, label, kind, description, placeholder, limits | value |
| Commands | those that always exist, with shortcuts | those that depend on content |

- A later `register` is ignored. Messages before the first one are ignored.
- Every field of `update` is optional. One that is there replaces that whole list
  or value. Keel keeps the newest and applies it at most every 100 ms.
- An id that was never declared is rejected. Entries of sections are pages; their
  ids are distinct from each other and from fixed pages and overview entries.
- `tone` becomes an enum.

### The seven fixes

| # | Problem | Messages | SDK |
|---|---|---|---|
| 1 | A field cannot reliably be cleared | `value` is the starting value only; new `set_value {node, value}` replaces what Keel holds | `cx.set_value(id, value)`. Keel's echo queue goes away |
| 2 | A dialog that follows a cancelled one never shows | Dialogs have an id, in their view and events | `Dialog::new` takes an id; dismissal is per id |
| 3 | Any message stops the OK spinner | New `dialog_answered {id}`; `close_dialog {id}` answers too | Sent after `update` has handled OK. `Dialog::busy(true)` keeps the spinner for work done in the background |
| 4 | A click can hit another item | Views and patches carry a version; events send it back | Keeps the handlers of the last 8 versions, drops older events |
| 5 | Closed pages are still drawn | New `hide {page}` when a tab is closed; Keel drops the surface | Stops drawing it |
| 6 | Plugins keep the old language | New `language {language}`; Keel then accepts one new `register`, as its titles are translated | Tells the plugin through a `language` hook before it registers, at start too, then redraws |
| 7 | Refusals are silent | New `rejected {what, reason}` | Writes it to stderr |

Fix 1 covers what Keel holds itself: inputs, number fields, text areas, editors,
sliders, color and date fields, selects, comboboxes, lists and ticked rows.
`set_value` is sent after the views and patches of the same step, so the element
it names exists. A surface that is not shown needs none: its next view starts
with `value`.

When a patch does not fit, Keel sends `show` again and gets the whole tree, at
most once a second. No restart is needed.

## Phase 3: Progress tasks

- `task {id, title, detail?, progress?, cancellable}` starts or updates a task,
  `task_done {id}` ends it, `cancel_task {id}` asks the plugin to stop it.
- Keel takes one progress update per plugin every 100 ms and drops the others.
  Start and `task_done` are never dropped.
- The SDK keeps the newest state of each task and sends them in turn at that
  rate, so no task is starved and the last value arrives.
- At most 10 open tasks per plugin; more are rejected. A plugin's tasks go when
  it exits.
- Keel shows an indicator in the bar that opens the list, with plugin name,
  title, detail, progress bar and cancel. Keel's own operations are not listed.

## Phase 4: Secrets

- On first use Keel makes a UUID v4 for the plugin and stores it in the system
  keychain under the plugin's entry. Every secret is stored under UUID and key.
  A plugin never sees or sends the UUID.
- `secret {request, op: get|set|delete, key, value?}` is answered by
  `secret_result {request, value?, error?}`. The SDK turns this into
  `cx.secret_get(key, |result| Msg)` and likewise for set and delete.
- The keychain cannot reliably list by prefix, so Keel keeps each plugin's key
  names in its config and deletes from that list.
- Removing a plugin deletes its secrets and its UUID. If that fails, the plugin
  stays listed and Keel says why.
- An update from the same git URL and package name keeps the UUID. A replacement
  only matched by file name, because the old program is gone, gets a new one and
  the old secrets are deleted.
- A value is at most 2,560 bytes as the system stores it (about 1,280 characters
  on Windows). Longer ones are answered with an error.
- Values never appear in logs, errors or `Debug` output. Keychain calls run off
  the UI thread.
- `CLAUDE.md` and `docs/PLUGINS.md` section 7 change: Keel keeps credentials for
  plugins in the system keychain, and nowhere else.

## Also changes

- `compatible` compares major and minor while the major version is 0.
- The demo, the starter, the `writing-keel-plugins` skill, `docs/PLUGINS.md` and
  the .NET plugin move to the new messages. Plugin data is kept.
- The stored messages of earlier versions in the protocol tests are removed; new
  ones are added when 0.2 is released.

## Left to the builder

- The keychain crate, checked with `cargo info`.
- Exact Rust types of the messages and the look of the task list, built like
  Keel's other pages and popups.
