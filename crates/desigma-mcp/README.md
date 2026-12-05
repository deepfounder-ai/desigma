# Desigma MCP

A local MCP server for inspecting and editing design files with Desigma's document model and code generators. By default it runs an isolated, in-memory file session over stdio. When the editor's agent bridge is on, it attaches to the running editor instead and edits the document open on screen; see [Live editor control](#live-editor-control).

## Build and connect

From the repository root:

```sh
cargo build --locked -p desigma-mcp
```

The executable is `target/debug/desigma-mcp` (`desigma-mcp.exe` on Windows). Use `--release` for a release build and change `debug` to `release` in the paths below. Rust and the repository's normal build prerequisites are required only for building.

Configure an MCP client that supports local stdio servers. These are generic `mcpServers` examples; use the configuration format and location required by your client. Replace both paths with absolute paths on your machine. The workspace directory must already exist.

Windows:

```json
{
  "mcpServers": {
    "desigma": {
      "command": "C:\\path\\to\\desigma\\target\\debug\\desigma-mcp.exe",
      "args": ["--workspace", "C:\\path\\to\\designs"]
    }
  }
}
```

macOS/Linux:

```json
{
  "mcpServers": {
    "desigma": {
      "command": "/path/to/desigma/target/debug/desigma-mcp",
      "args": ["--workspace", "/path/to/designs"]
    }
  }
}
```

The client launches the process and speaks MCP over stdin/stdout. The server does not listen on a network port. No account, API key, Figma connection, or running editor is needed; a running editor is used when available. Configuration is not installed automatically.

## File workflow

1. Call `desigma_open_file` with a path inside the configured workspace, or `desigma_new_document` with a name.
2. Use `desigma_get_document` to discover page IDs, then `desigma_list_nodes` and `desigma_get_node` to inspect layers. IDs are positive integers; obtain them from tool results rather than Figma node IDs.
3. Inspect variables or generate handoff code. Make edits with the creation, update, and deletion tools; undo and redo operate on this session's edit history.
4. Call `desigma_save_file` with an unused `.desigma` filename, or pass `"overwrite": true` to replace an existing one (for example the `path` that `desigma_get_document` reports for the file you opened). Its parent directory must already exist. Open the resulting file in the desktop editor to continue there.

Example tool arguments:

```text
desigma_open_file     {"path":"input.fig"}
desigma_get_document  {}
desigma_list_nodes    {"query":"button","limit":25}
desigma_get_node      {"node_id":42}
desigma_generate_code {"node_id":42,"language":"react"}
desigma_update_node   {"node_id":42,"name":"Primary action","width":160}
desigma_save_file     {"path":"output-v2.desigma"}
```

`42` is illustrative: substitute an ID returned by the preceding queries. Relative paths resolve beneath `--workspace`. Absolute paths are accepted only within that same directory tree. Reads canonicalize paths and reject escapes; writes resolve the existing parent. `desigma_save_file` creates a new file unless `overwrite: true` is passed, in which case it replaces an existing regular `.desigma` file atomically (temporary file + rename) and still never writes through a symlink; `desigma_export_image` overwrites an existing regular `.png` but never writes through a symlink.

Edits remain in memory until saved. Restarting the server loses unsaved work. Opening another file or starting a new document resets undo history and refuses to discard pending edits unless `discard_changes: true` is explicitly supplied. Save each revision under a new filename, or overwrite the file you opened with `overwrite: true`. Requests are handled one at a time in the order they arrive, so a batch of calls written in one go runs and answers in sequence. Tool failures return an MCP error result with an explanatory message.

Imports are limited to 64 MiB per file, 100,000 layers, and 256 levels of nesting. The server validates the imported document graph before using it, rejecting malformed parent/child relationships and cycles.

## Generating code or reading the node tree

`desigma_generate_code` answers "what should this look like"; the node tree answers "what does this project already have". Use the generator when a finished layer has to be handed off (`css`, `tailwind` and `vue` for web, `compose`, `swiftui` and `flutter` for native, `svg` for icons), or when you want a diffable second opinion on geometry and typography. Read `desigma_get_node` and write the code yourself when the target is an existing component with its own API (a `Button / Primary` layer is a `PrimaryButton(size: md)`, not a styled container — the mapping lives in its name and its bindings, which the generator does not know), when the work spans more than one layer, or when layout semantics matter: generated code flattens auto layout, `layout_child` and constraints into absolute numbers. A practical split is to read the tree to decide what to build, generate code for layers that do not exist in the codebase yet, and write the parts that plug into existing components and tokens by hand.

[`docs/agent-workflows.md`](../../docs/agent-workflows.md) describes the loop one team runs this in — workspace conventions, save and revision habits, component and override rules — with a sanitised example document in `docs/examples/button-kit.desigma`.

## Tools

| Tool | Purpose |
| --- | --- |
| `desigma_list_files` | Design files in this user's library, plus `shared/` copies of files opened from outside it while the agent bridge is on. Each `path` is valid for `desigma_open_file`. |
| `desigma_open_file` | Import a native `.desigma`, `.fig`, `.pen` (Pencil), SVG, or supported JSON design into the session. For SVG, `split_artboards: true` turns each top-level `<g>` into its own page; groups usvg folds (no id, transform or opacity) may land on the fallback page. |
| `desigma_new_document` | Start an empty document with one page. |
| `desigma_create_page` | Append an empty page with an optional background colour. |
| `desigma_delete_page` | Delete one page and its subtree; the last page is refused. |
| `desigma_rename_page` | Rename a page. |
| `desigma_save_file` | Write the session to a native `.desigma` file: a new one, or an existing one with `overwrite: true`. |
| `desigma_get_document` | Read document name, pages, counts, undo/redo availability, and `session` (`"file"` or `"editor"`). |
| `desigma_list_nodes` | Search names case-insensitively or list direct children; paginate using `next_offset`. |
| `desigma_get_node` | Read a complete native node, including child IDs, paints, geometry, text, and bindings. |
| `desigma_get_variables` | Read collections and tokens; optionally resolve one node's direct bindings in its inherited modes. |
| `desigma_create_variable_collection` | Create a variable collection with named modes and a default mode. |
| `desigma_add_variable_mode` | Append a mode to a collection; existing variables inherit the default-mode value. |
| `desigma_create_variable` | Create a color, number, string, or boolean variable with per-mode literals or aliases. |
| `desigma_set_variable_value` | Set one mode's literal or alias for a variable. |
| `desigma_bind_variable` | Bind a variable to one property on up to 500 layers; the resolved value is baked into the raw property. |
| `desigma_detach_variable` | Remove a binding and bake the value it currently resolves to into the raw property. |
| `desigma_set_variable_mode` | Set or clear a collection's explicit mode on up to 500 layers. |
| `desigma_generate_code` | Return CSS, Tailwind, React, SwiftUI, Compose, Flutter, Vue, or SVG source without writing a file. |
| `desigma_create_node` | Add a frame, rectangle, ellipse, or text layer to a container. |
| `desigma_duplicate_node` | Copy a non-page layer and its subtree in place, after the source. New IDs; optional parent-space `offset` (10 by default, 0 in auto layout). Refuses page roots and layers inside an instance. |
| `desigma_import_image` | Import a workspace PNG/JPEG/WebP as a rectangle with an embedded image fill; content-hash dedupe and natural-size default. |
| `desigma_set_image_fill` | Replace one paint on a non-text layer with an embedded image fill; optional paint index and scale mode. |
| `desigma_update_node` | Change name, position, dimensions, visibility, opacity, or plain text. |
| `desigma_set_appearance` | Set fill, stroke, stroke width, uniform corner radius, or opacity on a layer. |
| `desigma_set_text_style` | Set text content, font size/weight/family, line height, letter spacing, alignment, auto-resize mode, and max lines. |
| `desigma_move_node` | Reparent a layer into another container, optionally at an index, keeping its parent-relative transform. |
| `desigma_import_svg` | Import SVG markup as a frame with real child layers; bitmap bytes become document assets. |
| `desigma_set_effects` | Replace a non-page layer's effects: drop/inner shadow, layer blur, or background blur; an empty array clears. |
| `desigma_create_style` | Create a shared fill, stroke, or text style; returns its style key. |
| `desigma_apply_style` | Apply a shared style to 1–500 layers and record the reference. |
| `desigma_detach_style` | Remove shared-style references from 1–500 layers, keeping current values. |
| `desigma_batch` | Apply 1–100 node edits as one undo step. Later operations reference node IDs from earlier ones with `$INDEX` in `node_id`, `parent_id`, or `node_ids`. |
| `desigma_set_auto_layout` | Create, update, or remove auto layout on a frame, component, or instance. |
| `desigma_set_layout_child` | Set a layer's auto-layout sizing, grow, min/max, or absolute behavior. |
| `desigma_delete_node` | Remove a non-page layer and its descendants. |
| `desigma_create_component` | Turn a frame, group, or section into a main component in place. |
| `desigma_create_instance` | Place an instance of a main component in a container at (x, y). |
| `desigma_detach_instance` | Detach an instance in place, keeping its mirrored subtree as ordinary layers. |
| `desigma_sync_instances` | Re-apply a main component's current state to all of its instances. |
| `desigma_combine_as_variants` | Create a component set from 1–100 existing main components that are not already variants of another set, optionally named. |
| `desigma_add_variant` | Add a variant by copying a component or moving a standalone component into a set; values must cover every variant property. |
| `desigma_remove_variant` | Remove an unused variant; refuses when instances point at it or it is the last variant, then prunes options/defaults. |
| `desigma_rename_variant` | Rename a variant with complete property values; updates the set options, default, and explicit instance selections. |
| `desigma_add_component_property` | Add a Boolean, Text, or Instance Swap property to a component or set. |
| `desigma_update_component_property` | Rename a property and/or change its default; the kind is immutable. |
| `desigma_delete_component_property` | Delete a property with its bindings and instance values. |
| `desigma_bind_component_property` | Bind visibility, characters, or the main component to a property; omit the property to unbind. |
| `desigma_set_instance_property` | Set or clear a Boolean, Text, Variant, or Instance Swap value on an instance. |
| `desigma_undo` / `desigma_redo` | Traverse the edit history. In the editor it is the user's own undo stack, so `desigma_undo` may undo the user's latest edit. |
| `desigma_export_image` | Render a node to a PNG at `scale` (0.25–4, default 1) and write it to `path` inside the workspace, overwriting if present; returns `{path,width,height}`. Works in both session types. |
| `desigma_add_keyframe` | Add or update a keyframe of an animatable layer property at `time_ms`, with optional easing, bezier, or spring. |
| `desigma_apply_animation_preset` | Apply a named enter, exit, cycle, or basic-motion preset to 1–100 layers. |
| `desigma_set_timeline` | Set a page's Motion duration, fps, and loop flag. |
| `desigma_export_animation` | Render one layer's animation to GIF, WebM (AV1), or a ZIP of PNG frames. |
| `desigma_get_selection` | Read the editor's current selection. Editor only; fails in a file session. |
| `desigma_select_nodes` | Select 1–500 `node_ids` on one page in the editor (switching to that page) and, with `reveal` (default `true`), scroll/zoom to them. Editor only; fails in a file session. |

`desigma_list_nodes` defaults to 100 results and accepts 1–500 per call. `parent_id` filters direct children, not all descendants. Coordinates are relative to the parent. Width and height must be non-negative, geometry must be finite and within ±1,000,000, and opacity must be between 0 and 1. Replacing text clears rich-text runs and list ranges. Page roots cannot be edited or deleted by the layer tools.

## Live editor control

When Desigma runs with its agent bridge on, `desigma-mcp` attaches to it automatically: the editor writes `bridge.json` (port and a per-launch token) into the library folder next to `settings.json` (`$DESIGMA_LIBRARY` honored if set), the server pings it before each call and forwards the call over loopback HTTP. `desigma_get_document` then reports `"session": "editor"` (a file session reports `"file"`) plus the open file's `path` and `has_undo`, which is true while the editor's undo stack is non-empty, including after the user saves. Edits go through the editor's undo stack, so ⌘Z in the editor and `desigma_undo` see the same history, and `desigma_undo` may undo the user's latest edit. Mutating calls are refused while a drag, pen or vector edit, dialog, or presentation is in progress ("Editor is busy"); an open text edit is committed first. A call that takes the editor longer than 5 s fails, but may still have been applied: read the document before retrying.

The first call picks the session mode and the server keeps it. In editor mode, if the bridge goes away later, calls fail with "Editor bridge is off" instead of falling back to a file session; turn the bridge on again or restart `desigma-mcp`. In file mode, an editor that appears later is used from the next call when the file session has no unsaved edits; with unsaved edits, calls fail with "An editor appeared" until you save them with `desigma_save_file` or restart `desigma-mcp`. `desigma_get_selection` and `desigma_select_nodes` fail in a file session with "No editor connected".

In this mode `desigma_open_file` opens the file in the editor (refused while the editor has undo history: ask the user to save first; `discard_changes` throws their edits away), `desigma_save_file` writes a copy to a new `.desigma` file without changing the editor's own path, and `desigma_new_document` starts a new document in the editor. Workspace rules still apply to every path. Set `DESIGMA_BRIDGE_FILE` to point the server at a different discovery file, or to an empty value to disable discovery entirely (used by tests). If a discovery file names a port that no longer answers, the server backs off for a short pause instead of pinging it on every tool call; rewriting the file probes immediately.

Turn the bridge on in **Preferences → Allow MCP agents to control this editor** (remembered) or with `desigma --bridge` (this launch only). A status pill top-right shows `"Agent bridge on"` or `"Agent · <last tool>"` while it runs, with an **Off** button. The bridge never starts for `--screenshot` runs, and a second editor instance refuses to start one. It listens on 127.0.0.1 only, uses a per-launch token in the URL path and the `X-Desigma-Token` header, rejects any request carrying an `Origin` header (browsers), and is removed with the pill's **Off** button or when the editor exits.

## Current limits

The server shares Desigma's importers, document types, variables, undo commands, and exporters. Code generation resolves bound variable values. Import and generated-code fidelity follow the underlying Desigma implementations; generated source is a handoff starting point.

In an isolated file session, layer edits do not run the desktop application's auto-layout reflow, text measurement or connector rerouting, so do not assume that resizing a container rearranges its children. Component edits do follow the editor's rules: a change to a layer inside an instance is recorded as an override on that layer, and a change to a main component re-syncs its instances, both in the same undo step. With the agent bridge on, edits run through the editor's transactions and are laid out like the editor's own edits (auto-layout reflow, group fit, connector rerouting, component-instance sync). Variable collections, modes, values, aliases and node bindings are editable; arbitrary paint properties are not exposed in this version. `desigma_batch` composes node edits only: pages, variables, components, SVG import and motion are not batchable. `desigma_duplicate_node` refuses layers inside an instance: a structural instance edit is not part of the override model, so duplicate the instance or edit the main component instead.

## Verification and evaluation

```sh
cargo test --locked -p desigma-mcp
```

`tests/evaluation.xml` contains ten independent, read-only retrieval questions based on the repository's fixed Figma REST fixture. For each question, start a fresh server with the repository root as `--workspace`, then preload `crates/desigma-fig/tests/fixtures/rest_file.json` using `desigma_open_file`. This preload is test setup; answering the questions requires only the read-only query/code tools. Do not create, update, delete, undo, redo, or save during evaluation. Match the response against the XML answer exactly.
