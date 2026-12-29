//! What the test files share. Each test gets its own copy of the database (`DATABASE_URL` in
//! `.env`) and runs in a transaction that is rolled back.
#![allow(dead_code)]

use account_manager::{AccountsServiceProvider, User};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use multiweb_cms::{Bundle, CmsServiceProvider, ContentItem, CustomField, DataType, FieldConfig};
use serde_json::{Map, Value, json};

pub fn create_app() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(AccountsServiceProvider);
            providers.add(CmsServiceProvider);
        })
        .with_auth(|auth, _| account_manager::register_auth(auth))
        .with_envs([
            ("APP_ENV", "testing"),
            ("BCRYPT_ROUNDS", "4"),
            ("CACHE_STORE", "memory"),
            ("MAIL_MAILER", "log"),
            ("QUEUE_CONNECTION", "sync"),
            ("SESSION_DRIVER", "memory"),
            ("SMS_SENDER", "log"),
        ])
        .refresh_database()
        .create()
}

pub fn object(value: Value) -> Map<String, Value> {
    let Value::Object(map) = value else { panic!("not an object") };
    map
}

pub async fn author() -> laravel::Result<User> {
    create!(User { name: "Ada", email: "ada@example.com", password: "correct-horse-battery", status: "active" }).await
}

/// Registers a bundle of `table`.
pub async fn bundle(table: &str, name: &str) -> laravel::Result<Bundle> {
    Bundle::register(table, name, name).await
}

/// Defines a field, or finds it, and attaches it to a bundle of `table`, or to all when `None`.
pub async fn field(table: &str, bundle: Option<&str>, name: &str, datatype: DataType, options: Value) -> laravel::Result<FieldConfig> {
    let field = match CustomField::named(name).await? {
        Some(field) => field,
        None => CustomField::define(name, datatype, object(options)).await?,
    };
    field.attach(table, bundle).await
}

/// The `article` bundle with a few fields of different kinds.
pub async fn article_bundle() -> laravel::Result<()> {
    bundle("content_items", "article").await?;
    let article = Some("article");
    field("content_items", article, "reading_mins", DataType::Integer, json!({ "min": 1 })).await?;
    field("content_items", article, "published_on", DataType::Date, json!({})).await?;
    field("content_items", article, "body", DataType::RichText, json!({})).await?;
    field("content_items", article, "hero", DataType::MediaReference, json!({})).await?;
    let mut gallery = field("content_items", article, "gallery", DataType::MediaReference, json!({})).await?;
    update!(gallery { cardinality: -1 }).await?;
    Ok(())
}

pub async fn item(author: &User, bundle: &str, slug: &str, title: &str) -> laravel::Result<ContentItem> {
    create!(ContentItem { author_id: author.id, bundle, lang: "en", slug, title }).await
}

pub async fn article(author: &User, slug: &str) -> laravel::Result<ContentItem> {
    item(author, "article", slug, "Babylonian history").await
}
