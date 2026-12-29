//! The history of a content item: one full copy for each save. `data` is the display title and
//! every field as they were.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query(
        "create table content_item_revisions (
            id          bigserial primary key,
            item_id     bigint not null references content_items(id) on delete cascade,
            author_id   bigint references users(id) on delete set null,
            lang        varchar(16) not null,
            slug        varchar(64) not null,
            title       varchar(256) not null,
            data        jsonb not null default '{}',
            created_at  timestamptz not null default now(),
            updated_at  timestamptz not null default now()
        )",
    )
    .statement()
    .await?;
    tx.query("create index content_item_revisions_item_id_index on content_item_revisions (item_id, id desc)")
        .statement()
        .await?;
    Ok(())
}
