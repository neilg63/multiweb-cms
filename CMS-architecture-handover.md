# CMS architecture: Laravel Rust + Postgres (jsonb)

Design notes for an open-source application/content management system meant to compete with Drupal and WordPress: Field API, Views, revisions and moderation, multilingual and jurisdiction-aware content, a media library, GraphQL and REST out of the box, and SSR frontends (Next.js / Nuxt starter packs).

This file is the hand-off from the design phase to implementation. It records decisions made so far, the reasons for them, and what is still open. It supersedes the earlier `cms_schema_jsonb_design.md`.

> **Using this in Claude Code:** save as `docs/architecture.md` and add `@docs/architecture.md` to the project's `CLAUDE.md` so every session loads it. Treat the decisions as settled unless the user reopens them. Anything marked **Verify** depends on Laravel Rust beta APIs that may have changed: check the installed version's docs before coding against them.

---

## 1. Stack and status

| Layer | Choice | Notes |
|---|---|---|
| Framework | **Laravel Rust** (first-party Laravel framework, Axum + Tokio) | In beta (0.x docs) as of Dec 2026. Build against the beta, move to the first GA, then track stable releases. |
| Database | **PostgreSQL** | Fixed structural columns + `jsonb` for field data. Extensions: `ltree`, `citext`. Optional `pgvector`, `pg_trgm`. |
| GraphQL | `async-graphql` with feature `dynamic-schema` | Schema generated at runtime from the field registry. No official Laravel Rust GraphQL package exists. |
| OpenAPI | `utoipa` `OpenApiBuilder` (latest 6.x) | Spec built programmatically at runtime. `utoipa-swagger-ui` or a static Redoc/Scalar page. |
| Search | Laravel Rust search (`SEARCH_ENGINE=meilisearch`) | Meilisearch runs as a separate HTTP service. |
| Vectors | `pgvector` first; Qdrant as an optional adapter for large sites | |
| Realtime | Laravel Rust broadcasting (Reverb, Pusher protocol, Echo clients) | Built-in server is single-process; see §13. |
| Frontend | Next.js and Nuxt starter packs with themes | Typed clients generated from the GraphQL schema / OpenAPI spec. |

Rejected, with reasons (do not reopen without the user):

- **SurrealDB:** embedding SurrealDB + SurrealKV added ~64 MB to a basic binary. Graph traversal was attractive, but `ltree` and side tables cover the needs, and Postgres is easier to host and operate.
- **Loco.rs:** superseded by Laravel Rust, which ships search, queues, broadcasting and packages first-party.
- **Pure EAV tables per field:** replaced by jsonb + registry + targeted indexes / materialized views.

---

## 2. Principles

1. **Structural columns only for what every row has and the kernel queries directly.** Everything else is sparse: `attrs jsonb` validated against the field registry, or a related table. Most attributes are empty for most rows; don't make columns for them. (Hard-won lesson from large Drupal projects.)
2. **The entity holds the authoritative value; side tables exist for reverse lookups.** A reference lives in the referencing entity's `attrs`. When something must be queried *the other way* (what is tagged X, where is this image used, what falls under this licence), the kernel maintains an index table in the same transaction.
3. **One registry drives everything:** validation and casting, admin forms, the Views compiler, search indexing, GraphQL types, OpenAPI schemas, and documentation.
4. **Behaviour attaches to field semantics, not column names** (§4.3). The kernel finds "the licence expiry field" by its semantic tag, whatever the admin called it.
5. **Power users configure; developers extend.** Bundles, fields, views, workflows, rules, API operations and webhooks are data, editable in the admin and exportable to files. Code is only needed for new entity types, field types or integrations.
6. **Packages depend on `cms-kernel`, not directly on Laravel Rust,** wherever possible. Beta-to-GA breaking changes are absorbed in one adapter layer.
7. **Not everything is a fieldable entity.** High-volume append-only data (chat messages, logs, analytics events) gets lean dedicated tables.

---

## 3. Conventions

- Table and column names: `snake_case`. Timestamps: `timestamptz`, `created_at` / `updated_at` (default `now()`), soft delete via `deleted_at`.
- Every jsonb column is `jsonb not null default '{}'` (or `'[]'`). Never allow both SQL `null` and `{}` to mean "empty".
- One name for field data: `attrs`. (`media_files.attributes` is the exception, see §8, because it holds extracted technical metadata, not registry fields.)
- **Datetimes in jsonb are normalised on write** to UTC ISO 8601 with fixed millisecond precision: `2027-01-15T15:00:00.000Z`. Index and compare them as text; lexical order equals chronological order. Do **not** write index expressions like `((attrs->>'x')::timestamptz)`: Postgres rejects them because the cast depends on the session timezone and isn't immutable.
- Money: integer minor units plus ISO currency code, as a compound field type.
- Rich text: a structured document (Tiptap/ProseMirror-style JSON), never raw HTML. Embedded media nodes reference a `usage_id` (§8.3).
- Public API names (`api_name`) are stable and explicitly stored; never derived from labels at request time.
- Polymorphic references use `(entity_table, entity_id)` pairs. `entity_table` is the registered entity type's table name.

---

## 4. Field API

### 4.1 Field definitions

`custom_fields` comes from the user's earlier project and is kept as designed, with two additions: a unique name and a `semantic` tag.

```sql
-- Proposed enums. If the earlier project already defines these, use its definitions instead.
create type custom_data_type as enum (
  'text', 'long_text', 'rich_text', 'integer', 'decimal', 'boolean',
  'date', 'datetime', 'duration', 'email', 'url',
  'select', 'multi_select',
  'reference', 'media_reference', 'term_reference',
  'geo_point', 'address', 'money', 'json'
);
-- custom_data_mode: bring over from the earlier project. Assumed to describe the input
-- widget/mode (e.g. input, textarea, select, radio, checkbox). Confirm with the user.

create table custom_fields
(
    id          serial primary key,
    name        varchar(64) not null,
    datatype    custom_data_type not null,
    label       varchar(256),
    options     jsonb not null default '{}',   -- choices, constraints, type-specific settings
    mode        custom_data_mode,
    "order"     integer,
    description text,
    unit        varchar(32),
    format      varchar(512),
    semantic    varchar(64),                   -- see 4.3
    created_at  timestamptz not null default now(),
    updated_at  timestamptz not null default now(),
    deleted_at  timestamptz
);
create unique index on custom_fields (name) where deleted_at is null;
```

### 4.2 Attaching fields to entity types and bundles

```sql
create table bundles
(
    id           serial primary key,
    entity_table varchar(64)  not null,
    machine_name varchar(64)  not null,
    label        varchar(256) not null,
    description  text,
    api_name     varchar(64)  not null,       -- stable public name, e.g. 'Event'
    api_exposed  boolean      not null default false,
    settings     jsonb        not null default '{}',
    created_at   timestamptz  not null default now(),
    updated_at   timestamptz  not null default now(),
    deleted_at   timestamptz,
    unique (entity_table, machine_name),
    unique (entity_table, api_name)
);

create table custom_fields_entity_config
(
    id                 serial primary key,
    custom_field_id    integer     not null references custom_fields (id),
    entity_table       varchar(64) not null,
    bundle             varchar(64),           -- null = every bundle of entity_table
    required           boolean,               -- overrides custom_fields.mode default when set
    cardinality        integer     not null default 1,   -- -1 = unlimited
    translatable       boolean     not null default false,
    variant_fallback   varchar(16) not null default 'chain' check (variant_fallback in ('chain','none')),
    default_value      jsonb,
    "order"            integer,
    visible            boolean     not null default true,
    options            jsonb       not null default '{}', -- per-attachment settings, e.g. media slot overrides
    api_name           varchar(64),           -- defaults to camelCase(custom_fields.name)
    api_read           boolean     not null default true,
    api_write          boolean     not null default false,
    deprecated_at      timestamptz,
    deprecation_reason text,
    created_at         timestamptz not null default now(),
    updated_at         timestamptz not null default now(),
    deleted_at         timestamptz,
    unique (custom_field_id, entity_table, bundle)
);
create index on custom_fields_entity_config (entity_table, bundle) where deleted_at is null;
```

A field is defined once and attached to any number of (entity type, bundle) pairs, each with its own overrides.

### 4.3 Field semantics

`custom_fields.semantic` tells the kernel what a field *means*, so kernel behaviours work without dedicated columns and switch on only for bundles that have such a field.

| Semantic | Kernel behaviour |
|---|---|
| `media.focal_point` | Crop centre for image derivatives |
| `media.credit` | Rendered credit line |
| `rights.expires_at` | Scheduled expiry check, editor warnings, fallback rendering |
| `rights.territories` | Filter by the request's jurisdiction during variant resolution |
| `geo.point` | Geo indexing (Meilisearch `_geo`, materialized views) |
| `commerce.weight`, … | Registered by packages |

Packages may register semantics of their own through the kernel.

### 4.4 Registry, cache and cast pipeline

On boot, and on change (Postgres `LISTEN/NOTIFY`, debounced), load `custom_fields` joined with `custom_fields_entity_config` and `bundles` into an in-memory registry keyed by `(entity_table, bundle)`, holding ordered field descriptors. Swap it in atomically (`ArcSwap`).

The registry is used for:

- **Writes:** validate and cast incoming jsonb against each field's datatype, options and format; normalise datetimes; reject unknown or malformed fields; apply defaults. This happens in the application layer; the database schema stays generic.
- **Reads:** typed access for the Views compiler, search projection and API resolvers.
- **Admin forms:** label, unit, format, order, required, widget mode.

Field types are a trait (`FieldType`: validate, cast, default formatter, widget schema, GraphQL/OpenAPI type mapping). Built-in types implement it; packages register more.

### 4.5 Querying field data

- Blanket `gin (attrs jsonb_path_ops)` index per fieldable table for containment queries (`attrs @> '{"featured": true}'`).
- Partial expression indexes for hot paths, limited to the rows that have the field:

```sql
create index sections_event_start
  on sections ((attrs->>'start_time'))
  where bundle = 'event' and attrs ? 'start_time';
```

- **Materialized views** for heavy or high-traffic Views: promote selected jsonb paths to typed columns, index them, refresh `concurrently` on a schedule or via a debounced `pg_notify` from write triggers. Never refresh synchronously on every write.

---

## 5. Core entities

Every fieldable table follows this shape:

```sql
id          bigserial primary key
bundle      varchar(64) not null
status      varchar(32) not null default 'draft'
attrs       jsonb not null default '{}'
created_at  timestamptz not null default now()
updated_at  timestamptz not null default now()
deleted_at  timestamptz
```

### 5.1 Users, profiles, roles, permissions, authentication

```sql
create extension if not exists citext;

create table users (
  id            bigserial primary key,
  email         citext unique not null,
  password_hash text,
  status        varchar(32) not null default 'active',
  attrs         jsonb not null default '{}',
  created_at    timestamptz not null default now(),
  updated_at    timestamptz not null default now(),
  deleted_at    timestamptz
);

create table profiles (                 -- a user may have many profiles in different contexts
  id         bigserial primary key,
  user_id    bigint not null references users(id),
  bundle     varchar(64) not null,       -- 'public' | 'staff' | 'vendor' | ...
  label      varchar(256),
  attrs      jsonb not null default '{}',
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  deleted_at timestamptz
);

create table roles (
  id           serial primary key,
  machine_name varchar(64) unique not null,
  label        varchar(256) not null,
  attrs        jsonb not null default '{}'
);

create table permissions (              -- admin-defined and package-registered
  id           serial primary key,
  machine_name varchar(128) unique not null,
  label        varchar(256) not null,
  module       varchar(64)
);

create table role_permissions (
  role_id       integer references roles(id),
  permission_id integer references permissions(id),
  primary key (role_id, permission_id)
);

create table user_roles (
  user_id bigint  references users(id),
  role_id integer references roles(id),
  primary key (user_id, role_id)
);

create table user_permission_overrides (  -- false = explicit revoke even if a role grants it
  user_id        bigint  references users(id),
  permission_id  integer references permissions(id),
  grant_override boolean not null,
  primary key (user_id, permission_id)
);

create table auth_identities (
  id               bigserial primary key,
  user_id          bigint not null references users(id),
  provider         varchar(64)  not null,   -- 'local' | 'google' | 'saml' | 'ldap' | 'oidc:acme'
  provider_subject varchar(256) not null,
  mfa_methods      jsonb not null default '[]',
  attrs            jsonb not null default '{}',
  created_at       timestamptz not null default now(),
  unique (provider, provider_subject)
);
```

- MFA supported out of the box (TOTP and WebAuthn at minimum).
- Authentication providers (social, LDAP, SAML, OIDC, admin-added) are pluggable through the kernel's own `AuthProvider` trait, plus an API and webhooks for external providers. **Verify:** per the 0.x docs, Laravel Rust packages cannot register auth guards, so this layer sits in the kernel on top of Laravel Rust's auth.
- **Scoped permissions** (roles held within a group, organisation, team or channel) are a kernel feature, needed by forum, CRM and chat. Design the table when the first package needs it; keep the permission check API scope-aware from the start.

### 5.2 Pages, sections, placements

A **page** is a routed container: path, title, SEO, menu links. It is not fieldable for content, but can pass context (styling, layout) to its sections.
A **section** is a fieldable content item. Whether it is page-bound (paragraph-like) or reusable (library/node-like) is decided by the **placement**, not by the section type.

```sql
create table pages (
  id         bigserial primary key,
  path       varchar(512) unique not null,
  title      varchar(256) not null,
  status     varchar(32) not null default 'draft',
  seo        jsonb not null default '{}',   -- sparse: title override, meta description, og image usage...
  attrs      jsonb not null default '{}',   -- description and page-level context fields
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  deleted_at timestamptz
);

create table sections (
  id         bigserial primary key,
  bundle     varchar(64) not null,          -- 'hero' | 'testimonial' | 'event' | ...
  status     varchar(32) not null default 'draft',
  owner_id   bigint references users(id),
  attrs      jsonb not null default '{}',
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  deleted_at timestamptz
);

create table placements (
  id           bigserial primary key,
  parent_table varchar(64) not null check (parent_table in ('pages','sections')),
  parent_id    bigint not null,
  region       varchar(64) not null default 'main',
  weight       integer not null default 0,
  ownership    varchar(16) not null check (ownership in ('inline','ref')),
  target_type  varchar(16) not null check (target_type in ('section','view','link')),
  target_id    bigint,                      -- section or view id; null for links
  target_data  jsonb not null default '{}', -- link uri, view arguments
  context      jsonb not null default '{}'  -- page-specific styling/visibility overrides
);
create index on placements (parent_table, parent_id, region, weight);
create index on placements (target_type, target_id);   -- "where is this section used?"
```

- `ownership = 'inline'`: the placement owns the section (deleted with it, never shown in the library).
- `ownership = 'ref'`: the placement points at a shared, independently edited section.
- Nested subsections are placements whose parent is a section.
- A placement targeting a View embeds a live listing in the page.

### 5.3 Trees: menus and hierarchical categories

Hierarchical category trees are **not** taxonomy. They're a structural primitive, like menus, used to organise anything: files, user groups, organisations, content, products.

```sql
create extension if not exists ltree;

create table trees (
  id           serial primary key,
  machine_name varchar(64) unique not null,
  label        varchar(256) not null,
  purpose      varchar(32) not null default 'category',  -- 'menu' | 'category' | 'media_library' | ...
  fieldable    boolean not null default false
);

create table tree_nodes (
  id            bigserial primary key,
  tree_id       integer not null references trees(id),
  parent_id     bigint references tree_nodes(id),
  path          ltree not null,
  weight        integer not null default 0,
  label         varchar(256) not null,
  target        jsonb not null default '{}',   -- menus: {"type":"page"|"link"|"view"|"entity", ...}
  own_count     jsonb not null default '{}',   -- {"media_items": 12, "organisations": 3}
  subtree_count jsonb not null default '{}',
  attrs         jsonb not null default '{}',   -- only used when trees.fieldable
  created_at    timestamptz not null default now(),
  updated_at    timestamptz not null default now()
);
create index on tree_nodes using gist (path);
create index on tree_nodes (tree_id, parent_id);

create table categorizations (
  entity_table varchar(64) not null,
  entity_id    bigint not null,
  node_id      bigint not null references tree_nodes(id),
  primary key (entity_table, entity_id, node_id)
);
create index on categorizations (node_id);
```

- Counts are maintained incrementally: inserting or deleting a categorization updates `own_count` on its node and `subtree_count` on every ancestor (found via `path`) in the same transaction. Pages showing counts never run live `count(*)`.
- Menu items and category nodes can show rich content: their own fields (when the tree is fieldable), a View bound to the node through a **contextual filter** (e.g. "latest items in this category"), and the counts above.
- If multi-parent nodes are ever needed, add a closure table; until then a strict tree plus many-to-many categorization is enough.

### 5.4 Taxonomy

Vocabularies with fieldable terms, separate from category trees. Terms are an entity type (bundle = vocabulary). Tagging is a `term_reference` field in the tagged entity's `attrs`, mirrored into an index table for reverse lookups (same pattern as `categorizations`).

### 5.5 Content variants: language × jurisdiction × rendition

One mechanism covers translation, jurisdiction-targeted content, and multiple editorially distinct renditions (full, abridged, summary, teaser, admin-defined others):

```sql
create table content_variants (
  id           bigserial primary key,
  entity_table varchar(64) not null,
  entity_id    bigint not null,
  language     varchar(16) not null default 'und',
  jurisdiction varchar(16) not null default 'default',
  rendition    varchar(32) not null default 'full',
  status       varchar(32) not null default 'draft',
  attrs        jsonb not null default '{}',   -- translatable/variant-specific fields only
  created_at   timestamptz not null default now(),
  updated_at   timestamptz not null default now(),
  unique (entity_table, entity_id, language, jurisdiction, rendition)
);
```

- Fields with `translatable = true` live in variant `attrs`; others stay on the base entity.
- Each axis has a configurable fallback chain (e.g. `fr-CA → fr → default`, `FR → EU → default`, `summary → full`). Per field, `variant_fallback = 'none'` stops fallback (e.g. captions).
- **Renditions vs display modes:** renditions are separately authored content. Display modes (§7) are render-time presentations of whichever rendition was chosen. Both exist.

### 5.6 Revisions and moderation

```sql
create table revisions (
  id               bigserial primary key,
  entity_table     varchar(64) not null,
  entity_id        bigint not null,
  variant_id       bigint references content_variants(id),
  snapshot         jsonb not null,           -- full copy of structural values + attrs
  moderation_state varchar(32) not null,
  author_id        bigint references users(id),
  is_default       boolean not null default false,
  created_at       timestamptz not null default now()
);
create index on revisions (entity_table, entity_id, variant_id, created_at desc);
```

- Full snapshots rather than diffs: storage is cheap, and history and diff views are simpler.
- Moderation states and transitions are configured per bundle on a kernel workflow engine. The same engine serves orders, deals, quiz attempts and forum moderation.

---

## 6. Views

Admin-configured listings, as in Drupal Views.

```sql
create table views (
  id           bigserial primary key,
  machine_name varchar(64) unique not null,
  label        varchar(256) not null,
  entity_table varchar(64) not null,
  bundle       varchar(64),
  definition   jsonb not null,   -- filters, sorts, relationships, exposed filters, contextual args, pagination
  created_at   timestamptz not null default now(),
  updated_at   timestamptz not null default now()
);
```

- The **Views compiler** turns a definition into parameterised SQL. Structural fields map to columns; custom fields map to jsonb expressions using the registry's types. **Decide in the first session:** use Laravel Rust's query builder if it supports dynamic expressions safely; otherwise `sea-query` + `sqlx` for the dynamic parts. Never build SQL by string concatenation.
- **Contextual filters:** arguments bound automatically from context (current page, node, subtree, user, language), so a View in a menu node or category page scopes itself.
- Views marked high-traffic can be promoted to a generated materialized view (§4.5).
- Views can be placed in sections (§5.2), bound to tree nodes (§5.3), and exposed as API operations (§10).

---

## 7. Display modes

Per-bundle named presentations (`full`, `teaser`, `card`, `search_result`, admin-defined) that select fields and formatters, e.g. image → derivative style `thumb_320`, body → trimmed to 200 characters. They decide *how* a rendition is shown, not *what* was written.

```sql
create table display_modes (
  id           serial primary key,
  entity_table varchar(64) not null,
  bundle       varchar(64) not null,
  mode         varchar(64) not null,
  fields       jsonb not null default '[]',   -- [{field, formatter, settings}], media output mappings (§8.4)
  unique (entity_table, bundle, mode)
);
```

---

## 8. Media

Media is shared across every entity type: pages, sections, products, profiles, tree nodes, forum posts, chat. It needs a reusable library, per-context use, and safe reverse lookups.

### 8.1 Assets and files

The asset (`media_items`) is the stable id that everything references. Physical files (`media_files`) hold versions, derivatives and related tracks. Replacing a file adds a version; every usage shows it immediately.

```sql
create table media_items (            -- the asset: the stable id everything references
  id         bigserial primary key,
  uuid       uuid unique not null default gen_random_uuid(),
  bundle     varchar(64) not null,    -- image | video | audio | document | remote_video | embed
  source     varchar(64) not null,    -- 'local' | 'oembed' | 'dam:cloudinary' | ...
  owner_id   bigint references users(id),
  title      varchar(256),            -- the one core text field; translatable via content_variants
  status     varchar(32) not null default 'active',
  attrs      jsonb not null default '{}',   -- sparse, bundle-specific registry fields
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  deleted_at timestamptz
);

create table media_files (            -- physical files: versions, derivatives, related tracks
  id            bigserial primary key,
  media_item_id bigint not null references media_items(id),
  version       integer not null,
  role          varchar(16) not null
                check (role in ('original','derivative','poster','transcript','caption_track')),
  style         varchar(64),          -- derivative recipe, e.g. 'w1200_16x9'
  storage       varchar(32) not null, -- 's3' | 'local' | 'remote'
  uri           text not null,
  original_name varchar(512),
  mime          varchar(128),
  size          bigint,
  attributes    jsonb not null default '{}',  -- extracted technical metadata (dimensions, duration, codec, EXIF...)
  checksum      char(64),             -- sha256: exact duplicates at upload
  phash         bigint,               -- perceptual hash: near-duplicate images
  is_current    boolean not null default true,
  created_at    timestamptz not null default now()
);
create index on media_files (media_item_id, role, is_current);
create index on media_files (checksum);
```

Rules (from the user's experience with large Drupal sites):

- **Most attributes are empty for most items.** Credits, licence data, focal points and the like are sparse `attrs` fields or related tables, never columns.
- **`title` is the only core text.** Alt, title and caption are not separate editor inputs on the asset; editors confuse them and end up copying the same text into all three.
- `media_files.attributes` is technical metadata written by extractors, not registry fields. Each extractor declares the keys it produces so the library can filter on them (e.g. "images wider than 2000 px").
- Usage counts are derived from `media_usages` (§8.3), not stored on the asset.

### 8.2 Rights

Two shapes:

- **Per item:** sparse `attrs` fields tagged `rights.expires_at`, `rights.territories`, `media.credit`.
- **Shared agreements** (one licence covering many items, Creative Commons statements):

```sql
create table rights_statements (
  id         bigserial primary key,
  bundle     varchar(64) not null,       -- 'agency_licence' | 'creative_commons' | 'in_house' ...
  label      varchar(256) not null,
  attrs      jsonb not null default '{}', -- holder, terms, expiry, territories
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table entity_rights (              -- any entity type, not only media
  entity_table        varchar(64) not null,
  entity_id           bigint not null,
  rights_statement_id bigint not null references rights_statements(id),
  primary key (entity_table, entity_id, rights_statement_id)
);
create index on entity_rights (rights_statement_id);
```

### 8.3 Usages

A usage is a small value inside the parent's media field, **not** a wrapper entity (avoid Drupal's paragraph-around-media pattern and its clunky forms). Overrides are sparse and optional:

```json
"images": [
  { "usage_id": "7c1e…", "item": 4821, "title": "Opening night", "caption": "The cast after the premiere" },
  { "usage_id": "9a02…", "item": 5110 }
]
```

- `usage_id` is system-assigned and hidden from editors. It's used by the index and by inline embeds in rich text.
- Usages live in the parent entity's (or variant's) `attrs`, so revisions and translations capture them automatically. Translating an article translates its captions in the same form.
- The kernel maintains a reverse-lookup index in the same transaction as every save:

```sql
create table media_usages (
  usage_id       uuid primary key,
  media_item_id  bigint not null references media_items(id),
  entity_table   varchar(64) not null,
  entity_id      bigint not null,
  variant_id     bigint references content_variants(id),  -- null = shared by all variants
  revision_state varchar(16) not null check (revision_state in ('latest','published')),
  slot           varchar(64) not null,   -- field api_name, 'body:inline', 'seo:og_image'
  role           varchar(32) not null,   -- hero | gallery | inline | download | background | attachment
  weight         integer not null default 0
);
create index on media_usages (media_item_id);
create index on media_usages (entity_table, entity_id);
```

- Deleting an asset used only in drafts warns; deleting one used in published content is blocked, with a "replace with…" flow.
- Curated sets reused as a unit (brand gallery, press kit) are a `media_collections` entity type whose `attrs` holds ordered usages.
- A usage may optionally pin a file version (legal/audit documents); otherwise it follows `is_current`.

### 8.4 Output mapping

What ends up in which HTML attribute is decided by the media field's output configuration (per display mode / slot), not by editors. Defaults:

```yaml
image:
  alt:        item.title       # "" when the slot or usage is decorative
  title:      usage.title      # omitted if empty
  figcaption: usage.caption    # omitted if empty
iframe_embed:
  title:      item.title       # iframe title for screen readers
video_audio:
  aria-label: item.title
document:
  link_text:  usage.title ?? item.title   # plus file type and size from media_files.attributes
```

Renderer rules:

- Decorative slots (backgrounds) and decorative usages get `alt=""`.
- If a caption exactly matches the alt text, don't output the same text twice.
- Every layer is optional and falls through: asset → variant translation → usage override → render context (display mode + placement context choose the image style; the derivative is cut around the `media.focal_point` field if present) → rights check (expired or out-of-territory → fallback and editor flag).

### 8.5 Editing UX

- A media field's `custom_fields_entity_config.options` declares what each slot allows:
  `{"bundles": ["image"], "cardinality": -1, "overrides": ["title","caption"], "decorative": false}`.
  An override input appears only where the output will use it. A hero slot may allow none.
- Override inputs show the inherited value as greyed placeholder text, so editors see what will render without retyping it.
- Upload flow flags filename-style titles (`IMG_2034.jpg`) and asks for a real title (optionally suggested from the image). A saved View lists missing or filename-style titles as an accessibility queue.

### 8.6 Library features

- Folders: a tree with `purpose = 'media_library'`; plus taxonomy tags.
- Search: Meilisearch over title, tags, extracted metadata, optional AI descriptions; pgvector for "find similar".
- Duplicates: checksum (exact) and perceptual hash (near) at upload, offering "use the existing one?".
- Filters: bundle, rights status, expiring soon, unused, uploader.
- Bulk actions: retag, move, replace everywhere (rewriting affected `attrs` and index rows together), purge unused.
- Sources: a `MediaSource` trait (local upload, oEmbed, remote URL, external asset libraries). Video transcoding (HLS + poster) as a background job or via a provider adapter.
- Derivatives: generated on demand at signed URLs (no arbitrary resizing), content-hashed for permanent CDN caching. `ResponsiveImage` gives `src`, `srcset`, `sizes`, `width`, `height` for `next/image` / Nuxt Image custom loaders.

---

## 9. Search

- Laravel Rust search with `SEARCH_ENGINE=meilisearch` and `MEILISEARCH_HOST` (Meilisearch runs as its own service). Indexing via `search:index` / `search:import`; set `SEARCH_QUEUE` so syncs run as queued jobs. **Verify** names against the installed version.
- Don't use `#[search]` field macros for dynamic entities: fields are defined at runtime. Implement `Searchable` (or the engine trait) by hand, projecting the fields the registry marks searchable, filterable or sortable.
- **Index per content variant**, not per base entity, with `language`, `jurisdiction`, `bundle`, `status` and category/tag ids as filterable attributes. `geo.point` fields map to Meilisearch `_geo`.
- Reindex is triggered at the same point a revision is written, including unpublish and delete.
- Postgres remains the source of truth. Meilisearch serves the search box and autocomplete; Views run on Postgres.

**Field catalogue autocomplete** (e.g. "length" → `length_m` for cables, `duration_secs` for tunes; "speed" → 0–60 acceleration for vehicles):

- A separate index of attribute definitions, one document per `custom_fields_entity_config` row, with label, description, unit, aliases, applicable bundles (including ancestor categories) and usage count.
- Global aliases on the field definition; context-specific aliases on the attachment. Meilisearch synonyms are index-wide, so context comes from filtering by bundle, not from synonyms.
- Keyword + prefix + typo search while typing; hybrid (semantic) search after a pause or when keyword results are thin.
- Learning loop in the app: log `(query, bundle, chosen field)` and propose frequent pairs as aliases for review.

Qdrant: optional adapter for large vector workloads (related content, recommendations, deduplication, retrieval for AI features). No typo tolerance or autocomplete, so not for the search box. Start with pgvector.

---

## 10. APIs: GraphQL and REST

### 10.1 Generation

- Both APIs are generated from the registry at runtime and hot-swapped when config changes:

```rust
let schema  = GraphqlCompiler::new(&registry, &packages).build()?;  // async_graphql::dynamic
let openapi = OpenApiCompiler::new(&registry, &packages).build();  // utoipa OpenApiBuilder
let version = ApiSchemaVersion::record(&sdl, &openapi, &previous)?; // diff, breaking changes
api_state.store(Arc::new(ApiState { schema, openapi, version }));  // ArcSwap
```

- Each bundle → an object type implementing its entity type's interface and `Entity`. Field datatypes map to GraphQL types (select → generated enum, reference → target type or union, media_reference → `MediaUsage`). Required → non-null; cardinality > 1 → list.
- `language`, `jurisdiction`, `rendition` are arguments or request context; the server applies fallback chains.
- Exposed Views → root query fields with typed arguments and cursor pagination.
- Per-bundle create/update/delete mutations; workflow transitions as mutations.
- REST: `/api/v1/{entity}/{bundle}`, `/api/v1/views/{name}`, plus REST-exposed operations. GraphQL and REST are thin layers over one internal entity service (validation, permissions, variant resolution happen once).
- Compiled packages add types through a kernel hook into the same dynamic builder.

### 10.2 Admin-defined operations and schema versions

```sql
create table api_operations (
  id             serial primary key,
  name           varchar(64) unique not null,
  kind           varchar(16) not null check (kind in ('query','mutation','subscription')),
  source_type    varchar(32) not null,          -- 'view' | 'workflow_transition' | 'action' | 'plugin'
  source_ref     jsonb not null,                -- e.g. {"view_id": 42}
  arguments      jsonb not null default '[]',
  permission     varchar(128),
  expose_graphql boolean not null default true,
  expose_rest    boolean not null default true,
  cache_policy   jsonb,
  rate_limit     jsonb,
  description    text,
  deprecated_at  timestamptz
);

create table api_schema_versions (
  id               serial primary key,
  hash             char(64) unique not null,
  graphql_sdl      text  not null,
  openapi          jsonb not null,
  breaking_changes jsonb,
  created_at       timestamptz not null default now()
);
```

### 10.3 Stability and documentation

- Stable `api_name`s; removed fields stay as `@deprecated` (returning null) for a grace period.
- Every config change produces a schema version, diffed against the previous one. The admin shows an API changelog and warns about breaking changes before publishing.
- Live docs: GraphiQL (self-served), `/openapi.json` with Swagger UI / Redoc / Scalar. Descriptions come from the registry. Example queries generated per bundle and exposed View.
- Frontend starters generate typed clients (GraphQL Code Generator, openapi-typescript) in CI when the schema version changes.

### 10.4 Safeguards

- Per-request batching loader for references and media (no N+1).
- Depth and complexity limits per role. **Verify** they apply to async-graphql dynamic schemas; otherwise add a validation pass.
- Persisted-query allowlist for public frontends; GET by hash so CDNs and Next.js can cache; responses tagged with entity ids for targeted purges.
- `api_read` / `api_write` per field attachment, plus per-request permission checks.

Community crates (`laravel-lighthouse`, `laravel-graphiql`, `laravel-openapi`, …) are unofficial 0.x and either build-time or SDL-file based. Don't depend on them.

---

## 11. Packages and extension

Laravel Rust packages are Cargo crates with a `ServiceProvider`, registered explicitly in `src/app.rs` via `with_providers`; migrations run with the app's; assets are embedded; the app deploys as one binary. No runtime loading. **Verify** against the installed version.

Extension tiers:

1. **No-code configuration:** bundles, fields, Views, workflows, rules, notifications, webhooks, API operations, themes. Stored in the database, exportable/importable as YAML/JSON (config management). A rules engine with a JSON condition language (JSONLogic-style) is reused for quiz branching, promotions, shipping rules, field visibility and CRM automations.
2. **Sandboxed WASM plugins** (`wasmtime`, narrow typed interfaces, declared capabilities): field validators/formatters, question marking, shipping calculators, workflow actions, niche gateway adapters. Installable through the admin without a rebuild. Cannot add tables or routes.
3. **Compiled packages:** new entity types, tables, routes, channels, drivers. Official packages are compiled into the release build behind default Cargo features and enabled at runtime via a `packages` table (their migrations always run; uninstall is an explicit purge). Contrib compiled packages use a custom-build tool (`cms build --with …`), in the style of Caddy's `xcaddy`.
4. **Remote apps:** any language, via the APIs and webhooks.

Kernel package contract (sketch):

```rust
pub trait CmsPackage {
    fn manifest(&self) -> PackageManifest;          // id, version, kernel_api range, depends_on, bridges
    fn entity_types(&self) -> Vec<EntityTypeDef>;   // table + capabilities: fieldable, revisionable,
                                                    // translatable, searchable, categorizable
    fn field_types(&self) -> Vec<Box<dyn FieldType>>;
    fn semantics(&self) -> Vec<SemanticDef>;
    fn permissions(&self) -> Vec<PermissionDef>;
    fn workflows(&self) -> Vec<WorkflowDef>;
    fn view_handlers(&self) -> Vec<Box<dyn ViewHandler>>;
    fn channels(&self) -> Vec<ChannelDef>;
    fn admin_extensions(&self) -> Vec<AdminExtension>;
}
```

Registering an entity type gives it fields, revisions, variants, categorization, Views, search, API exposure and admin CRUD from the kernel. The admin is schema-driven; packages ship custom admin components only for specialised screens. Each official package ships companion npm packages for the Next and Nuxt starters.

Kernel services packages rely on: workflow engine, scoped permissions, notifications (in-app, email, push, realtime), rules engine, webhooks (out + verified in), jobs/scheduler, audit log, GDPR export/erase hooks per entity type, Money/Address/Duration field types.

Cross-package integration uses small **bridge packages** (e.g. `crm-commerce`), not hard dependencies.

---

## 12. Official packages (later phases)

Summaries of decisions so far; detailed design happens when each is started.

- **E-commerce:** products (bundles, fieldable), variants/SKUs, price lists, carts, orders, line items, payments, refunds, shipments, stock per location, promotions, tax rules. Line items snapshot title/attributes/price at purchase. `PaymentGateway` and `ShippingProvider` traits, one crate per provider, selected in config files; credentials in env/secret store. Hosted payment fields only (minimal PCI scope). Raw webhook events stored and processed idempotently. Tax uses the jurisdiction axis.
- **CRM:** contacts, organisations, relationships (role, dates), activity timeline, deals with pipeline workflow, tasks, consent records; segments are saved Views. Contacts optionally linked to users via profiles. Dedupe via `pg_trgm`/pgvector. GDPR tooling.
- **Surveys / tests / quizzes:** questions are fieldable entities (bundle = question type) in a question bank, categorised by trees. Quizzes place questions via the placement pattern (inline / ref / random pools). `QuestionType` trait: answer schema, validation, marking (auto, partial, tolerance, manual queue), analytics. Branching and scoring rules via the rules engine. Attempts pin the quiz revision; marking is server-side; answer keys never reach the client.
- **Forum:** groups with scoped roles, boards as a tree, threads as fieldable entities, nested replies via `parent_id` + `ltree` path, reactions, mentions, subscriptions, moderation workflow. Realtime via private/presence channels and client whispers (typing).
- **Chat:** lean, time-partitioned `messages` table (not fieldable entities, no revisions), channels, DMs, threads, reactions, mentions, read cursors per user per channel, presence, retention, Meilisearch search, attachments via media usages. Needs multi-node realtime fan-out (see §13).
- **Calls:** don't build on `webrtc-rs` (peer-connection building blocks, no SFU, 0.x with breaking changes). 1:1 calls: browser WebRTC with signalling over Reverb channels plus a TURN server (coturn). Group calls: **LiveKit** (self-hostable Go SFU, Apache-2.0, official Rust server SDK `livekit-api` for tokens and rooms, webhooks, recording via Egress), behind a `CallProvider` trait with Jitsi as an alternative. Recordings become media items.

---

## 13. Risks and open questions

1. **Realtime scaling for self-hosters.** Per the 0.x docs, the built-in Reverb server is single-process and in-memory and "does not scale across multiple servers"; production scaling is via managed Reverb on Laravel Cloud. Broadcast drivers listed: `reverb`, `log`, `discard`. Check at GA whether a self-hosted multi-node option exists (e.g. another Pusher-protocol server). Blocks chat at scale.
2. **Laravel Rust beta churn.** Keep framework-facing code inside `cms-kernel` adapters.
3. **Query layer for dynamic SQL** (§6): Laravel Rust query builder vs `sea-query` + `sqlx`. Decide in the first implementation session.
4. **`custom_data_mode` meaning** (widget vs cardinality): confirm with the user and the earlier project.
5. **Internal vs public ids:** bigserial internally; decide whether every exposed entity also gets a `uuid` for public APIs (media already has one).
6. **Scoped permissions table design:** needed before forum/CRM/chat.
7. **Multi-tenancy / multi-site:** not designed yet.
8. **WASM plugin tier timing:** after the kernel is stable, before the contrib ecosystem opens.

---

## 14. Suggested implementation order

Each phase ends with integration tests against a real Postgres (migrations up and down, round-trip through the registry).

0. **Project setup.** Check the installed Laravel Rust version and its docs. Cargo workspace: `cms-kernel` (registry, field types, entity service, workflow, permissions), `cms-media`, `cms-api` (GraphQL, REST, OpenAPI), `cms-search`, and the Laravel Rust app crate. Postgres with `ltree`, `citext`. Migrations for §4 and `users`/`roles`/`permissions`.
1. **Field registry and entity service.** `custom_fields`, `bundles`, `custom_fields_entity_config`; registry cache with `LISTEN/NOTIFY`; `FieldType` trait and built-in types; write-time cast/validation (property tests for datatypes, including datetime normalisation). One entity type (`sections`) end to end: create, read, update, soft delete.
2. **Variants, revisions, workflow.** `content_variants` with fallback chains; `revisions`; moderation states per bundle.
3. **Pages, placements, trees.** Pages/sections/placements rendering a page tree; trees, `categorizations`, incremental counts; menus.
4. **Media.** `media_items`, `media_files`, usages and `media_usages` index maintained in-transaction, output mapping, derivatives, library queries.
5. **Views and REST.** Views compiler, contextual filters, REST endpoints over the entity service.
6. **GraphQL and OpenAPI.** Dynamic schema and spec from the registry, hot swap, schema versions and breaking-change diff, GraphiQL and docs pages.
7. **Search.** Meilisearch sync per variant, field catalogue index.
8. **Auth and admin API.** Auth providers, MFA, permission overrides, scoped-permission groundwork, config export/import.
9. **Frontend starters**, then official packages in the order the user chooses.