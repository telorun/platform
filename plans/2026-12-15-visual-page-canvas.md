---
status: draft
priority: medium
depends-on: []
packages: [apps/studio]
refinement: not-started
---

# Visual page canvas

## Problem

Studio cannot show a `ui` page, let alone edit one visually. A `Ui.Page` is a box on the module canvas and a form whose Children list nests one form per node. Most of what the page shows is not written on it:

- **Derived content.** A listing's columns are derived from its collection's model by `ui`'s controllers, and a form's controls come from its field kinds, some from other modules.
- **The look.** The theme, header, navigation and presentation defaults belong to the `UiReact.App` that lists the page.

Today the author sees none of this until they run the app and open it in a browser tab. In Edit only mode they cannot see it at all.

Editing is no better: moving a node means reordering items of a nested list, and adding one means choosing a union branch in a form.

Example: a Todos page holds a heading and a `Ui.Listing` over a todo collection. Studio shows "Children: 2 items" and the listing's fields. The table's Task / Done / Due columns, the theme and the navigation never appear in the editor.

## Constraints

None.

## Surface

**Added**

- Studio's **Canvas** view and its toolbar: Design / Interact, App, Data (Sample, Empty, Loading, Failure), Time, Width, a field per variable the page reads, and the options the canvas export offers.

**Changed**

None.

**Removed**

None.

## Vocabulary

None.

## Impact

- **Performance:** In Studio, a canvas rebuilds what the shown page reaches on each edit, inside its frame.
- **Complexity:** None.

## Solution

**Waits on:** a telo release carrying the telo half of this plan (`plans/2026-12-15-visual-page-canvas.md` in telorun/telo), pinned in `telo/`.

### What an author gets

The author selects the Todos page and opens the **Canvas** tab. It works in every mode, Edit only included; nothing is run and no control plane is contacted.

**What the page shows**

- The page as the app draws it: `ui-react`'s own renderer, the App's theme, tokens, header and navigation.
- The listing's derived columns, over sample rows made from the `Todo` model. Property `examples` come first, then `default`, then a deterministic generator, so the same page always shows the same rows.

**The toolbar**

- **Design / Interact.**
- **App** — shown when several apps list the page. It defaults to one in the page's own module, else the first in workspace order, and the choice is remembered per workspace and resource.
- **Data** — Sample, Empty, Loading, or Failure (401, 404, 412, 500, no answer). It applies to the whole canvas and can be overridden for a selected read node.
- **Time** — live or a fixed instant.
- **Width** — presets and free resize.
- **Variables** — a field per root variable the page's compile-time expressions read, starting at its `default:`.
- **Options the canvas export offers** — for `ui-react`: the language, from the App's translation catalogs; the time zone; and a field per `request` member the page's and layout's per-request expressions read. For example, an `x-role` field appears when a node's `when:` reads that header, and typing `admin` shows the node.

**Design mode**

- **Select:** hovering outlines a node, and clicking selects it in the detail panel, as a selection on the module canvas does.
- **Move:** dragging a node to another place in any node list moves it in the YAML, across files when the target list is written elsewhere.
- **Insert:** the palette offers only what fits the spot under the pointer: the node branches the schema allows there and the composite kinds a reference slot accepts, other modules' kinds included. A dropped composite is written inline at its slot.
- **Edit text:** double-clicking a plain authored text edits it in place. A text with placeholders or selectors opens its form instead.
- **Resources off the canvas:** selecting a resource the page reaches, such as a listing, opens the canvas at a page that places it, with its drawn items selected.

Every change is an ordinary YAML edit through Studio's existing operations: one history entry per file, judged by `telo check`. The canvas redraws from the new text.

**Interact mode**

The page works: dialogs open, forms validate, and a write is answered from the sample data or the chosen failure. Nothing leaves the frame.

### Finding a canvas

Studio offers the Canvas view for:

- a subject, opened at its first shown resource;
- a shown resource;
- a resource a shown resource reaches.

When no subject reaches a selected page, the view names the kinds whose `canvas.shows` accepts its kind.

### Building the page with no app

**How a stand-in is shown**

- When the shown resource itself cannot be built, the view lists each failed declaration with its reason.
- These are canvas notices and never enter the Problems list.

**Values that never enter the frame.** Secrets are always samples. No env file, sensitive or not, is ever read into the frame, because the frame runs third-party code.

### Mapping drawn nodes to the YAML

A node built by a template-generated resource is read-only, and selecting it opens the template instance.

### Editing

The frame describes what it drew, and Studio does all the editing.

**What Studio does**

- It draws an overlay above the frame in Design mode and removes it in Interact mode.
- It asks the engine `telo/insertChoices` for the palette and the validity of a drop: the union branches the analyzer's branch selection allows at that pointer, and the kinds an `x-telo-ref` slot accepts from the module's imports.
- It applies every drop as a move, relocate or insert by pointer.
- It draws its own text editor over an editable text and commits an ordinary field update.

The frame never proposes an edit; a message posing as one changes nothing.

### Isolation

- **The frame:** `sandbox="allow-scripts"` only, an opaque origin, delivered as `srcdoc` with its own content-security policy:
  - `connect-src 'none'`, `form-action 'none'`, `base-uri 'none'`;
  - scripts, styles, fonts and images from `blob:` and `data:` only.
- **Its bytes:** everything arrives over one transferred message port and becomes `blob:` URLs inside the frame. That covers the canvas host, `@telorun/sdk` and `@telorun/cel` (one copy each), controller entries, browser entries and module files.
- **Message checks:** Studio checks that every message comes from that frame's window and validates it against `@telorun/canvas-protocol`.
- **What the frame cannot do:** it reaches no server, no storage of Studio's, no cookie, no top navigation, and on the desktop no shell command.

### Packages and contracts

- The canvas host is fetched, verified and cached by Studio like the language engine, for the version the module is edited against.

### Verify

**Building without an app**

- A page over a CRUD collection draws with real derived columns in Edit only, with no control plane, and the collection's database connection is never created.

**Editing**

- Dragging a node into a composite's children written in another file yields two file edits that pass `telo check`.
- A node or composite kind declared in an invented test library appears in the palette and drops correctly, with no change to Studio, `ui` or `ui-react`.
- A forged edit message from the frame changes nothing.
- A node behind `when:` on a request header appears and disappears as that header's field changes.
- Switching Data to Failure draws each read node's `failure` tree, and Sample draws byte-identical rows across reloads.

**Isolation and generality**

- From inside the frame:
  - `fetch` to any origin is refused;
  - storage throws;
  - `top.location` cannot be set;
  - on the desktop, no shell command succeeds.
- No env-file read is issued while a canvas is open, and a page reading `secrets.x` draws with a sample.
- Studio names no `Ui` or `UiReact` kind.

### Documentation and release

- `apps/studio/CLAUDE.md` is updated.

## Decisions

- **Studio owns every edit; the frame only reports geometry.** Edit meaning comes from schemas the engine reads generically, and every write starts from a user gesture in trusted DOM.
- **An opaque, networkless frame, not a separate user-content origin.** It gives the same separation from Studio's credentials without a wildcard host and certificate for every Studio deployment.

## Complete example after the change

A renderer module declares its canvas once (`UiReact.App`, in the telo half's example). An application author writes nothing new: selecting a page opens its canvas.

With this in place, the author of a Todos app selects the `todos` page:

- The Canvas tab draws it with the App's theme and navigation, and the listing's Task / Done / Due columns over sample todos.
- Dragging the heading below the table reorders the page's `children`.
- Dropping a `button` from the palette inserts it with its form open.
- Setting the `x-role` field to `admin` shows the admin-only node.
