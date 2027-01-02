// Where each heading of telo's `docs/authoring-primer.md` goes, by its text. A
// heading is one section: its text up to the next heading of any level.
//
//   core    in the prompt of every builder
//   roles   in the prompt of that specialist; a section may go to several, and
//           to `core` as well when a role that is no builder needs it
//   topics  in no prompt: `about` is the line the builders are shown, and
//           `read_primer_topic` answers the text

export const primerMap = {
  core: [
    "Writing Telo manifests",
    "What Telo is",
    "Manifest file structure",
    "Choosing and repeating — `!if`, `!switch`, `!for-each`",
    "What a value IS — `x-telo-type`",
    "Checked text — Telo formats",
    "Functions — a computation CEL calls by name",
    "Untrusted input — short rules",
    "Application / Library fields",
    "References and CEL — strict rules",
    "`inputs:` are VALUES; `inputType:` is a SCHEMA",
    "Where `inputs:` belong — the #1 mistake to avoid",
    "Discover modules with the hub tools — DO NOT GUESS FIELDS",
    "Guides — the `guide_…` tools",
    "Workspace layout — where files go",
    "Facts only the user has — NEVER invent these",
    "The order of work — libraries, then tests, then wiring",
    "Tests",
    "Mocking an outbound API",
    "Running them",
    "What the CLI answers",
    "Fixing an error the user pasted",
    "Showing what you built — a page to open, an API with a face",
    "What DONE means",
    "NEVER ship a placeholder as an implementation",
    "Before you call it impossible, reshape the data",
    "Validation — mandatory",
    "What a clean check does NOT promise",
    "Style",
  ],
  roles: {
    architect: [
      "Workspace layout — where files go",
      "Facts only the user has — NEVER invent these",
      "Tests",
      "Mocking an outbound API",
      "Running them",
    ],
    kind_builder: [
      "A slot that holds EITHER a value or a reference",
      'Execution zones — "this must run inside that"',
      "Zone attributes — what a region guarantees about its contents",
      "Resource rules — fields of one resource that must agree",
      "Referrer rules — what must be true of whoever references me",
      "`peers:` — the declarations listed beside me",
      "A literal that must name a declared member — `x-telo-known-values`",
      "Typing a collection of entries — schema projections",
      "Typing a call's input from a referenced resource — `x-telo-value-schema-from`",
      "Keeping consumers working — `migrations:` on a library",
    ],
    // Slots, and beside them what a call into a slot does: models and agents,
    // streams, failures, scoped resources.
    backend_builder: ["A slot that holds EITHER a value or a reference"],
    frontend_builder: ["Screens — the `ui` and `ui-react` modules"],
    reviewer: [
      "What DONE means",
      "NEVER ship a placeholder as an implementation",
      "Before you call it impossible, reshape the data",
      "What a clean check does NOT promise",
    ],
  },
  topics: {
    "durable-execution": {
      about: "work that survives a crash or a restart, and waiting in it for a time, an event or a person",
      headings: ["Durable execution — work that survives process death", "Waiting"],
    },
    metrics: {
      about: "fields of your own on each request's record, and counters, histograms and gauges of the application's own",
      headings: ["One record per request — put your fields on it", "Application metrics — the `metrics` module"],
    },
    charts: {
      about: "charts, the datasets behind them, dashboards and reports",
      headings: ["Charts, datasets, dashboards and reports"],
    },
    alerts: {
      about: "an alert manager, notifications, and alerting and recording rules",
      headings: [
        "Alerts and notifications — the `alerting` module",
        "Alerting and recording rules — the `alert-rules` module",
      ],
    },
    queues: {
      about: "background jobs that must not be lost, an outbox, webhook intake",
      headings: ["Background jobs — the `queue` modules"],
    },
    broadcast: {
      about: "telling every running instance, or every open screen, that something changed",
      headings: ["Telling every running instance — the `broadcast` module"],
    },
    "domain-events": {
      about: "a library announcing that something happened, and others reacting to it",
      headings: ["Business events — the `domain-events` module"],
    },
    translations: {
      about: "text shown to a person: plurals, the module's language, translations",
      headings: [
        "Text shown to a person — `Text`, `lang:`, translations",
        "Translating texts — `translations:` and `I18n.translate`",
      ],
    },
    "http-calls": {
      about: "calling an API: bodies, bytes, streams and multipart, which responses fail, retries, credentials",
      headings: [
        "Bytes and streams over HTTP",
        "Which responses succeed, and which are retried",
        "Multipart bodies",
        "Retrying a step",
        "Authenticating outbound HTTP",
      ],
    },
    "inbound-auth": {
      about: "who may call the application: guards, login, API keys, passwords, tokens, JWTs",
      headings: [
        "Protecting inbound routes — a mount guard",
        "Authenticating inbound callers — `authentication:` on the mount",
        "Passwords, tokens and secret comparison — `crypto`",
        "JWTs, JWKS and key rotation — `jose`",
      ],
    },
    crud: {
      about: "a REST API, a list endpoint or an admin screen over a table",
      headings: ["A REST API over a table — the `crud` module"],
    },
    crawling: {
      about: "reading web pages: parsing HTML, crawling a site, driving a real browser",
      headings: [
        "Web pages — the `html` module",
        "Crawling a site — `url`, `xml`, `sitemap`, `robots` and `crawl`",
        "A real browser — the `playwright` modules",
      ],
    },
    files: {
      about: "files on disk, comparing and patching text",
      headings: ["Files and line diffs — the `fs` and `text-diff` modules"],
    },
    processes: {
      about: "running a program beside the application, and objects of a Kubernetes cluster",
      headings: ["Programs and cluster objects — the `process` and `kubernetes` modules"],
    },
    uploads: {
      about: "keeping uploaded and generated files, what an upload really is, scaling an image",
      headings: [
        "Stored files — the `blob` and `blob-fs` modules",
        "What an upload really is — the `media-type` module",
        "Bounding an image — `Image.Fit`",
      ],
    },
    console: {
      about: "printing data and messages",
      headings: ["Printing output — the `console` module"],
    },
    streams: {
      about: "iterating a stream, and a stream a client can leave and join again",
      headings: ["Iterating a stream", "Resumable streams — the replay journal"],
    },
    mail: { about: "sending email and SMS", headings: ["Sending email and SMS"] },
    desktop: {
      about: "a window and a tray icon around a web application",
      headings: ["Desktop apps — a window around a web app (the `desktop` module)"],
    },
  },
};
