//! Media. `media_items` is the asset, the stable id that content refers to. `media_files` holds
//! its physical files: each replacement is a new version, beside derivatives and related tracks.
//! `media_item_revisions` is the history of the asset's title and fields, and pins the file that
//! was current at the time.
//!
//! Content uses an asset through a small value inside its own field data, such as
//! `{"usage_id": "...", "item": 4821, "caption": "..."}`. `media_usages` is the reverse index of
//! those values, rewritten in the same transaction as each save.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query(
        "create table media_items (
            id          bigserial primary key,
            uuid        uuid unique not null default gen_random_uuid(),
            author_id   bigint references users(id) on delete set null,
            bundle      varchar(64) not null,
            source      varchar(64) not null default 'local',
            title       varchar(256),
            status      varchar(32) not null default 'active',
            info        jsonb not null default '{}',
            created_at  timestamptz not null default now(),
            updated_at  timestamptz not null default now(),
            deleted_at  timestamptz
        )",
    )
    .statement()
    .await?;
    tx.query("create index media_items_bundle_index on media_items (bundle) where deleted_at is null").statement().await?;
    tx.query("create index media_items_author_id_index on media_items (author_id)").statement().await?;
    tx.query("create index media_items_info_index on media_items using gin (info jsonb_path_ops)").statement().await?;

    tx.query(
        "create table media_files (
            id             bigserial primary key,
            media_item_id  bigint not null references media_items(id) on delete cascade,
            version        integer not null,
            role           varchar(16) not null default 'original'
                           check (role in ('original', 'derivative', 'poster', 'transcript', 'caption_track')),
            style          varchar(64),
            storage        varchar(32) not null,
            uri            text not null,
            original_name  varchar(512),
            mime           varchar(128),
            size           bigint,
            attributes     jsonb not null default '{}',
            checksum       varchar(64),
            phash          bigint,
            is_current     boolean not null default true,
            created_at     timestamptz not null default now(),
            updated_at     timestamptz not null default now()
        )",
    )
    .statement()
    .await?;
    tx.query("create index media_files_item_index on media_files (media_item_id, role, is_current)").statement().await?;
    tx.query("create index media_files_checksum_index on media_files (checksum)").statement().await?;

    tx.query(
        "create table media_item_revisions (
            id          bigserial primary key,
            item_id     bigint not null references media_items(id) on delete cascade,
            author_id   bigint references users(id) on delete set null,
            file_id     bigint references media_files(id) on delete set null,
            title       varchar(256),
            data        jsonb not null default '{}',
            created_at  timestamptz not null default now(),
            updated_at  timestamptz not null default now()
        )",
    )
    .statement()
    .await?;
    tx.query("create index media_item_revisions_item_id_index on media_item_revisions (item_id, id desc)")
        .statement()
        .await?;

    // `version_id` is null for a usage in the entity's own data, which every version shares unless
    // it has its own. A translation repeats a usage with the same `usage_id`, so the id is unique
    // only within one version.
    tx.query(
        "create table media_usages (
            id             bigserial primary key,
            usage_id       uuid not null,
            media_item_id  bigint not null references media_items(id),
            entity_table   varchar(64) not null,
            entity_id      bigint not null,
            version_id     bigint references content_item_versions(id) on delete cascade,
            slot           varchar(64) not null,
            role           varchar(32) not null default 'inline',
            weight         integer not null default 0
        )",
    )
    .statement()
    .await?;
    tx.query("create unique index media_usages_usage_unique on media_usages (usage_id, coalesce(version_id, 0))").statement().await?;
    tx.query("create index media_usages_media_item_id_index on media_usages (media_item_id)").statement().await?;
    tx.query("create index media_usages_entity_index on media_usages (entity_table, entity_id)").statement().await?;
    Ok(())
}
