# Decisions

Where this project departs from `HANDOVER.md` and `CMS-architecture-handover.md`, and what was
chosen where they were silent. Where the two disagree, the later one stands, and an instruction
given directly stands over both.

## 2026-12-28: foundation

**One package, built on `account-manager`.** `multiweb-cms` is a Laravel package (a library with
`CmsServiceProvider`) plus a small host application in `src/bin/app.rs`, laid out as
`account-manager` is. Users, sessions, API tokens, roles and scoped permissions come from
`account-manager`; the handover's own `users`, `roles` and `permissions` tables are not built.
`ContentItem` and `MediaItem` implement its `Resource` trait (permission groups `content_items`
and `media_items`).

**Framework 0.4 everywhere.** `laravel-jsonb` needs `laravel-rust` 0.4 and `account-manager` was
on 0.3, and two versions can't share one application. `account-manager` was moved to 0.4: the
version in its `Cargo.toml`, and `one_of("a", "b")` became `one_of(["a", "b"])` in five
validation rules. Its 13 tests pass on 0.4.

**jsonb is the only copy of field data.** There are no `content_item_info` rows, no
`laravel-eav` storage and no `fields` projection to rebuild. `content_items.data` (first `info`) is written
through `laravel_jsonb::HasJsonInfo`. `laravel-eav` is still compiled, because `laravel-jsonb`
depends on it and the registry reuses its number, bool, date and datetime casting. Database views over field data are not built yet.

**`bigserial` keys, not UUID v7**, which matches `account-manager`'s `users.id`.

**Field definitions are per bundle.** Superseded on 2026-12-29: see "field registry" below.

**Revisions are full copies.** Each save writes one row to `content_item_revisions` with the
title and every field in `data`. There is no `revision_events` table and no per-field revision.

**`content_item_versions` is read as translations and variants.** A row is the item in another
`lang`, for a `context` (a site, region or audience), or both; `context` is `''` for a plain
translation, and `(parent_id, lang, context)` is unique. This replaces `content_item_translations`.

### Added to the tables as specified

- `author_id` (nullable, `users.id`, set null on delete) on `content_items`, `media_items` and
  both revision tables. On an item it is the owner, which the `_own` permission scope needs; on
  a revision it is who saved it.
- A unique index on `(bundle, lang, slug)` for live content items only.
- A GIN index on `content_items.data`.
- `lang` is `varchar(16)`.

## 2026-12-29: pages, placements, menus and media, after `CMS-architecture-handover.md`

**Names.** The architecture handover's design is followed under the names already chosen:

| Architecture handover | Here | Why |
|---|---|---|
| `sections` | `content_items` | The primary fieldable content node, as specified |
| `attrs` | `data` on content items, `info` elsewhere | See 2026-12-29, "`data` and the two titles" |
| `owner_id` | `author_id` | One name for it on items and revisions |
| `content_variants` (language, jurisdiction, rendition) | `content_item_versions` (lang, context) | As specified; see Open |
| `revisions` (one table for every entity) | `content_item_revisions`, `media_item_revisions` | As specified |
| `users`, `roles`, `permissions`, `auth_identities` | `account-manager` | As specified |

**Pages** are a URL alias (`path`), a title, `status`, `seo`, `info` and `access`. A live path is
unique. A page has no content of its own.

**Access** is `pages.access`, `{"roles": [...]}`: empty means everyone, otherwise the user needs
one of the roles or is a superadmin. `authenticated` alone means signed-in users. This is a first
proposal; the handover doesn't say how a page is restricted.

**Placements** put a content item in a region of a page or of another content item, as the
handover's `placements` table does, with `parent_table` of `pages` or `content_items`. The rules
the code adds: an item can't contain itself at any depth, and an `inline` item has one placement
only and is soft-deleted with it. `view` and `link` targets are allowed by the table and not built.

**Menus** are `trees` and `tree_nodes` with an `ltree` path, which a trigger sets and rewrites when
a node moves. A menu entry for a page is a node with the target `{"type": "page", "id": n}`.
`categorizations` and the count columns wait for categories.

**Media** follows the handover: `media_items` is the asset, `media_files` its versions, and a
usage is a value `{"usage_id", "item", ...}` in the content's own data, indexed in `media_usages`
in the same transaction as each save. Three differences:

- `media_item_revisions` is kept, as specified. A revision holds the title and fields and the id
  of the file that was current.
- `media_usages` has its own key and is unique on `(usage_id, version)`, because a translation
  repeats a usage with the same id. Its `variant_id` is `version_id`. It has no `revision_state`,
  since nothing is published separately from the latest save yet.
- A usage is recognised by its shape, an object with `usage_id` and `item`, at any depth. When a
  `media_reference` field type exists, the registry should say where they are.

**`content_items.status`** was added (`draft` by default). Nothing reads it yet.

## 2026-12-29: field registry

The user chose the architecture handover's registry over `laravel-jsonb`'s `custom_json_fields`,
which is gone. `custom_fields`, `bundles` and `custom_fields_entity_config` are as the handover has
them (section 4), with these differences:

- **The type enum is `cms_data_type`, not `custom_data_type`.** The earlier project already has
  `custom_data_type` with other values (`string`, `int`, `fks`, ...), which `laravel-eav` reads, and
  the two may share a database. `custom_data_mode` is the earlier project's enum, with its values
  (`data`, `single_select`, `multi_select`, `boolean`, `freetext`, `rating`, `range`), created only
  if missing. Nothing reads `mode` yet.
- **Keys are `bigserial`**, as everywhere else here.
- **`unique nulls not distinct (custom_field_id, entity_table, bundle)`**, so a field is attached
  to "every bundle" once.
- **Unknown fields are refused**, as the handover says. Before, an undefined field was kept as sent.
- **A bundle must be registered** before `save_fields` works for content or media of that bundle.
  Creating the row itself isn't checked. Pages have no bundles; their fields are attached to
  `pages` with a null bundle.
- **`laravel-jsonb` is still the storage layer**: the registry casts, then `save_info` merges
  under a row lock, and `inner` filters are unchanged. It isn't forked or extended.

Stored shapes that the handover leaves open, and are proposals:

| Type | Stored as |
|---|---|
| `duration` | whole seconds |
| `money` | `{"amount": <minor units>, "currency": "GBP"}` |
| `reference` | superseded below: ids in `options.target`, with metadata |
| `media_reference` | the usage value; a bare id gets a new `usage_id` |
| `term_reference` | superseded below: a reference into `tree_nodes` |
| `geo_point` | `{"lat": n, "lng": n}` |
| `address` | an object of text parts |
| `rich_text` | any JSON object (the editor's document) |
| `select`, `multi_select` | values from `options.choices` |

A cardinality other than 1 stores a list. `required` is checked on the merged result, and
`default_value` is stored the first time a field is saved without a value.

Not done from section 4: the in-memory registry with `LISTEN/NOTIFY` (it is read on each save),
the `FieldType` trait for packages, `format` masks, field semantics, the API columns, and a media
field's `options.bundles`.

## 2026-12-29: the user's nine points on jsonb, references, revisions and versions

1. **Typed reads.** JSON holds a date as text. `Registry::get` and `Field::read` return the true
   type (`Date`, `Timestamp`, a decimal, `Fk`, `Fks`) for the entity table and field name. They
   use `laravel-eav`'s `FieldValue`, so the types are the framework's Jiff ones.
2. **`fk` and `fks` are the `reference` type** with a cardinality of 1 or more. The type name is
   the handover's; reads give `FieldValue::Fk` and `FieldValue::Fks`. The earlier project's
   `rel_table` is `options.target`, which a reference field must have, and is one table.
3. **Other fieldable entities.** The registry is keyed by entity table, so any table with an `info`
   column can use it. Content, media and pages do. `users` is `account-manager`'s table and has no
   `info` column; terms, products, orders and contacts have no tables yet.
4. **References are stored compactly**: `{"id": 7}` for one, and `{"label": "Related Pictures",
   "ids": [25267, 36353]}` for a list. Anything beside the ids is metadata and is kept. A bare id
   or list is accepted and stored in that form. `expand` adds `item` or `items` for the frontend,
   for content and media targets, one level deep and uncached; those keys are never stored.
5. **Display modes** (full, compact, teaser): not built.
6. **`entity_references` is the joining table**, rewritten from the jsonb on each save, with one
   row per id. An id that isn't in the target table is refused. `dependents(table, id)` lists
   every parent to invalidate, from `entity_references`, `media_usages` and `placements`.
7. **The main content's structure** (sections, paragraphs with subheadings, related media) is the
   editor's semantic JSON in a `rich_text` field. Its schema isn't defined yet; it is any object.
8. **Revisions are per version.** `content_item_revisions.version_id` is null for the item's own
   content and set for a version's. `put_version` records one each time.
9. **Versions are for another language, locale or audience**, in `(lang, context)`.

## 2026-12-29: `data` and the two titles

- **`content_items.info` is now `content_items.data`**, as the user asked: all of a content
  item's content is in the jsonb. Other fieldable entities have more core columns and keep
  `info` for the sparse extras.
- **`content_items.title` is the admin's name for the item.** The display title is the `title`
  field in `data`. Every bundle has it, as text unless the bundle defines its own. A revision's
  `data` has the display title, or the admin title when there is none.
- **The registry does the merge itself** instead of calling `laravel-jsonb`'s `save_info`, which
  refuses any field named like a column. The steps are the same (row lock, merge, write); only
  `title` on content items may share a column's name.

## 2026-12-29: a page is everything at an address

After the user's description of pages (content nodes plus blocks, as in Drupal), and their earlier
point that the jsonb decides how entities nest:

- **Placements belong to pages only** (`placements.page_id`). The 2026-12-29 section above still
  describes items placed in items; that is gone, with its cycle check. A content item holds
  others through reference fields in `data`.
- **A placement is a content item or a block.** The block kinds are `menu`, `search`, `related`,
  `versions`, `view` and `link`, and `target_data` holds the editor's rules for one.
- **`Page::assemble`** returns the page with its regions. It resolves content items (expanded),
  `menu` (the tree's entries) and `versions` (quick links to the other versions of the page's
  content, limited by `langs` and `contexts` in the rules). `related`, `search`, `view` and `link`
  are stored and returned with their rules; nothing resolves them yet.
- The names of the block kinds and the shape of their rules are proposals.

## Detail pages and landing pages

After the user's note that most detail pages have a main content item, while a landing page may
hold featured articles, a section introduction and a mega menu of subsections:

- **A page may have one main item** (`placements.is_main`, at most one per page, content items
  only). `Page::place_main` sets it and `Page::main` reads it. The `versions` block follows the
  main item, and falls back to all the page's content when there is none.
- **A placement has a display mode** (`placements.display`, `full` by default), so a featured
  article is placed as a `teaser`. Any short lower-case name is accepted. The mode is passed to
  the frontend; nothing here trims the item's fields by mode yet.
- **Menus are assembled nested**, each entry with `children` and, for a page, its `path`. A menu
  block's rules may give `parent` (an entry's id, or `"page"` for the entry that leads to this
  page) and `depth`, which is how a landing page gets a mega menu of its subsections.
- A section introduction needs nothing new: it is an item the landing page owns (`inline`).
- Not done: featured items chosen by a rule and not by hand, which waits for the `related` and
  `view` resolvers.

## Framework 0.7.0, and keeping pace to 1.0

On 2026-12-29 the user decided that these projects follow each `laravel-rust` release until 1.0,
with no going back. `multiweb-cms`, `account-manager`, and `multiweb-core/laravel_rust_poc` with
its six crates moved from 0.4 to 0.7.0 together, since they share crates and two versions can't
share one application. Only the version in each `Cargo.toml` changed; no code did. The earlier
"Framework 0.4 everywhere" note is history.

- At each release: read the framework's `docs/upgrade.md`, move every project at once, and run
  all their tests.
- The handover's list of what the framework lacks was written for 0.4 and hasn't been rechecked,
  except that 0.7.0 still has no soft-delete behaviour on models and no global scopes.
- The published `laravel-soft-deletes` on crates.io is another author's crate. Ours is used by
  path only.

## Open

- **Media as references.** The user's example lists images by id. Media fields still use the
  handover's usage value (`usage_id`, per-usage caption and crop), and a plain `reference` to
  `media_items` also works.

- **Rich text.** Lexical was specified; the architecture handover says Tiptap/ProseMirror. Nothing
  here depends on either yet, since a usage is found by its shape.
- **Version axes.** `(lang, context)` or `(language, jurisdiction, rendition)`, and whether fields
  marked translatable live only in the version. `translatable` and `variant_fallback` are stored
  but not enforced: a version may override any field of the bundle.
- **Slug.** With the alias on the page, whether `content_items.slug` is still wanted, and whether
  it is unique in a bundle and language, as now.
- **Workspace.** The architecture handover splits the code into `cms-kernel`, `cms-media`,
  `cms-api` and `cms-search`. It is one package for now.
- Moderation states, published revisions, and whether versions need their own revisions.
