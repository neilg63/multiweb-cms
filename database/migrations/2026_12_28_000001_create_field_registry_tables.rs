//! The field registry: a field is defined once in `custom_fields` and attached to any number of
//! entity tables and bundles in `custom_fields_entity_config`, each with its own overrides.
//!
//! `custom_data_type` already means the earlier project's list (`string`, `int`, `fks`, ...), which
//! `laravel-eav` reads, so the types here are a separate enum, `cms_data_type`. `custom_data_mode`
//! is the earlier project's, created here only when the database doesn't have it.

use laravel::db::{AssertSqlSafe, Transaction};

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    let types = [
        (
            "cms_data_type",
            "'text', 'long_text', 'rich_text', 'integer', 'decimal', 'boolean', 'date', 'datetime', 'duration', 'email', 'url',
             'select', 'multi_select', 'reference', 'media_reference', 'term_reference', 'geo_point', 'address', 'money', 'json'",
        ),
        ("custom_data_mode", "'data', 'single_select', 'multi_select', 'boolean', 'freetext', 'rating', 'range'"),
    ];
    for (name, values) in types {
        let (missing,): (bool,) = tx.query("select to_regtype($1) is null").bind(name).select_as().await?.remove(0);
        if missing {
            tx.query(AssertSqlSafe(format!("create type {name} as enum ({values})"))).statement().await?;
        }
    }

    tx.query(
        r#"create table custom_fields (
            id          bigserial primary key,
            name        varchar(64) not null,
            datatype    cms_data_type not null,
            label       varchar(256),
            options     jsonb not null default '{}',
            mode        custom_data_mode,
            "order"     integer,
            description text,
            unit        varchar(32),
            format      varchar(512),
            semantic    varchar(64),
            created_at  timestamptz not null default now(),
            updated_at  timestamptz not null default now(),
            deleted_at  timestamptz
        )"#,
    )
    .statement()
    .await?;
    tx.query("create unique index custom_fields_name_unique on custom_fields (name) where deleted_at is null").statement().await?;

    tx.query(
        "create table bundles (
            id           bigserial primary key,
            entity_table varchar(64) not null,
            machine_name varchar(64) not null,
            label        varchar(256) not null,
            description  text,
            api_name     varchar(64) not null,
            api_exposed  boolean not null default false,
            settings     jsonb not null default '{}',
            created_at   timestamptz not null default now(),
            updated_at   timestamptz not null default now(),
            deleted_at   timestamptz,
            unique (entity_table, machine_name),
            unique (entity_table, api_name)
        )",
    )
    .statement()
    .await?;

    // `bundle` is null for a field on every bundle of the table, so nulls must count as equal.
    tx.query(
        r#"create table custom_fields_entity_config (
            id                 bigserial primary key,
            custom_field_id    bigint not null references custom_fields (id),
            entity_table       varchar(64) not null,
            bundle             varchar(64),
            required           boolean,
            cardinality        integer not null default 1 check (cardinality = -1 or cardinality >= 1),
            translatable       boolean not null default false,
            variant_fallback   varchar(16) not null default 'chain' check (variant_fallback in ('chain', 'none')),
            default_value      jsonb,
            "order"            integer,
            visible            boolean not null default true,
            options            jsonb not null default '{}',
            api_name           varchar(64),
            api_read           boolean not null default true,
            api_write          boolean not null default false,
            deprecated_at      timestamptz,
            deprecation_reason text,
            created_at         timestamptz not null default now(),
            updated_at         timestamptz not null default now(),
            deleted_at         timestamptz,
            unique nulls not distinct (custom_field_id, entity_table, bundle)
        )"#,
    )
    .statement()
    .await?;
    tx.query("create index custom_fields_entity_config_entity on custom_fields_entity_config (entity_table, bundle) where deleted_at is null")
        .statement()
        .await?;
    Ok(())
}
