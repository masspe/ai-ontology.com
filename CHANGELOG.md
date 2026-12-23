# Changelog

All notable changes to this project are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Changed
- Importer › Documents: the reading of a document runs as a job (`POST /ingest/analyze?job=true`, kind `analyze`): the page shows the pieces of the document read so far over their number, what was found so far (« 12 fiches, 4 liens »), a time estimate from the second piece on (« environ 40 s restantes »), and « Arrêter »; a reload comes back to the running reading. The proposal is the job's result. `POST /ingest/analyze` without the flag answers as before. `extract_proposal_with` reports after each model call and reads a cancel flag.
- Importer › Documents › Ajouter: only the sheets the apply wrote reach the search index (`index_concept`), no longer a rebuild of the whole base — the step takes about a second on 31 000 sheets instead of the rebuild's time. A new sheet gets its vector at once, one request per sheet.
- Importer › Documents: on a closed type (a declared property list), a property the model made up is left out by name and the sheet is created; the report says « créé #id · propriété ignorée : status » (`ApplyOutcome.dropped`). Before, the whole sheet was refused.
- A question typed on the home page (« Demander »), in the top bar, or opened from the graph or from « Dernières questions » is asked on arrival at Questions, not pasted into the box for a second click (`StreamingAnswer` `autoAsk`).
- Embeddings are computed when asked, never at a start: Réglages › Vecteurs de recherche shows which embedder the index runs on and how many sheets have a vector, « Tester les embeddings » sends one text to the form's provider and model and shows the vectors' dimension, « Calculer les vecteurs » rebuilds the vectors with the saved provider as a job (progress bar over the sheets, stop button, one at a time; the words keep finding every sheet meanwhile) — run it again after an import, only the new or changed sheets are sent. A start reads the cache's header and serves it without a request; a sheet the cache does not know scores by its words until the next job. `GET`/`POST /index/vectors`, `POST /settings/embeddings/test`; `HybridIndex::set_embedder` and `reindex_vectors`; `CachedEmbedder::header` and `set_batches_online`; `RemoteEmbedder::lazy`. The hint « pris en compte au prochain démarrage » is gone.
- Importer › Documents no longer asks for a provider and a model: the document is read with the ones set in Réglages, the single place to choose them. The language hint stays.
- Réglages › Vecteurs de recherche: the embedding model is a list of the models the provider serves (OpenAI: text-embedding-3-small, text-embedding-3-large; Infomaniak: mini_lm_l12_v2, bge_multilingual_gemma2), the cheapest first and preselected when a provider is chosen; a model set by hand through the API stays selectable.

### Security
- serde_json 1.0.149 → 1.0.157 (RUSTSEC-2026-0649, -0650, -0659: crafted JSON could skip validation, overflow the stack or produce an invalid error message); yanked pin-project-lite and spin replaced.

### Fixed
- Graphe: the page froze on a selection and on every mouse move over a large graph (250 sheets, 670 links). The server answered in 40 ms to 2 s; the browser was the cost: each hover and click rebuilt every node and link object, the selected node's links ran a dash animation repainted each frame, and every element carried a transition and a shadow. Now the layout is computed once per load, a selection changes a CSS class on the few objects concerned (`gv-selected`, `gv-dim`, `gv-focus`) and leaves the others' identity alone, hover changes nothing, at most 300 links and 100 link labels are drawn, and a sheet with more than 20 links shows its first 20 with « +n » on its name until it is selected (`EDGE_DRAW_MAX`, `EDGE_LABEL_MAX`, `HUB_LINKS`).
- `npm run dev`: « Calculer les vecteurs » answered 404 — the development proxy did not forward `/index/vectors` to the server (`^/index/` added; `/index.html` stays the page).
- Embeddings: a model with a small window (Infomaniak's free `mini_lm_l12_v2`: 128 tokens) refused every sheet text with 413 and the whole index stayed without vectors; each text is now cut to the model's window before it is sent (300 characters for a MiniLM model, 20 000 otherwise) — a sheet's text starts with its name and description. Réglages says so under that model.
- Importer › Documents: a sheet the assistant created on a closed type (one with a declared property list, as every type of the software model is) was refused with « property `source_file` is not allowed » and never reached the data, whatever the review said; the document and language stamps are reserved like `origin`. A property the model made up on such a type still fails that sheet, by name.
- Importer › Code d'un logiciel: the progress counted the index rebuild outside its total (« étape 6 / 5 ») and the finished job kept the last log line as its state; the rebuild is now the last step, a finished import says « Terminé » with the totals over its steps, the steps are named (Références croisées, Schéma <base>, Sources, Aide), and an import where no help page found its sheet says so. The document key starts filled with the usual pattern, and a page the key does not match is keyed by its file name, as without a key.

### Added
- Any model, through MCP: `POST /mcp` (Model Context Protocol over HTTP, JSON-RPC 2.0) with three read-only tools, `search`, `sheet` and `ask`, over the same graph, clearances and on-premises rule as the web; an API key is the caller; a read-only key may use it; searches and questions are audited. `claude mcp add --transport http ontology https://<host>/mcp --header "Authorization: Bearer ok_…"`.
- The right-place gauge: Sources › a mapping › « Mesurer le bon endroit » (`POST /quality/places`, a job; `GET /quality`) asks every dated sheet of the type that names things with only the older sheets as candidates (`before` on `/retrieve`) and passes it when a top result names one of the same things; « n sur m au bon endroit » on the home page, the undated and the unlinked apart, the misses by name. Thumbs under each answer (👍 👎, kept as feedback of kind `answer` with the question and the cited sheets) and their tally on the home page. The model is told that a dated sheet is a trace: what happened, where, how it was solved, by whom, when, how long.
- Sources: a mapping takes **columns read for the links only** (`scan_columns`: a ticket's content and solution are scanned at sync time for the sheets they name, with the sheet's own words, then dropped — the sheet stays thin, the prose stays in the source) and a **detail query** (`detail_sql`, a `SELECT` with `{name}` and `{column}` bound from the sheet): when a question is asked, the first three seeds whose mapping has one bring their rows into the prompt live, as data (« detail of Ticket 8841 »), on `/ask` and `/ask/stream`; nothing is stored, a failed detail only costs the rows. `Mapping.scan_columns`, `RowSource.texts`, `MentionSource::for_texts`, `sources::details`, `bind_detail`.
- Sources: a mapping takes a **date column**; the sheet gets `date` as `YYYY-MM-DD` (from an ISO text or a day-first `12.03.2019`, otherwise as written). Retrieval reads it: among answers whose scores are within 10 % of the best, the most recent comes first, and the sheets linked to the question's client before them when the question names one (`client` on `/retrieve` and `/ask`, the name of the client's sheet). Never over relevance: a stronger match stays above.
- Sources: a sync links the sheets it wrote to the sheets their text names (`mentions_<type>_<type>` links written at the end of the run, deterministically: screen codes, program files, tables and fields by their last part, any other sheet by name; ambiguous names link nothing). Each link carries `count` and a weight that drops with how many sheets of the type name the same target, so a hub (a table every ticket names) weighs less in the walk than the one screen a ticket names. The report and the Sources page say « n mentions reliées ». `MentionSource::for_sheets`; `link-mentions` weighs the same way.
- The two layers (plan K.3): every sheet and link records its `origin` (`code`, `schema`, `source`, `document`, `sync`, `person`, `model`); what the model proposes is stored as a guess with a `confidence`, never merged into a fact, and a fact arriving later replaces the guess. The sheet page shows the layer and marks guessed links, the answer says what it rests on (« D'après : le code · une déduction de l'IA (confiance 0.4) »), and Réglages › « Utiliser les déductions de l'IA » (default on; `PATCH /settings {"ai":{"use_inferences":false}}`) keeps every guess out of retrieval when off.
  On the ingest review, « fusionner » onto a sheet the model did not write fills its missing properties and keeps its description; onto the model's own sheet it replaces them, re-marked.
- Explorer › Types du modèle: its own page for the sheet, link, rule and action types (rule and action types were not editable from the web before); the card leaves Importer › Modèle de données, which keeps the generator. The reason a type cannot be deleted shows on hover of the greyed button.
- Importer › Code d'un logiciel: a « … » beside every path opens a picker that walks the server's import roots (`GET /imports/browse`, administrators, under `--import-root` only, listings capped at 2 000 entries).

- A sheet's other names (`aliases`, a list property): the schema dump
  fills a table's label and a field's label and column label, the
  sources fill a screen's title without its code. The name search
  (`?q=`, the Fiches filter) matches them like the name, on the trigram
  index and on the short-needle scan, and they stay resident with the
  name so no payload is read; the lexical and vector index read the
  texts of a list property (aliases, tabs, menu entries) as they read a
  text; the sheet page shows them as chips. Declared on Table, Field
  and Screen.
- Importer › Code d'un logiciel: the compiler's cross-references, the
  schema dumps (one per database), the sources and the help imported
  from the server's disk as one job, in that order, followed with a thin
  bar and reported by step; the search index is rebuilt at the end. The
  paths must lie under a folder the server was started with
  (`--import-root`, repeatable): nothing is uploaded, and the server
  reads no other file for a request. Administrators only; one import at
  a time. The CLI's `ingest` shares the readers' options
  (`IngestOptions::software`).

### Fixed

- The toast API was a new object on every render, so an effect that
  depended on it re-ran each time a toast was shown. With react-router 7
  (navigation as a transition) that became an endless loop on the OAuth
  callback page's error path. The API is memoised.

### Changed

- react-router-dom 7.18.7 and vitest 5.1.2 (advisories GHSA-wrjc-x8rr-h8h6
  and others).

- A mapping's preview widened the page with the table's columns, and
  showed 10 of the 50 rows read: the detail pane's column is pinned to
  its width, and all the rows scroll inside their box.
- The mapping and query rows' five actions forced the table past its
  card. A row now shows its two most used actions as buttons (preview
  and sync; try and edit) and the rest behind a "⋯" menu; the preview
  and try cards close with a red cross. The menu also opens the explorer
  on the mapping's type (« Voir les fiches ») and pauses a scheduled
  mapping (« Mettre en pause »: schedule set to manual). The two buttons
  carry an icon; sync is in the accent colour. A sync shows its progress
  under its own row: a thin bar with the share of rows read (scaled on the
  last sync's count until the job knows its total) and « n lignes lues… »
  in the status cell; the row's last status carries a mark (✓ ○ ■ ✕).

- A sync failed with `duplicate concept name` on two rows whose names
  differed only by case (`No de ligne` and `No de Ligne`): the sync told
  shared names apart byte for byte while the graph compares them
  lowercased. Both are compared lowercased now, and each gets its key.

- A sync read the whole table in one statement, capped at 200 000 rows
  and bound by the source's timeout (`no answer within 60 s` on a large
  table). It now reads **keyset pages** of 10 000 rows on the key's
  index (the watermark column first when there is one): a table of any
  size, the timeout per page, memory flat. A key read twice in a sync
  is one sheet (the last row's values win), counted as a duplicate
  instead of failing the sync.
- ODBC text arrived as single bytes read as UTF-8: `Isérables` showed as
  `Is�rables`. The driver is asked for UTF-16, which it converts from
  the database's own code page.
- A sync failed whole on two rows sharing a name (`duplicate concept
  name`): a sheet is one name of its type. Rows of different keys that
  share a name are now named `name (key)`, both of them, whichever batch
  they fall in; the same key read twice stays one sheet. The Sources page
  says what the last sync did — rows read, sheets created, updated,
  unchanged, links, rows without a key — and on a failure shows the
  reason in red with what is kept (the batches written before it).
- A data source's password hint showed its first three and last four
  characters, as an API key's does — too much of a password. The hint
  now only says one is stored (`••••••••`); the ODBC connection string
  likewise. An eye on the field shows what is being typed.
- Dev server: `npm run dev` built the server without the connectors, so an
  ODBC source answered `not available in this build`; it is built with
  `odbc`, `sqlserver` and `postgres`, and the message says which feature
  to build with. The ODBC fields carry the names and the order of the
  Windows ODBC administrator (Data Source Name, Host Name, Port Number,
  Database Name, User ID, Password), untranslated.
- An answer could come back empty, without a word: a model that spent its
  output limit before writing (a reasoning model under a small
  `max_tokens`) or a gateway that reported its failure inside the stream
  ended the stream quietly. Both are now an error with the reason, and
  the question is given back.
- Graph page: a search or a depth showed only the sheets whose name
  matched — the neighbours the server had fetched were filtered out
  again in the browser, so the depth seemed to do nothing. Types chosen
  on a large graph now share the budget (each type has its sample, not
  the first one all of it), and types alone give an overview of 120
  sheets and 400 links with a note saying so.
- Web: checkboxes stood far from their text (every input was 100 % wide);
  the dashboard's small curves ran past the card's border.
- Web: editing an ODBC source sent an empty connection string, which
  wiped the stored one.
- Dev server: `/sources`, `/jobs`, `/approvals`, `/audit`, `/readyz` and
  `/backup` reach the API, and reloading an app page whose path is also an
  API path gets the app.

- An upload or an import form past its size cap was answered 400
  (`multipart: …`); it is a 413 like every other body past its cap.
- A sync cancelled by its job was recorded `failed: cancelled` and
  counted among the source's failures; its status is `cancelled` and the
  failure counter is left alone.
- A sync with a watermark compared the kept value and the new one as
  text: after 9 came 10, which sorts before it, and the watermark stayed
  at 9 — every later run read the same rows again. Values that read as
  numbers now compare as numbers.
- SQL Server dates and times were kept in the driver's debug form, which
  the engine cannot read back: a date column could not be a watermark.
  They are ISO 8601 now (`2026-02-01T10:00:00`, a `datetimeoffset` as
  UTC with `Z`).
- The ODBC connector returned every value as text; integers, floats and
  bits are now the JSON values their column type says.
- A type declared by several sources kept only the last source's
  property list: the source scanner's `Screen` declaration erased the
  `help` property the help-page import had added, and the next import
  refused every screen. A declaration now adds its properties to the
  registered type's; nothing is taken away.
- A cross-reference `--sync` after the schema dump refused (or, forced,
  would have deleted) the tables and fields no program touches and their
  `has_field` links — the dump's, not the cross-reference's.
  `IngestOptions::prune_keep` names the types an import declares but
  shares; the xref sync keeps `Database`, `Table`, `Field`, `has_field`,
  `in_database`, `fires_on`.

### Changed

- The Sources page is a master–detail: the sources as a rail on the
  left (kind, target, a health dot and the last sync), the chosen one on
  the right with its connection test, its mappings, its named queries
  and its settings as tabs; an empty store offers the first source by
  kind (a CSV file, a SQL database, ODBC).
- The container image is built with the SQL Server and PostgreSQL
  drivers (`--build-arg FEATURES=…`); ODBC stays a build by hand.
- The SQL Server connector asks the engine for no more rows than the cap
  (`TOP`), instead of cutting the result after it has travelled.
- `url` 2.5.9, `quinn-proto` 0.11.19 and `quinn-udp` 0.5.16, past
  RUSTSEC-2026-0592, -0523, -0524 and -0538.
- Retrieval ranks by grain. The lexical index scores with BM25 (repeats
  saturate, a screen with a long help page is no longer ranked under a
  five-word label). A sheet the question names exactly — a screen code,
  a table — comes first, the boost weighted by how identifying the word
  is. A concept type can be declared `detail` (the `Field` type is):
  its sheets are never seeds unless the question gives their full name
  (`sdba.nogf`) or asks for the type, so tables and screens are not
  crowded out by their twenty thousand fields. On the draft question set
  the pass rate went from 7/12 to 11/12.
- `ontology eval --lexical-weight <0..1>` measures one signal alone.

### Added

- Importer › Code d'un logiciel takes **one folder**: « Analyser » (`GET
  /imports/scan?path=`) looks at it once and finds the cross-reference
  files, the `.df` dictionaries (a database name proposed from each file
  name, to check), the sources and the help pages by convention, reads the
  compile roots back from the cross-references against the sources found,
  and fills the four paths; they stay editable under « Avancé ». The
  document type and key keep their defaults there.
- Fiches: the list scrolls instead of paging — 200 sheets per load, the
  next 200 as the list nears its end (or on *Charger 200 fiches de
  plus*), in a box the height of the old page; the selection spans
  everything loaded. **Delete by filter**: `POST /concepts/delete` takes
  `filter: { concept_type, q, source }` (what the caller sees; `dry_run`
  counts first) — on the Fiches page *Supprimer toutes les fiches du
  filtre (n)* behind a confirm that shows the count, on the Sources page
  *Supprimer les fiches* of a mapping.
- `DELETE /jobs` (administrators) forgets the finished jobs; the jobs
  light's menu has *Effacer les tâches terminées* for it, and a job that
  fails while a page is open is announced in a toast with its reason.
- `GET /sources/{id}/indexes?table=`: the table's indexes from the
  engine's catalog (PostgreSQL, MySQL/MariaDB, SQL Server, OpenEdge
  through ODBC), unique first; the mapping form offers them as the key
  in one click and warns when the watermark column leads no index.
- **MySQL and MariaDB** as a data source (`mysql`, behind a build
  feature; in the container image): pure Rust, TLS by default, a
  read-only session, the statement timeout set on the engine, writes
  only through an approved action. The `connectors` CI job reads a real
  MariaDB.
- A mapping's key may be composite: several columns, comma-separated,
  the sheet named by their values joined with `/`; a link's column too.
  The fields of the source, mapping and query forms carry the English
  names the database tools use.
- An ODBC source is set up as the ODBC administrator shows it: a data
  source name of the server's machine, or a driver with host, port and
  database, then the account — the connection string is built from them
  (`HOST`, `PORT`, `DB`, `UID`, `PWD`), the password sealed like the
  other engines'. `GET /sources/odbc` lists the server's drivers and data
  source names for the form; a whole connection string stays possible.
- A CSV source can take a file of the administrator's computer
  (*Browse…*): `POST /sources/files` keeps it beside the data sources
  and answers its path.
- **Write-back with approvals**, off unless a source says
  `allow_writes`. A source carries named statements (`POST
  /sources/{id}/statements`): one `UPDATE`, `INSERT` or `DELETE` bound to
  an action type, with `{subject.code}`-style blanks filled from the
  action and its sheets as literals only, and a row limit. `POST
  /actions/{id}/run` writes nothing: it files an approval (`GET
  /approvals`) showing the statement as it will run; another signed-in
  administrator approves (`POST /approvals/{id}/approve`), any of
  them rejects — the requester, an API key or the service token never approves.
  The statement runs in one transaction on SQL Server, PostgreSQL or
  ODBC (`Connector::execute`) and is rolled back if it would change more
  rows than its limit; changing the statement or closing the source
  voids what waits. Asking, approving, rejecting and every change of
  `allow_writes` are audited. Web: *Ask to run* on an action and a
  **Writes to approve** card on the Actions page.
- Web: the **Access** page lists the API keys — what each may see
  (clearances), whether it may write, when it expires, when it was last
  used — and creates, rotates and revokes them; a new or rotated secret
  is shown once. The data-model page has an **on-premises domains** card:
  a tick per storage domain and the provider that answers for them, saved
  to the settings at once, with a warning while questions on a ticked
  domain would be refused for want of a provider.
- `/readyz`, beside `/healthz`: `serve` opens its port before it replays
  the store, and until the replay is done `/healthz` answers 200 (alive)
  while `/readyz` and every other route answer 503 with `Retry-After` —
  not a refused connection for as long as a large store takes to load.
  `compose.yaml` and the image test probe `/readyz`.
- Tests of what was only said: a sync cancelled between two batches
  keeps whole batches (every row with its links, the store replays to
  the same graph, no watermark) and the next run finishes it; each route
  refuses a body past its own cap (8 MiB, 64 MiB for an import, 512 MiB
  for an upload) with a 413.
- PostgreSQL as a data source (kind `postgres`, build feature
  `postgres`, pure Rust with rustls): tables, columns, a query with a
  watermark, named queries. Every session is read-only on the server
  whatever the account may do, a statement ends at the source's timeout,
  one statement per call, TLS on by default with the certificate checked
  against the public authorities and the host's own.
- The connectors are tested against real engines: the CI job
  `connectors` starts a PostgreSQL and a SQL Server, seeds them and
  reads them through each driver (ODBC through the PostgreSQL ODBC
  driver), then syncs a source into the graph and asks it through
  `/ask`. The same tests run against any engine named in
  `ONTOLOGY_TEST_POSTGRES`, `ONTOLOGY_TEST_SQLSERVER` or
  `ONTOLOGY_TEST_ODBC` (`crates/io/tests/live_engines.rs`).
- A property test on named-query parameters: whatever a question
  contains, the statement sent is the administrator's with one quoted
  literal in it.
- Data sources fail well. Every call to a source ends within its
  timeout (the ODBC driver gets the same limit for the statement). Five
  calls in a row without an answer open the source's circuit for a
  minute: syncs and lookups fail at once instead of queueing behind a
  dead engine; *Test connection* goes through and closes it. `/metrics`
  carries one series per source (`ontology_source_calls_total`,
  `_failures_total`, `_rows_total`, `_lookups_total`, `_syncs_total`,
  `_sync_failures_total`, `ontology_source_breaker_open`).
- Named queries: a data source can answer a question live — a trigger
  (a regular expression with named groups) and an administrator's SELECT
  with `{group}` blanks; a matching question binds the groups as safe
  literals, runs the query (200 rows at most) and the rows join the
  prompt as a delimited data block. The model never writes SQL.
- Data sources: a database or a file the graph is kept in step with
  (`/sources`, the *Sources de données* page, administrators). A source
  carries mappings — a table or a SELECT becomes sheets of a type, a
  foreign-key column a link — previewed before they run, synced by hand
  or every N minutes as background jobs through the regular ingester
  (batches of 2 000 rows under the writer lock; sheets the source no
  longer has are marked stale; a watermark column makes a sync
  incremental). Connectors: CSV (path or HTTPS URL) in every build, SQL
  Server and ODBC (OpenEdge and anything with a driver) behind the
  `sqlserver` and `odbc` build features. Credentials sealed at rest and
  never served; private and local hosts refused unless allowed per source.
- Background jobs: a list of the work that outlives a request (a sync, a
  re-index) with status, progress and the tail of each job's log —
  `GET /jobs`, `GET /jobs/<id>`, `DELETE /jobs/<id>` to stop one between
  batches — kept in `jobs.json` across restarts (a job running at the
  stop shows as interrupted). The top bar lights up while a job runs or
  after a recent failure.
- Nothing accumulates: the audit log rotates past 64 MB (the last ten
  files kept, the hash chain running across them; `--audit-rotate-mb`,
  `--audit-keep`); the embedding cache of a previous model is removed when
  another is configured; the release workflow deletes untagged image
  layers and image versions beyond the newest ten on GHCR; debug builds
  carry line tables only (`Cargo.toml` profiles) and
  `scripts/clean-build` sweeps stale build artifacts, test stores in the
  temp directory and the npm cache.
- Platform hardening: security headers on every response (`nosniff`,
  `X-Frame-Options: DENY`, a strict referrer policy, a content security
  policy forbidding framing, base and object injection, HSTS once the
  public URL is HTTPS); CORS restricted to the public URL once it is set;
  request bodies capped at 8 MB except uploads (512 MB) and the import
  assistant (64 MB); the cookie routes (`/auth/refresh`, `/auth/logout`)
  require `X-Requested-With: ontology`, which the UI sends. `cargo deny`
  in CI (`deny.toml`); releases carry a CycloneDX SBOM and the image is
  signed with cosign (keyless). `docs/THREAT-MODEL.md`.
- Scoped API keys: `POST /auth/keys` takes `clearances` (the sheets the
  key may see; absent: everything), `read_only` (every write refused;
  retrievals and questions are reads), `expires_in_days`;
  `POST /auth/keys/<id>/rotate` issues a fresh secret with the same
  scope; the listing shows the scope and the time of last use.
- The audit log is a hash chain (`prev`, `hash` on every line;
  `ontology audit-verify` walks it) and records, beyond writes: sign-ins
  and their means, refused sign-ins and why, role and clearance changes,
  keys created or rotated, and every question or retrieval with the
  storage domains it touched — the question's text only with
  `serve --audit-questions`, a short hash otherwise. `GET /audit` filters
  by `who`, `path` prefix and `since`.
- Questions that must not leave the premises: `llm.on_premises_domains`
  names the storage domains whose sheets stay inside; a question whose
  context holds one is answered by `llm.on_premises_provider` only (a
  model on your network behind an OpenAI-compatible URL) or refused with
  the reason. The strictest domain in the context decides.
- Access control on the API: a reader's clearances (`PATCH /auth/users/<id>
  {"clearances": [...], "role": ...}`, administrators only; or the OpenID
  provider's group claims with `groups_as_clearances`) decide which
  labelled sheets exist for them — a 404 on the sheet, neither listed nor
  counted, links hidden, no path through, never in a subgraph, a retrieval
  or an answer, no write to it, no label beyond one's clearances (403),
  the export for administrators. Administrators, the service token and
  API keys see everything; without a login, so does everyone. Visibility
  is cached per clearance set and generation. The **Accès** page (account
  menu) edits roles and clearances; the sheet page shows and edits labels.
- Security labels on sheets (`Concept.labels`, `ConceptPatch.labels`):
  a reader sees a sheet when their clearances include every label of it.
  The graph takes a reader's `Visibility` on traversals (`TraversalSpec`),
  paths, closures and listings — a hidden sheet is never crossed, listed
  or counted — and the index takes it on `RetrievalRequest`, so a hidden
  sheet is never a candidate and the expansion inherits the reader. In
  the store, a labelled concept is written as an appended record shape
  (`ConceptV2`, `UpdateConceptV2`); a concept without labels keeps the
  shape every build reads.
- Sessions: an access token lives 15 minutes; a rotating refresh secret
  in an HttpOnly cookie (`/auth` only) renews it for 30 days after the
  last use (`POST /auth/refresh`; the web UI renews on a 401 by itself).
  Logout ends the session, so its tokens are refused at once;
  `DELETE /auth/sessions` — "sign out everywhere" in the account menu —
  ends every session of the account; deleting an account ends its
  sessions. Sessions live in `users.json`, secret hashed.
- Sign-in through OpenID Connect, in the binary: Microsoft Entra ID,
  Google or any provider with a discovery document, configured by the
  administrator in Settings → Sign-in (public URL, issuer, client id and
  secret, allowed e-mail domains, administrator groups). Authorization
  code with PKCE, `state` and `nonce` in a signed HttpOnly cookie, the
  `id_token` verified RS256 against the provider's keys; an account is
  found by provider subject, attached by verified e-mail, or created when
  the e-mail's domain is allowed; group claims grant the administrator
  role (and take it from provider-owned accounts). The login and sign-up
  pages show one button per configured provider (`GET /auth/providers`).
  The Node `auth-server/` is deprecated.
- Secrets at rest: every secret field of the settings file (the provider
  API keys) is sealed with a tenant master key, AES-256-GCM, before it is
  written — `master.key` beside the settings, generated owner-only on
  first use, or `ONTOLOGY_MASTER_KEY` (64 hex characters). A settings
  file written before this is read as it is and sealed on its next save;
  a secret the key does not open is cleared and logged, never a reason to
  refuse the file. `ontology rotate-key` re-seals with a fresh key.
- `ontology ingest --df <dump> --df-db <name>` reads a Progress
  data-definition dump (`.df`): every table and field of the database —
  including the ones no program touches — with the labels, descriptions,
  help texts, types and formats the Data Dictionary holds, the primary and
  unique keys as `primary_key` / `unique_keys` on the table, and a
  `fires_on` link from each database trigger program to its table. Labels
  become the sheets' descriptions, so a question asked in the users'
  language (« salariés ») finds the table (`emp`).
- Answers name their sources: every `#id` the model cites is rendered as
  the sheet it points to (`Table · appdb.emp`, linked), and the `Cited:`
  line becomes the row of sheets the answer rests on, cited ones first —
  on the home page as the answer streams and on the Questions page.
- The interface, continued: the home page opens on the question (the
  pinned ones as chips under it, the counts as a quiet strip); a wordmark
  in the top bar; the sheet page as a card-index entry (type, name in
  mono, links grouped by type with counts, properties as a list); empty
  states as an invitation; graph node colours from a categorical palette
  validated for colour-vision deficiency on light and dark; and a dark
  theme — the toggle in the top bar, "system" by default.
- `ontology eval <questions.jsonl> [--top-k 5] [--min 0.8]`: retrieval
  measured against real questions — each line `{"question", "expect":
  [{"type", "name"}]}`, a pass when an expected sheet is in the top-k;
  rank or miss per question, the pass share, a non-zero exit below
  `--min` so CI can gate on it. The question file stays outside the
  repository (it holds the customer's vocabulary).
- Entity linking: `ontology link-mentions --from <types> --to <types>`
  links the sheets of some types to the sheets their text names — a help
  page or a ticket that says `gl100` or `gl/w-gl100.w` gets a
  `mentions_<from>_<to>` link to that screen or program, weighted by how
  often; program paths match by their file name too, an alias that could
  mean two sheets means none. Runs again without rewriting.
- Conversations: the Questions page keeps each answer as a turn and sends
  the turns before with the next question (`history` on `/ask` and
  `/ask/stream`: question, answer, cited ids), so a follow-up means what
  the last answer named — the sheets cited earlier join the subgraph at
  depth 0 and the prompt carries the last four exchanges. Threads are
  kept in the browser; an earlier question that cited the same sheets is
  offered as « déjà demandé » and can be resumed.
- Retrieval vectors from a provider's embedding model (OpenAI,
  Infomaniak, any OpenAI-compatible `/v1/embeddings`): Settings → LLM →
  *Vecteurs de recherche*, or `llm.embedding_provider` /
  `llm.embedding_model`. Multilingual meaning in place of the hashing
  embedder; vectors cached on disk under `<data>/embeddings/` so a
  restart re-embeds nothing; a provider that does not answer is reported
  at start and the built-in embedder keeps serving. `Embedder` gains
  `name`, `embed_batch`, `flush`; the reindex embeds in groups of 64 on
  every core.
- Documents attached to sheets by key: `ontology ingest --doc-for <Type>
  [--doc-key <regex>] [--doc-fallback-type <Type>] [--doc-property <name>]
  <folder>` reads HTML, text and Markdown files; each file's text becomes
  a property of the sheet its title or file name names, its title and
  first lines the sheet's description; a file about no known sheet
  becomes a document sheet (fragmented like any text document) or is
  counted. First use: an ERP's user help pages attached to its screens,
  so a question in the users' words finds the screen.
- The graph page on a large model: `POST /subgraph` caps the links it
  returns (`max_edges`, strongest first, round-robin across types — a
  250-sheet neighbourhood of a hub no longer ships thousands of links),
  takes `relation_types` / `exclude_relation_types`, and relation types
  can be declared `detail` (below the grain people ask about: the
  software model's field-level access) — hidden from the graph page
  unless its new toggle asks. Edge labels switch off past 300 links;
  only the visible elements are rendered.
- The interface reads as a card index: IBM Plex Sans (self-hosted; Plex
  Mono for identifiers), one petrol accent kept for what is interactive
  or cited, hairline cards without drop shadows, sentence-case table
  headers, a visible keyboard focus ring, reduced motion respected.
- `docs/SOFTWARE-MODEL.md`: how a code base becomes a graph and why
  answers are what they are.
- `IngestOptions::merge_properties`: an upsert that keeps the properties
  and description the new record does not set, so the cross-reference,
  the sources and the schema dump can each write their part of one Table
  or Field sheet. On for the three `erp` importers.

### Security

- postcard without its default `heapless` feature (RUSTSEC-2026-0574 to
  -0582 on heapless 0.7, RUSTSEC-2023-0089 on atomic-polyfill — the store
  only serialises to a `Vec`), rustix 1.1.6 (RUSTSEC-2026-0486), vite
  8.4.5 (GHSA-p4f5-76q4-ffq7, the development server) and semver
  (GHSA-rfgr-cjwv-66j6).
- The host policy of data sources judged an IPv4 address written as IPv6
  (`::ffff:169.254.169.254`, the NAT64 prefix) as public; it is now
  judged as the IPv4 address it is, and the carrier-NAT range, `0.0.0.0/8`,
  broadcast and multicast are refused too. The address that passed the
  check is the one the connector connects to (no second DNS lookup), and
  a CSV URL that redirects is refused instead of followed.

## [0.2.0] - 2026-10-21

### Added

- Import of a Progress OpenEdge code base as a software model: `ontology
  ingest --xref` reads the compiler's `*.xref.xml` cross-reference (6 880
  files, 8 GB, in half a minute) into Module, Program, Include, Class,
  Database, Table and Field sheets with the links between them (runs,
  includes, invokes, reads, updates, creates, deletes, field-level
  access); `ontology ingest --abl` reads the `.p`/`.w`/`.i` sources for
  what the cross-reference lacks — the joins between tables, with their
  keys, and the screens with their code (`gl100`), title, tabs and menu.
  `ontology xref-stats` is the dry run: the import counted, not written.
- Re-import in place: `--xref` and `--abl` update what changed and
  journal nothing for what did not; `--sync` deletes what the files no
  longer say (a program whose file is gone, a link a recompile dropped),
  refused above a quarter of a type's sheets unless `--sync-force`.
- `PropertyValue` constructors (`From<&str>`, `From<String>`, `list()`);
  `NamedRelation` records carry properties; `RelationType::limits()`.

### Changed

- Relations are journaled in batches like concepts (one barrier per 256
  instead of one per relation). Journal order stays arrival order; a
  constrained type settles the batch only when a pending sibling shares
  the limited endpoint, including through a symmetric type's inverse.
- Subgraph expansion admits the strongest links first under the node
  cap, round-robin across relation types, and clones an edge only once
  admitted.
- The prompt caps property values (240 characters, 16 list items), shows
  a link's properties and weight in its facts, and keeps the facts a
  share of the budget — sheets give way first, by whole lines.
- Symmetric inverse edges carry the original's properties and follow
  its updates.

### Fixed

- Updating a symmetric relation left its inverse untouched.
- Graph errors from the concept delete handler were reported as 400.

### Security

- `zip` 4.6 → 9.0 and `calamine` 0.36 → 0.37 (which brings `zip` 9 of its
  own): RUSTSEC-2026-0367, -0368 and -0369, all three in
  `ZipArchive::extract`, which this code base never calls — it reads named
  entries out of `.docx` and spreadsheet archives. One `zip` in the tree
  now instead of two, and one `quick-xml`.
- `rustls` 0.23.45 → 0.23.46, `rustls-webpki` 0.103.15 → 0.103.16,
  `webpki-roots` 1.0.7 → 1.0.10: RUSTSEC-2026-0346 to -0349, -0381, -0382.

## [0.1.1] - 2026-10-09

### Fixed

- The properties of the retrieved sheets (an invoice's `amount_eur`,
  `issue_date`, …) now reach the prompt, so questions about amounts are
  answered from the data instead of "I don't know".

## [0.1.0] - 2026-10-09

First public release.

### Added

- Typed knowledge graph with a schema (sheet types, fields, link types),
  cursor-paginated REST API with an OpenAPI description served at `/docs`.
- Import of Word, Excel, CSV, JSONL, triples and text; PDF and scanned images
  read in the browser (pdf.js, tesseract.js); an import assistant that
  proposes sheets and links for review before anything is written.
- Hybrid retrieval (lexical + vector, fused per request) with bounded graph
  expansion; questions answered with citations checked against the
  retrieved sheets, streamed over Server-Sent Events.
- Language models: Anthropic, OpenAI, DeepSeek, Infomaniak, offline echo;
  keys stored in the data directory; prompt caching where supported.
- Web UI in French and English: home with a three-step start, files, import
  review, data model (generated from a description or chosen from three
  ready-made models, with an impact check before a change), sheets, graph,
  questions, rules, actions, settings, an interactive guide.
- Built-in sign-up and login (the first account is the administrator), named
  API keys, audit log of every write, per-IP rate limit on `/auth/*`.
- Segmented store: every write on disk before it changes the graph, CRC
  checked records, one `fsync` per batch, torn-tail recovery, memory-mapped
  sealed segments, partitioning by storage domain, automatic migration of
  the legacy log.
- Memory budget read from the container limit, `strict` and `adaptive`
  modes, payloads kept on disk (`--tier p1`); 2 million sheets and
  10 million links measured on a 16 GB runner in P1.
- Incremental backup (`POST /backup`, `ontology backup`) and verified
  restore (`ontology restore`).
- Prometheus metrics (`/metrics`), per storage domain.
- One container image (distroless, non-root) serving the API and the UI on
  one port; `compose.yaml` with one container per client, health probe,
  clean stop; the CI builds the image, exercises it end to end and opens
  stores written by the previous `main` with the current build.

### Known issues

- The graph canvas blanks for a couple of frames when a sheet is selected on
  slow machines.
- Google / Microsoft sign-in is not served by the binary; the optional Node
  `auth-server/` covers it.

[Unreleased]: https://github.com/masspe/ai-ontology.com/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/masspe/ai-ontology.com/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/masspe/ai-ontology.com/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/masspe/ai-ontology.com/releases/tag/v0.1.0
