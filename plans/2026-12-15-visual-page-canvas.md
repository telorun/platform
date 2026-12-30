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

Editing is no better: moving a node means reordering items of a nested list, and adding one means choosing a kind in a form.

Example: a Todos page holds a heading and a `Ui.Listing` over a todo collection. Studio shows "Children: 2 items" and the listing's fields. The table's Task / Done / Due columns, the theme and the navigation never appear in the editor.

## Constraints

None.

## Surface

**Added**

- The detail panel's **Canvas** toggle and its toolbar: Design / Interact, App, Page, Time, Width, a field per variable the page reads, and the options the canvas export offers.
- **Expand** / **Collapse** on the detail panel.

**Changed**

- The detail panel's form — draws references and lists while a canvas is open.
- Studio's messages and `docs/studio.md` — "manifest cache" becomes "module cache".

**Removed**

None.

## Vocabulary

None.

## Impact

- **Performance:** In Studio, a canvas rebuilds what the shown page reaches on each edit, inside its frame.
- **Complexity:** The detail panel gains a second region and a selection that can leave the module on screen; the frame, its message checks and the drag overlay are kept working.

## Solution

**Waits on:** a telo release carrying the telo half of this plan (`plans/2026-12-15-visual-page-canvas.md` in telorun/telo), pinned in `telo/`.

### What an author gets

The author selects the Todos page and its canvas opens in the detail panel. It works in every mode, Edit only included; nothing is run and no control plane is contacted.

**What the page shows**

- The page as the app draws it: `ui-react`'s own renderer, the App's theme, tokens, header and navigation.
- The listing's derived columns, over sample rows made from the `Todo` model. Property `examples` come first, then `default`, then a deterministic generator, so the same page always shows the same rows.

### One panel, two regions

The detail panel holds the **canvas** and the **inspector**, which keeps today's Form and YAML switch. Canvas is a toggle on the panel, not a third mode beside Form and YAML, so a node's YAML is read with its page in view.

- **Layout:** side by side when the panel is wide; the canvas above the inspector when it is narrow or on a phone.
- **Expand** covers the module graph and **Collapse** restores it. The choice is remembered, and selecting never changes it. The panel keeps a separate width for when a canvas is open.
- **One frame:** a selection never reloads or re-parents the frame.
- **Every field in the form:** while the canvas is open, the form draws references and lists too, which it otherwise leaves to the module graph, because an expanded panel covers the graph. A node list is compact rows, one per node, and a row selects its node. That is also how a node hidden by its `when:` is reached.

**What selecting does**

| Selected | Canvas | Inspector |
|---|---|---|
| The page | Opens at that page | The page's form |
| A subject (the App) | Opens at the shown resource last opened, else its first | The App's form |
| A node written inline | Stays; the node is outlined, and revealed when hidden | The node's own form, with the page's name as the way back |
| A node in another resource or file of the module | Stays | That resource's form, naming its file; edits go to that file |
| A node in another editable library of the workspace | Stays; the graph does not switch | That module's form, naming the module, with "Open module" |
| A node in a published or read-only module | Stays | The `!ref` that places it, in the nearest editable declaration |
| A resource the page reaches but does not draw | Stays, nothing outlined | Its form, marked "not drawn here" |
| A resource the page does not reach | Closes | Its form |

- A click selects the innermost drawn item, and the heading offers its ancestors. Derived content, such as a listing's columns, selects the declaration it came from.
- **A resource on several pages:** when the open canvas reaches it, nothing moves. Otherwise the toggle offers a canvas without opening it, at the page last used for that resource, else the first in its own module. The toolbar switches pages, and the heading says "On 3 pages", because an edit changes them all.
- **No subject reaches the page:** the panel shows the form and names the kinds whose `canvas` draws its kind.

Studio's `Selection` gains the module, so it holds a drawn item's source location whole.

**The toolbar**

- **Design / Interact.**
- **App** — shown when several apps list the page. It defaults to one in the page's own module, else the first in workspace order, and the choice is remembered per workspace and resource.
- **Page** — shown when the selected resource is on several pages.
- **Time** — live or a fixed instant.
- **Width** — presets and free resize.
- **Variables** — a field per root variable the page's compile-time expressions read, starting at its `default:`.
- **Options the canvas export offers**, drawn by the generated form. For `ui-react`: the language, the time zone, Data (Sample, Empty, Loading, Failure), and a field per `request` member the page's and layout's per-request expressions read. For example, an `x-role` field appears when a node's `when:` reads that header, and typing `admin` shows the node. An option naming a source is offered only while that is selected, so Data can be set for one read node.

**Design mode**

- **Select:** hovering outlines a node, and clicking selects it.
- **Move:** dragging a node to another place in any node list moves it in the YAML, across files when the target list is written elsewhere.
- **Insert:** the palette offers only what fits the spot under the pointer: the element kinds the slot accepts, other modules' kinds included. A dropped kind is written inline at its slot.
- **Resize:** dragging a handle snaps to the values the field may take and names the field and value beside the pointer ("columns: 8"). It writes once, on release.
- **Edit text:** double-clicking a plain authored text edits it in place. A text with placeholders or selectors opens its form instead.

Every change is an ordinary YAML edit through Studio's existing operations: one history entry per file, judged by `telo check`. The canvas redraws from the new text.

**Interact mode**

The page works: dialogs open, forms validate, and a write is answered from the sample data or the chosen failure. Nothing leaves the frame.

### Building the page with no app

**How a stand-in is shown**

- When the shown resource itself cannot be built, the canvas lists each failed declaration with its reason.
- These are canvas notices and never enter the Problems list.

**Where a published module's code comes from.** Studio's one cache reader also reads layers, from the cache that served the module's `telo.yaml`, on web and desktop alike. It reads `moduleCaches` from the hub's discovery document, else `manifestCaches`, in a stored document too. Verified layers are kept in Cache Storage by digest and rechecked on load. Studio's own origin only verifies, unpacks and transfers them to the frame; it never imports or evaluates them.

| Case | What the author sees |
|---|---|
| A reached resource's layer is missing | That resource's stand-in, naming the cache, the layer and the version, and suggesting a newer one |
| The renderer's layer is missing | No canvas: the panel shows that sentence and keeps the form |
| The hub predates layers | The same, saying the hub is older |
| The cache fails (5xx, no answer) | "could not be read from `<cache>`: 503", with Retry |
| A digest does not match | The integrity refusal: no canvas for a renderer, a stand-in otherwise |
| The module is untracked | Today's unresolved-import diagnostic; the canvas adds nothing |

A missing layer is asked for again each time a canvas opens.

**Values that never enter the frame.** Secrets are always samples. No env file, sensitive or not, is ever read into the frame, because the frame runs third-party code.

### Mapping drawn nodes to the YAML

A node built by a template-generated resource is read-only, and selecting it opens the template instance.

### Editing

The frame describes what it drew, and Studio does all the editing.

**What Studio does**

- It draws an overlay above the frame in Design mode and removes it in Interact mode.
- It asks the engine `telo/insertChoices` for the palette and the validity of a drop: the kinds an `x-telo-ref` slot accepts from the module's imports.
- It asks the engine `telo/acceptedValues` which of a handle's stops the field may hold, draws no handle with fewer than two, and asks again for the released value before writing it.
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

**One panel**

- Clicking ten nodes in turn loads the frame once.
- With the panel expanded, a listing's `source` can be changed in the form.
- A node whose `when:` is false can be selected from the list rows.
- Editing a node written in another file changes only that file.

**Editing**

- Dragging an aside's edge writes `size: lg` as one undoable edit.
- A handle reported on a string field, or on a field holding `!cel`, is not drawn, and a reported stop of 13 on a field of 1 to 12 is never offered.
- Dragging a node into a composite's children written in another file yields two file edits that pass `telo check`.
- A node or composite kind declared in an invented test library appears in the palette and drops correctly, with no change to Studio, `ui` or `ui-react`.
- A forged edit message from the frame changes nothing.
- A node behind `when:` on a request header appears and disappears as that header's field changes.
- Switching Data to Failure draws each read node's `failure` tree, and Sample draws byte-identical rows across reloads.

**Published modules**

- With every control plane unreachable, a canvas over published modules sends requests only to the hub and its announced caches.
- No script or worker is created from layer bytes outside the frame.
- Against a hub announcing only `manifestCaches`, imports resolve and the canvas says why it is missing.

**Isolation and generality**

- From inside the frame:
  - `fetch` to any origin is refused;
  - storage throws;
  - `top.location` cannot be set;
  - on the desktop, no shell command succeeds.
- No env-file read is issued while a canvas is open, and a page reading `secrets.x` draws with a sample.
- Studio names no `Ui` or `UiReact` kind and no HTTP status.
- An export that offers no options shows no option controls.

### Documentation and release

- `apps/studio/CLAUDE.md` and `docs/studio.md` are updated.

## Decisions

- **The canvas is in the detail panel, not a view of its own.** Two surfaces would own one selection, and going from a drawn node to its field would mean leaving the page.
- **Canvas is a region, not a mode beside Form and YAML.** As a mode, reading a node's YAML would hide the page it is on.
- **Studio owns every edit; the frame reports what it drew and, for a handle, how large each value is.** The frame proposes no edit. Edit meaning comes from schemas the engine reads generically, and every write starts from a user gesture in trusted DOM.
- **An opaque, networkless frame, not a separate user-content origin.** It gives the same separation from Studio's credentials without a wildcard host and certificate for every Studio deployment.

## Complete example after the change

A renderer module declares its canvas once (`UiReact.App`, in the telo half's example). An application author writes nothing new: selecting a page opens its canvas.

With this in place, the author of a Todos app selects the `todos` page:

- The detail panel draws it with the App's theme and navigation, and the listing's Task / Done / Due columns over sample todos.
- Dragging the heading below the table reorders the page's `children`.
- Dropping a button from the palette inserts it, with its form open beside the page.
- Dragging the aside's edge sets its `size`.
- Setting the `x-role` field to `admin` shows the admin-only node.
