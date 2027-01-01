# Best practices for Keel plugins

## State and messages

- One `enum Msg` with a variant per thing that happens. It never leaves the
  plugin, so it can carry whatever `update` needs.
- After every message the SDK calls `content`, `view` of every page shown and
  `dialog`, and sends what changed. Keep them cheap: compute in `update`, only
  read in these.
- `view` takes `&self`. Whatever must be drawn is in the state.
- Keep the domain logic in its own modules, free of SDK types, and test it there.

## Background work

- `cx.proxy()` gives a `Proxy` a thread can send messages with.
- A result may arrive after what it belongs to changed or was removed. Send an
  id or a generation number along and drop stale results.
- Do not start the same work twice; disable its button while it runs.
- Do not send a message per line of output. Collect for a short while and send
  one; each message redraws.
- Long work goes in Keel's task list: `cx.task(Task::new(id, title))`, the same
  id again with `detail` or `progress` (0 to 1), then `cx.task_done(id)`. Call it
  as often as you like; the SDK passes the newest on every 110 ms. At most 10 are
  open. With `.cancellable()` the list has a button that calls
  `Plugin::cancel_task`; say `task_done` once the work has stopped.
- `cx.busy(count, paths, message)`: `count` of things that must be stopped in
  order, the folders they belong to (Keel warns before a pull or switch under
  them), and what runs, in the user's language. Send `busy(0, ..)` when done.
  While busy, `closed` has 30 seconds. Otherwise the plugin is killed at once
  and `closed` may not run: whatever it must finish needs `busy`.

## Saved data

- `cx.save(json)` replaces everything saved; `load` gets it once, `Null` the
  first time. Keel writes at most once a second.
- Read it tolerantly: skip what you cannot read, default what is missing. Users
  keep the data when they update, and can go back to an older tag.
- The data belongs to the entry in Keel. A program added by file is recognised
  by its file name, one installed from git by address and package name: changing
  these loses it.

## Pages, entries, commands, settings

- `sections`, `pages`, `overview`, `settings` and `commands` say what the plugin
  has and are asked once, before anything is loaded. What fills them comes from
  `content`: entries of each section, `marks` of fixed pages, the values of the
  settings and commands that depend on what there is.
- Ids of pages and entries are saved with the user's tabs: never rename one.
- For many similar pages use the `Entry`s of a `Section`, with `detail` and
  `tone`, rather than a list inside one page. An entry is drawn like a page, by
  `view(id)`; its id must differ from every page id.
- A shortcut needs `secondary`, `cmd` or `ctrl`; one that Keel or a text field
  uses is refused and reported to the user.
- `settings()` returns `Field::text`, `number` or `flag`; keep a change in
  `setting`, `save` it and return it from `content`. There is no settings dialog
  of your own.

## Looking like Keel

- A page: an `action_bar` in a `panel()`, the content in a second
  `panel().flex_1().min_h_0()`, the root a `v_flex().size_full()`. On an
  overview side use `panel().flat(true)`, so that panels do not nest.
- The page scrolls and gives no height of its own. A root with `size_full()`
  fills it; without, the page is as tall as its content. Put long `text` on such
  a page: in a panel of fixed height it runs past the border.
- A `table` needs a height, or a parent that has one. `list`, `tree` and
  `editor` start low: give them `.h(..)`, or a sized parent.
- `h_flex` centres its children vertically; use `items_start()` for columns of
  different heights.
- Prefer the elements' variants (`primary`, `danger`) to colors of your own:
  `rgb` values do not follow the switch between light and dark.
- There is no canvas and no code at draw time. A code editor or a commit graph
  of your own is not possible.

## Inputs and dialogs

- Keel holds what is typed. `.value(..)` is only what a field starts with; to
  change or clear it afterwards call `cx.set_value(page, id, value)`,
  with `DIALOG` as the page for a field of a dialog.
- `dialog()` returns `Some` while the dialog is to be open; its id tells one
  dialog from another. On OK, validate in `update`: put the error into the state
  and keep returning the dialog, or drop the state to close it. Keel shows a
  spinner until the SDK has answered; for longer work return the dialog with
  `.busy(true)`.
- On cancel the dialog is closed already; just drop the state.
- `.masked()` for passwords, and never log or `save` them. To keep one use
  `cx.secret_set(key, value, Msg::..)`: it goes into the system's keychain,
  apart from other plugins, and `secret_get` reads it back, `secret_get_many`
  several with one request. Each calls your
  message once with the result. A key is up to 128 letters, digits, `-`, `_` or
  `.`, a value up to 2560 bytes of UTF-16, a plugin keeps up to 100.

## Refusals

- Keel says what it did not do: implement `rejected(what, reason, cx)` while
  developing and show or log it. Without it the reason only goes to the error
  output, which Keel shows only when the plugin exits.

## Sidebar

- The sidebar draws 25 pages of a plugin: fixed pages first, then entries. Keep
  the list short; show everything on a page or overview side of the plugin and
  open the others from it with `cx.open_page`.
- Keel shows the first 1,000 characters of a title, detail or toast. Put long
  output on a page, not into a task's detail.

## Folders

- `cx.pick_folder(id)` lets the user choose one or more folders; `folder` is
  called once for each. Nothing is called when they cancel, so do not show a
  waiting state.
- Reading a folder can be slow: do it on a thread.

## Language

- `Plugin::language` gets Keel's language, such as `de`, before anything else is
  asked and again when the user changes it. Keep it in the state; `view` and the
  others have no context. Everything is then said again, translated.
- Offer at least English and German, as Keel does.

## What Keel limits

| What | Limit |
|---|---|
| One message | 8 MiB |
| Entries of a list or tree | 10,000 |
| Lines of a log that are drawn | the last 1,000; all are sent again on each change |
| `notify` | 5 toasts in 10 seconds, so not for progress |
| Tasks | 10 open, one progress update per 100 ms |
| `open_url` | `http` and `https` only, once a second |
| `open_page` | pages of your own |
| `open_repo` | repositories listed in Keel |
| `copy` | 8 MiB |

What Keel does not do it says with `rejected`; the SDK writes it to stderr.

## When it does not work

- Keel shows the last 20 lines of stderr when a plugin ends. A panic ends it;
  return errors and show them on the page instead.
- "Unreadable": something else wrote to stdout.
- The plugin's working directory is the folder of the program, not a repository.
  Use absolute paths.

## Testing

`run_on(plugin, reader, writer)` runs the plugin over any pipes, so a test can be
Keel: write `hello`, `ready`, `show` and `event` lines, and read until the
message you expect. Use `std::io::pipe`, wait for messages and never sleep.
A `list` or `tree` sends one key on select, a `table` the keys that are ticked.

```json
{"type":"hello","protocol":"0.2","language":"en"}
{"type":"ready","data":null}
{"type":"show","page":"items"}
{"type":"event","surface":"items","node":"add","name":"on_click","value":null}
{"type":"event","surface":"items","node":"files","name":"on_select","value":"an-entry-key"}
{"type":"event","surface":"items","node":"list","name":"on_select","value":["a-row-key"]}
{"type":"folder","id":"root","path":"/some/folder"}
```

Close the writer to end the plugin; `run_on` then returns.

## Versions

Below 1.0 the protocol's minor version must be that of the user's Keel: rebuild
for a new one. From 1.0 on only optional things are added within a major version,
so a plugin keeps working, and unknown components show as placeholders.
