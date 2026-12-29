# Handover: Laravel Rust + Postgres Headless CMS Prototype

Date: 2026-12-16
Purpose: Brief for a Claude Code session to build a first working prototype. Read fully before writing code.

---

## 1. Goal

A headless CMS / application platform in the spirit of Drupal's Field API and Payload, where an **admin defines content types, fields, enums and output "views" at runtime** (no recompile, no DDL per field). End-user reads are served as MongoDB-style JSON documents from Postgres `jsonb`.

Prototype success criteria:
1. Admin can define a content type ("bundle") and fields via API.
2. Creating/updating a content item writes field rows and rebuilds the `fields` jsonb in one transaction.
3. `GET` for an item or list returns documents straight from jsonb, with locale fallback.
4. An analytical query filters, sorts and aggregates a custom field by its real type, through the casts that `laravel-eav` generates.
5. Revisions are recorded for field edits.

---

## 2. Stack

The framework is **[Laravel Rust](https://github.com/laravel/rust-framework)** (crate `laravel-rust`, imported as `laravel`). Plain Axum + sqlx was considered and rejected: Laravel Rust supplies routing, validation, auth, migrations, models, queues, cache and testing in one place.

- **`laravel-rust` 0.7** with the `database-postgres` feature, **Rust 1.99+**, edition 2024. The framework is pre-1.0, so pin the minor version and read its `docs/upgrade.md` before moving. Every crate in the workspace must use the same version, or their types don't match.
- **Postgres 18**, which the development container runs.
- Extra crates: `serde`, `serde_json`, `indexmap`, and `tokio` for tests. Don't add `sqlx`. Laravel is built on Axum and re-exports it as `laravel::axum`, so don't add Axum separately either.
- Laravel migrations are for the **fixed system schema only**. Admin-defined fields never run DDL.

| Need | Use |
|---|---|
| Routes and handlers | `src/routes/api.rs`, `src/http/handlers/` |
| Input validation | `#[laravel::input]` structs with `#[validate(...)]`, received as `Valid<T>`. Runtime-defined fields are validated by the field crate instead |
| Models and queries | `#[model]`, `create!`, `update!`, and `db::table` for queries built at runtime |
| Transactions | `db::transaction(async \|_\| ...)`. Queries on that connection inside the callback join it automatically |
| UUID v7 keys | `pub id: Uuid` (`laravel::str::Uuid`). `create!` generates a v7 |
| Dates and decimals | `laravel::time::Timestamp`, `laravel::numeric::Decimal` |
| Authentication | Session guard, or a `RequestGuard` service that reads `request.bearer_token()` for API tokens |
| Permissions | `#[policy]` implementations |
| Schema cache | `laravel::cache`, cleared in `db::after_commit` |
| Background work | `#[derive(Queueable)]` + `#[job]`, run by `laravel queue:work` |
| Tests | `#[laravel::test]` with `refresh_database()` |

What the framework doesn't provide, as of 0.4:
- **No soft-delete behaviour on models.** There is a `soft_deletes_tz()` column, but queries must exclude deleted rows themselves. Use one scope, such as `ContentItem::is_live()`, everywhere.
- **No Postgres `LISTEN/NOTIFY` API.** Use cache clearing and queued jobs.
- **No ready-made API-token package** that we found. Store a hash of each token, never the token.
- **No builder for partial indexes or range columns** that we found. Use raw SQL in the migration.

---

## 3. Workspace layout

```
multiweb-core/
  Cargo.toml                 (workspace)
  laravel-jsonb/             EXISTS: custom fields in a jsonb column, with definitions and filters
  laravel-eav/               EXISTS: typed custom fields, one text `value` per row
  crates/
    cms-fields/              EXTRA CRATE 1: field registry and revisions, on laravel-eav
    cms-documents/           EXTRA CRATE 2: JSONB documents, i18n, collections, on laravel-jsonb
  apps/
    cms-server/              Laravel Rust app: HTTP, auth, admin + content APIs
```

Dependency direction: `cms-server -> cms-documents -> cms-fields -> laravel-eav`. `laravel-jsonb` takes its field types and rules from `laravel-eav` too. `cms-fields` knows nothing about jsonb document shape or HTTP.

Create `cms-server` with `laravel new cms-server --rust`. The generated app includes an Inertia/React frontend, which a headless API doesn't need but an admin UI could use.

`cms-fields` and `cms-documents` are Laravel packages: each has a `ServiceProvider` that registers its own migrations with `app.migrations().add(migrations())`. `cms-server` owns the `users` migration and anything specific to the app. Laravel runs all of them together in filename order, so timestamps must put `users` before the tables that refer to it.

### Existing crates

Both store custom fields that aren't columns of the core table, with the same types, names and rules. They differ in how the data is stored and queried:

| | `laravel-eav` | `laravel-jsonb` |
|---|---|---|
| Storage | `<entity>_info`: a row per field, with a **text** `value` and its `field_type` | an `info` `jsonb` column on the entity |
| Type comes from | the row's `field_type` | the value's JSON type, and `custom_json_fields` when the field is defined |
| Cast | in Rust (`info()`), or by a generated query (`info_json()`, `numbers()`, filters) | once, when saving |
| Choose it when | comparing, sorting and filtering many entities by a field, or writing single fields often | reading whole records, where each person saves different details |
| Example | `product_info` | `users.info` |

Choose one per entity. `content_items` is the one exception, see 4.1.

Field names are normalised to snake case before saving. A name that belongs to a core column is refused. In `laravel-jsonb` a field without a definition is allowed and keeps the JSON type it was sent with. `laravel-eav` doesn't load definitions itself: call `Definition::accept` first.

Both are tested on Postgres 18 and need 16 or later. Known limits: no filters on list items in either, and no soft deletes, locales or revisions, which belong to the `cms-*` crates.

### Crate 1: `cms-fields` (registry and revisions)

Responsibilities:
- Field registry: bundles, field instances and enums, with a `laravel_eav::FieldType` and rules for each field. Types such as money, geolocation and URL are `object` values with a declared shape.
- `BundleSchema` / `FieldDef` loaded from registry tables, cached with `laravel::cache::remember` and cleared with `cache::forget` inside `db::after_commit`. With more than one server, use the `database` or `redis` store: the `memory` store belongs to one process, so the others would keep the old schema.
- Validation through `laravel_eav::Definition::accept`.
- Reading and writing through `laravel_eav::HasInfo`. Queries inside `db::transaction` join it automatically, so the caller opens the transaction.
- Revision snapshotting for field rows.

### Crate 2: `cms-documents` (JSONB layer)

Responsibilities:
- `ContentItem`, `ContentItemTranslation`, `ResolvedContent` structs.
- Assembling the `fields` jsonb **from the field rows** with `info_json()` (always a full rebuild, never an in-place patch).
- Integrity methods: `apply_fields`, schema-checked writes, rejection of unknown keys.
- Locale resolution and fallback chain (`LangCode`).
- Revision policy (`FieldOnly` vs `Document`) and `revision_events` coordination.
- Collection (virtual view) compiler: declarative JSON spec -> parameterised SQL.

---

## 4. Architecture decisions (settled)

### 4.1 Storage
1. **Core columns** on a few fixed entity tables (`users`, `content_items`, `media_items`, `roles`, `permissions`).
2. **Custom fields** in one of two forms per entity, see the table in section 3:
   - `users.info` is `jsonb`, through `laravel-jsonb`, and is the only copy.
   - `content_items` uses `content_item_info` rows, through `laravel-eav`, as the source of truth, queryable and revisioned.
3. **`content_items.fields` jsonb** = synchronously maintained read projection for API/GraphQL. Never written directly by callers; always rebuilt from the field rows inside the same transaction.

### 4.2 Field rows
One table per **entity type** that uses EAV, with a text `value`:

```sql
CREATE TABLE content_item_info (
    id               bigserial PRIMARY KEY,
    content_item_id  uuid NOT NULL REFERENCES content_items(id) ON DELETE CASCADE,
    field_name       varchar(64) NOT NULL,
    field_type       custom_data_type NOT NULL,
    value            text,
    created_at       timestamptz,
    updated_at       timestamptz,
    UNIQUE (content_item_id, field_name)      -- saving relies on this
);
-- plus an index on (field_name, {laravel_eav::NUMBER}) for number filters
```

Notes:
- The foreign key is real, so deletes cascade.
- A multi-value field is one row with a list type (`ints`, `strings`, `fks`...), which keeps its order.
- The rows hold source-language values. Translations live in `content_item_translations`, see 4.4.
- Sparse custom fields cost nothing for entities that lack them.

### 4.3 Revisions
Each `<entity>_info` table has one sibling revision table.
```sql
CREATE TABLE revision_events (
    id uuid PRIMARY KEY, ref_table varchar(100) NOT NULL, ref_id uuid NOT NULL,
    lang_code varchar(10),           -- NULL = source, set = translation
    note text, created_by uuid NOT NULL, created_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE content_item_info_revisions (
    id bigserial PRIMARY KEY,
    revision_id uuid NOT NULL REFERENCES revision_events(id),
    data_id bigint NOT NULL REFERENCES content_item_info(id) ON DELETE CASCADE,
    field_type custom_data_type NOT NULL, value text,
    created_at timestamptz NOT NULL DEFAULT now()
);
```
- Revision rows reference the data row via `data_id`; do not duplicate the owner or `field_name`. They do keep `field_type`, because a field's type can change.
- Every field-level revision shares a `revision_id` from `revision_events`.
- **Policy:** field edits always write field revisions (`FieldOnly`). A full-document jsonb snapshot (`content_item_revisions`, `content_item_translation_revisions`) is written only for `Document` events: publish/unpublish, workflow change, explicit "save revision", approval of a translation.
- Source and each translation have **independent** revision histories (a Spanish correction does not revise English).

### 4.4 Localisation
- `content_items.fields` holds source-language + non-translatable fields. Translated values live in `content_item_translations(ref_id, lang_code, fields jsonb, human_revised, approved, ai_model, source_hash, ...)`, unique on `(ref_id, lang_code)`.
- Monolingual installs simply never create translation rows.
- Locale registry: `locales(code, parent, is_default)` and explicit `locale_fallbacks(locale, fallback, priority)` (e.g. `es-MX -> es-ES -> es -> en`). Load chains from DB; the hard-coded `LangCode::fallback_chain()` is a dev default only.
- Translatability is configured per bundle and per field instance. Relevance by jurisdiction is a separate table (`content_locale_relevance`; no row = visible everywhere).
- Translation state: pending / ai / human / ai_reviewed / outdated. Source change recomputes `source_hash`; mismatching translations become outdated and unapproved.
- AI translation is always **async**; requests return fallback content immediately with flags `is_fallback`, `is_ai`, `is_reviewed`, `ai_pending`. The frontend decides what to show.
- **jsonb shape:** keep translations out of the shared namespace. Use an explicit `i18n` key if embedding, or the translations table. Do not mix langcodes and field names at the same level.

### 4.5 `content_items` core table
```sql
CREATE TABLE content_items (
    id uuid PRIMARY KEY,                -- UUID v7
    author_id uuid NOT NULL REFERENCES users(id),
    type varchar(128) NOT NULL,         -- bundle machine name
    alias varchar(512) NOT NULL,        -- readable slug
    title varchar(512) NOT NULL,        -- default title
    fields jsonb NOT NULL DEFAULT '{}',
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    deleted_at timestamptz              -- soft delete
);
CREATE INDEX ON content_items (type) WHERE deleted_at IS NULL;
CREATE INDEX ON content_items USING GIN (fields);
```
Rust: a `#[model]` with `pub id: Uuid` and `pub fields: Json<Map<String, Value>>` (`laravel::db::Json`). `type` is a Rust keyword, so map it with `#[column("type")] pub bundle: String`. In the migration, use `table.index("fields").algorithm("gin")` for the GIN index and raw SQL for the partial one. Never expose `ContentItem` directly; return a `ResolvedContent`.

### 4.6 Virtual collections ("views")
- Registry: `cms_collections(name, definition jsonb, is_materialised, refresh_policy)`; optional materialised store `cms_collection_documents(collection_id, entity_id, lang_code, document jsonb)` with GIN.
- `definition` is a **declarative spec** (root bundle, joins with `embed_as` + `cardinality`, typed fields, computed, filters, ordering). The Rust compiler generates parameterised SQL. **Never store or execute raw SQL from the admin.** Validate every identifier against the registry; bind all values.
- Refresh policies: on-demand, on-write (a queued rebuild job), scheduled (Laravel's scheduler). A job dispatched inside `db::transaction` is pushed only after the commit. Debounce the job with `#[job(debounce_for = .., max_wait = ..)]` and a `debounce_id` of the collection's id, so that a burst of writes causes one rebuild. Don't use `#[job(unique)]`: it ignores writes that arrive while a rebuild is running, which leaves the collection stale.
- Consumers see identical jsonb whether native or virtual.

### 4.7 Primary keys
UUID v7 for all entities (time-ordered, index-friendly). The owner's key in `*_info` tables has the same type. `create!` generates the key for a `Uuid` model; rows inserted with `db::table` need `laravel::str::uuid7()` or a `uuidv7()` column default. Make sure the app's `users` migration and model use `Uuid` too, rather than an auto-increment `id`.

---

## 5. Write path (reference algorithm)

All inside one `db::transaction`:
1. Load `BundleSchema` from cache.
2. Validate input against schema (reject unknown keys, non-translatable keys on translation writes).
3. Create `revision_events` row.
4. Snapshot the current field rows into `content_item_info_revisions`.
5. `save_info` for the new values (one upsert) and `remove_info` for the removed ones.
6. Rebuild `fields` with `info_json()` (full rebuild) and `UPDATE` the entity.
7. If `RevisionPolicy::Document`, insert a jsonb snapshot with the same `revision_id`.
8. Update `source_hash`, mark affected translations outdated.

Read path: `SELECT fields FROM content_items WHERE id = $1`, then merge translation fields and attach locale metadata. Filtering with `fields @> $1`; analytics and sorting use the field rows.

Example hybrid query: content sorted by a custom number, as `ContentItem::numbers("points")` builds it:
```sql
SELECT c.id, c.fields
FROM content_items c
JOIN content_item_info i ON i.content_item_id = c.id AND i.field_name = 'points'
ORDER BY (/* laravel_eav::NUMBER, which the index on (field_name, NUMBER) serves */);
```

---

## 6. Known pitfalls (corrections to earlier drafts)

- `serde_json::Value` has no `.keys()`; call `.as_object()` first.
- Never write `value::numeric` or `value::timestamptz` by hand: one bad row fails the whole query, and a datetime without an offset takes the session's time zone. The constants in `laravel-eav` guard against both.
- Scalar vs array: single-value fields serialise as scalars, multi-value as arrays. The **field's type** decides this (`int` or `ints`), never the number of values.
- The index on `(field_name, NUMBER)` is what makes number filters fast. `datetime` and `date` casts can't be indexed, so a heavily used date belongs in a core column, or in a `jsonb` field, where fixed-format text can be indexed.
- Collection compiler: whitelist field names and bundle names from the registry; never interpolate user strings into SQL.
- `jsonb` size: keep large rich text in its field row and include it in jsonb deliberately; TOAST handles large values but GIN indexes on huge documents get expensive.
- UUID v7: `uuidv7()` is native only in Postgres 18+. Deploying to an older version means generating every key in Rust.

---

## 7. Prototype build order

1. Workspace, `laravel new` for `cms-server`, Docker Compose for Postgres 18, the service providers and their migrations.
2. System tables: `users`, `roles`, `permissions`, `media_items`, `locales`, `locale_fallbacks`, registry tables (`cms_bundles`, `cms_fields`, `cms_field_instances`, `cms_enums`, `cms_enum_values`), `content_items`, `revision_events`.
3. `cms-fields`: schema loader + cache, validation with `Definition`, `content_item_info` with `HasInfo`, and its revision table.
4. `cms-documents`: assembly query, `apply_fields`, `ContentItem`/`ResolvedContent`, revision policy.
5. `cms-server`: admin endpoints (CRUD bundles/fields/enums), content endpoints (create/update/get/list/delete), minimal auth (session, or bearer tokens through a `RequestGuard`) and role checks with policies.
6. Locale layer: translations table, fallback resolution, `source_hash` invalidation.
7. One virtual collection end-to-end (use the courses/lessons/subjects/users_courses example below).
8. Integration tests with `#[laravel::test]` and `refresh_database()` against a real Postgres; no mocks for the DB. Each test runs in a transaction that is rolled back, on its own numbered copy of the test database, so the database user must be allowed to create databases.

Later (out of prototype scope): GraphQL (`async-graphql`), compound types (ranges, geolocation, money, address, url), materialised collections rebuilt by queued jobs, AI translation jobs, media pipeline, search.

---

## 8. Acceptance test scenario

Bundles: `subject`, `course`, `lesson`; plus `users_courses` as a relation record.
- `course`: `subject_id` (uuid relation), `name`, `description` (translatable text).
- `lesson`: `course_id` (uuid relation), `name`, `description`, `duration_mins` (integer), `meta` (json).
- `users_courses`: `user_id`, `course_id`, `status` (enum open/started/abandoned/completed), `points` (integer), `meta` (json), `started_at`, `ended_at`.

Virtual collection "user courses" should return, per user, documents shaped like:

```json
{
  "id": "...", "name": "Babylonian history", "description": "...",
  "started_at": "...", "ended_at": "...", "points": 34,
  "meta": {"attendance": 81, "interaction": 37, "coursework": 61, "plagiarism": 25},
  "subject": {"id": "...", "name": "History"},
  "lessons": [{"id": "...", "name": "...", "meta": {}, "description": "..."}]
}
```

Also verify: an analytic query (average points of users with `status = completed`, started after a given date) runs on the field rows, and that a Spanish-only correction creates revisions for `es` only.

---

## 9. Working agreements for the session

- Use Laravel Rust's own feature before writing one or adding a dependency. Ask before adding any dependency beyond those listed.
- Laravel Rust is new and changing. Check its documentation for the pinned version rather than assuming it matches PHP Laravel.
- Keep the DB-owned logic in SQL where it is simpler (aggregation, jsonb assembly); keep validation and orchestration in Rust.
- Prefer small, tested increments; run `cargo clippy` and `cargo test` per step.
- Do not hand-edit generated SQL from the collection compiler; fix the compiler.
- Record decisions that deviate from this document in `docs/decisions.md`.
