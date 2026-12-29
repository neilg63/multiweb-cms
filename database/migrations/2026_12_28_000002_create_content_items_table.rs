//! The fieldable content node, in its source language. `data` holds every custom field as one
//! object. A page shows it through a placement, and it can hold other content items the same way.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query(
        "create table content_items (
            id          bigserial primary key,
            author_id   bigint references users(id) on delete set null,
            bundle      varchar(128) not null,
            lang        varchar(16) not null,
            slug        varchar(64) not null,
            title       varchar(256) not null,
            status      varchar(32) not null default 'draft',
            data        jsonb not null default '{}',
            created_at  timestamptz not null default now(),
            updated_at  timestamptz not null default now(),
            deleted_at  timestamptz
        )",
    )
    .statement()
    .await?;
    // A slug only binds live items, so a deleted item doesn't reserve its address for ever.
    tx.query("create unique index content_items_bundle_lang_slug_unique on content_items (bundle, lang, slug) where deleted_at is null")
        .statement()
        .await?;
    // Serves `data @> ...` and key lookups. A comparison on one field needs its own
    // `laravel_jsonb::InnerIndex`.
    tx.query("create index content_items_data_index on content_items using gin (data)").statement().await?;
    tx.query("create index content_items_author_id_index on content_items (author_id)").statement().await?;
    Ok(())
}
