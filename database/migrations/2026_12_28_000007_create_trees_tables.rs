//! Trees: menus now, and hierarchical categories later. A menu entry is a node whose `target`
//! says where it goes, such as `{"type": "page", "id": 12}` or `{"type": "link", "uri": "..."}`.
//!
//! `path` is the node's ancestry as ids, such as `3.17.42`, which a trigger keeps: it is set on
//! insert, and rewritten for the node and everything under it when the node moves.

use laravel::db::Transaction;

const SET_PATH: &str = r#"
create function tree_nodes_set_path() returns trigger language plpgsql as $function$
declare
    parent_path ltree;
begin
    if new.parent_id is null then
        new.path := text2ltree(new.id::text);
    else
        select path into parent_path from tree_nodes where id = new.parent_id and tree_id = new.tree_id;
        if parent_path is null then
            raise exception 'tree node % has no parent % in tree %', new.id, new.parent_id, new.tree_id;
        end if;
        if tg_op = 'UPDATE' and parent_path <@ old.path then
            raise exception 'tree node % cannot move under itself', new.id;
        end if;
        new.path := parent_path || new.id::text;
    end if;
    if tg_op = 'UPDATE' and new.path <> old.path then
        update tree_nodes set path = new.path || subpath(path, nlevel(old.path))
        where path <@ old.path and id <> old.id;
    end if;
    return new;
end
$function$"#;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query("create extension if not exists ltree").statement().await?;
    tx.query(
        "create table trees (
            id            bigserial primary key,
            machine_name  varchar(64) unique not null,
            label         varchar(256) not null,
            purpose       varchar(32) not null default 'category',
            fieldable     boolean not null default false,
            created_at    timestamptz not null default now(),
            updated_at    timestamptz not null default now()
        )",
    )
    .statement()
    .await?;
    tx.query(
        "create table tree_nodes (
            id          bigserial primary key,
            tree_id     bigint not null references trees(id) on delete cascade,
            parent_id   bigint references tree_nodes(id) on delete cascade,
            path        ltree not null,
            weight      integer not null default 0,
            label       varchar(256) not null,
            target      jsonb not null default '{}',
            info        jsonb not null default '{}',
            created_at  timestamptz not null default now(),
            updated_at  timestamptz not null default now()
        )",
    )
    .statement()
    .await?;
    tx.query("create index tree_nodes_path_index on tree_nodes using gist (path)").statement().await?;
    tx.query("create index tree_nodes_tree_parent_index on tree_nodes (tree_id, parent_id, weight)").statement().await?;
    tx.query("create index tree_nodes_target_index on tree_nodes using gin (target jsonb_path_ops)").statement().await?;
    tx.query(SET_PATH).statement().await?;
    tx.query(
        "create trigger tree_nodes_set_path before insert or update of parent_id, tree_id on tree_nodes
         for each row execute function tree_nodes_set_path()",
    )
    .statement()
    .await?;
    Ok(())
}
