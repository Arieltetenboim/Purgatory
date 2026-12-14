# Item Lab

Local authoring tool for canonical item content. It is not a website and it does not keep a second item registry.

## Open it

Developer Hub → **Item Lab**, on the dashboard or the Content page. The button runs `tools/item_lab/run.ps1` from the detected workspace. A second click reuses the running Item Lab. If port 8767 is held by another process, the launcher stops and reports the conflict. It does not kill that process.

Closing the Item Lab PowerShell window stops the server.

macOS / Linux (the Developer Hub runs the same command; the script finds the workspace from its own location and has no `--root`):

```bash
python3 tools/item_lab/server.py --port 8767 --open
```

Options: `--host` (default `127.0.0.1`), `--port`, `--open`, `--allow-remote` (see HTTP guard below; `--host` and `--allow-remote` are new).

## HTTP guard

The server is a localhost tool that writes repository content without authentication, so every request is checked (`tools/lab_http_guard.py`, shared by Mob Lab, Item Lab and NPC Lab):

- The `Host` header must be `127.0.0.1:<port>` or `localhost:<port>` (DNS-rebinding guard); anything else gets 403.
- A `POST` (or other state-changing method) must send `Content-Type: application/json` (415 otherwise). If it carries an `Origin` header, that must be this server's own origin (`http://127.0.0.1:<port>` or `http://localhost:<port>`); a cross-origin request gets 403.
- A JSON request body must have a `Content-Length` between 1 byte and 4 MiB.
- `--host` defaults to `127.0.0.1`. A non-loopback `--host` is refused at startup unless `--allow-remote` is also passed. `--allow-remote` turns off the Host/Origin checks; the JSON content-type and body-size rules still apply. Do not use it on a network you do not trust.

## Requirements

Python 3 on `PATH` (`py -3` or `python`). No database credentials and no migrations.

## Content

| File | Role |
| --- | --- |
| `content/shared/items/*.json` | Gameplay definition |
| `content/shared/item_presentation/*.json` | Icon, display name, description |
| `content/shared/equipment/*.json` | Slot for an equipment item, same Content ID and label |
| `content/authoring/item_notes/*.json` | Notes and search tags, not gameplay |
| `Graphic/items/<visual key>.png` | Optional 32×32 RGBA icon |
| `crates/common/src/content_catalog.rs` | Permanent numeric ID |
| `content/CONTENT_ID_CATALOG.md` | Ledger, including retired rows that are never reused |

Editable fields: display name, description, category (only while creating), stack limit (increases only), drop-confirmation flag, icon key, notes, and tags. The technical label stays read-only after creation. A new item must use an `item.*` label. Saving an existing item also accepts an `equipment.*` label, which is the identity already used by equipment definitions. Category, stack-limit reduction, and equipment-slot changes after creation are rejected.

A new ID is compiled into the catalog. Rebuild the client and server before the game can load it. A JSON-only edit needs a restart of processes that already loaded content.

Catalog writes share `content/.authoring-catalog.lock` with Mob Lab.
