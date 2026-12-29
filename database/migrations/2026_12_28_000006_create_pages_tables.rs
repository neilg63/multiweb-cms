//! Pages and placements. A page is a routed container: a URL alias, a title, who may see it, and
//! any number of content items and blocks. It has no content of its own.
//!
//! A placement puts a content item or a block in a region of a page. `inline` means the placement
//! owns the item, which belongs to that one place; `ref` means the item is shared and edited
//! independently. A detail page marks one item as its main one; a landing page needn't have one.
//! `display` is the mode the item is shown in there, such as `full` or `teaser`.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query(
        "create table pages (
            id          bigserial primary key,
            author_id   bigint references users(id) on delete set null,
            path        varchar(512) not null,
            title       varchar(256) not null,
            status      varchar(32) not null default 'draft',
            access      jsonb not null default '{}',
            seo         jsonb not null default '{}',
            info        jsonb not null default '{}',
            created_at  timestamptz not null default now(),
            updated_at  timestamptz not null default now(),
            deleted_at  timestamptz
        )",
    )
    .statement()
    .await?;
    // A path only binds live pages, so a deleted page doesn't reserve its address for ever.
    tx.query("create unique index pages_path_unique on pages (path) where deleted_at is null").statement().await?;

    tx.query(
        "create table placements (
            id            bigserial primary key,
            page_id       bigint not null references pages(id) on delete cascade,
            region        varchar(64) not null default 'main',
            weight        integer not null default 0,
            ownership     varchar(16) not null default 'ref' check (ownership in ('inline', 'ref')),
            target_type   varchar(16) not null default 'content_item' check (target_type in ('content_item', 'menu', 'search', 'related', 'versions', 'view', 'link')),
            target_id     bigint,
            target_data   jsonb not null default '{}',
            context       jsonb not null default '{}',
            display       varchar(32) not null default 'full',
            is_main       boolean not null default false check (not is_main or target_type = 'content_item'),
            created_at    timestamptz not null default now(),
            updated_at    timestamptz not null default now()
        )",
    )
    .statement()
    .await?;
    tx.query("create index placements_page_index on placements (page_id, region, weight)").statement().await?;
    // A page has at most one main item.
    tx.query("create unique index placements_main_unique on placements (page_id) where is_main").statement().await?;
    // Where is this content item used?
    tx.query("create index placements_target_index on placements (target_type, target_id)").statement().await?;
    Ok(())
}
