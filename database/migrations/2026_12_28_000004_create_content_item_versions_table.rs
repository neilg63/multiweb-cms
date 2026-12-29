//! Other versions of a content item: a translation (`lang`), a variant for a `context` such as a
//! site, region or audience, or both. `context` is empty for a plain translation.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query(
        "create table content_item_versions (
            id          bigserial primary key,
            parent_id   bigint not null references content_items(id) on delete cascade,
            lang        varchar(16) not null,
            context     varchar(256) not null default '',
            data        jsonb not null default '{}',
            created_at  timestamptz not null default now(),
            updated_at  timestamptz not null default now(),
            unique (parent_id, lang, context)
        )",
    )
    .statement()
    .await?;
    // A revision belongs to the item's own content, or to one of its versions.
    tx.query("alter table content_item_revisions add column version_id bigint references content_item_versions(id) on delete cascade")
        .statement()
        .await?;
    tx.query("create index content_item_revisions_version on content_item_revisions (version_id, id desc) where version_id is not null")
        .statement()
        .await?;
    Ok(())
}
