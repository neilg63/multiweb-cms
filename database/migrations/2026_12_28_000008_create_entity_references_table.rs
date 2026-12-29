//! An index of the references in field data: one row per id in a `reference` or `term_reference`
//! field. The `jsonb` stays the truth for the relationship, its order and its metadata; this is
//! rewritten from it on every save, and answers "what uses this?" so that a parent's cache can be
//! dropped when something nested in it changes.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query(
        "create table entity_references (
            id           bigserial primary key,
            parent_table varchar(64) not null,
            parent_id    bigint not null,
            version_id   bigint references content_item_versions(id) on delete cascade,
            field        varchar(64) not null,
            target_table varchar(64) not null,
            target_id    bigint not null,
            weight       integer not null default 0
        )",
    )
    .statement()
    .await?;
    tx.query("create index entity_references_target on entity_references (target_table, target_id)").statement().await?;
    tx.query("create index entity_references_parent on entity_references (parent_table, parent_id)").statement().await?;
    Ok(())
}
