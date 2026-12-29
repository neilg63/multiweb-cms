//! Content items, their revisions, and their language and context versions.

use account_manager::{ContextRef, Resource};
use laravel::db::{self, Json};
use laravel::model::{create, model, update};
use laravel::time::Timestamp;
use laravel_jsonb::HasJsonInfo;
use serde_json::{Map, Value};
use soft_deletes::soft_deletes;

use super::field::{Field, Registry};
use super::media::sync_usages;
use super::reference::{expand, sync_references};
use super::snapshot_data;

/// A piece of content in its source language. The framework has no soft deletes of its own, so
/// queries leave deleted items out themselves: `ContentItem::query().scope(ContentItem::without_trashed)`.
#[model]
pub struct ContentItem {
    pub id: i64,
    pub author_id: Option<i64>,
    /// The content type's machine name, such as `article`.
    pub bundle: String,
    pub lang: String,
    pub slug: String,
    /// The name editors see in lists. Readers see the `title` in `data`, when it has one.
    pub title: String,
    /// `draft`, `published` or another state of the bundle's workflow.
    #[default]
    pub status: String,
    /// All of the content: every field, and the display title. Write it with
    /// [`ContentItem::save_fields`], which checks the values.
    #[default]
    pub data: Json<Map<String, Value>>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    pub deleted_at: Option<Timestamp>,
}

soft_deletes!(ContentItem);

impl HasJsonInfo for ContentItem {
    const INFO: &'static str = "data";

    fn info_key(&self) -> i64 {
        self.id
    }
}

impl Resource for ContentItem {
    const GROUP: &'static str = "content_items";

    fn owners(&self) -> Vec<i64> {
        self.author_id.into_iter().collect()
    }

    fn contexts(&self) -> Vec<ContextRef> {
        vec![ContextRef::new("bundle", &self.bundle)]
    }
}

impl ContentItem {
    /// The fields of this item's bundle, and the display title.
    ///
    /// # Errors
    /// With a `422` when the bundle isn't registered.
    pub async fn fields(&self) -> laravel::Result<Registry> {
        let registry = Registry::load("content_items", Some(&self.bundle)).await?;
        // Every bundle has a display title, as text unless the bundle defines it otherwise.
        Ok(if registry.field("title").is_some() { registry } else { registry.with(Field::text("title")) })
    }

    /// Sets the custom fields in `input`, removes the `null` ones, keeps the rest, rewrites the
    /// index of the media it uses, and records the result as a revision, all or nothing.
    /// `author_id` is whoever made the change.
    ///
    /// # Errors
    /// With a `422` that names each refused field, when a name isn't a field of the bundle, a value
    /// doesn't fit its field or a required field is left empty, or with a plain `422` when a media
    /// usage is malformed.
    pub async fn save_fields(&mut self, input: Map<String, Value>, author_id: Option<i64>) -> laravel::Result<ContentItemRevision> {
        let fields = self.fields().await?;
        let item = &*self;
        let (info, revision) = db::transaction(async |_| {
            let info = fields.save(item, &item.data.0, input, &["title"]).await?;
            sync_usages("content_items", item.id, None, &info).await?;
            sync_references(&fields, "content_items", item.id, None, &info).await?;
            let revision = item.record(&info, author_id).await?;
            Ok((info, revision))
        })
        .await?;
        self.data = Json(info);
        Ok(revision)
    }

    /// Records the item as it is now. Call it after changing a column such as the title or slug.
    pub async fn snapshot(&self, author_id: Option<i64>) -> laravel::Result<ContentItemRevision> {
        self.record(&self.data.0, author_id).await
    }

    async fn record(&self, info: &Map<String, Value>, author_id: Option<i64>) -> laravel::Result<ContentItemRevision> {
        create!(ContentItemRevision {
            item_id: self.id,
            version_id: None::<i64>,
            author_id,
            lang: self.lang.clone(),
            slug: self.slug.clone(),
            title: self.title.clone(),
            data: snapshot_data(Some(&self.title), info),
        })
        .await
    }

    /// The item as the frontend gets it: one flat object of its columns and fields, with each
    /// reference to content or media loaded beside its ids. See [`expand`].
    pub async fn expanded(&self) -> laravel::Result<Map<String, Value>> {
        let fields = expand(&self.fields().await?, &self.data.0).await?;
        let mut document = self.document().map_err(|_| laravel::abort(500))?;
        document.extend(fields);
        Ok(document)
    }

    /// The revisions of the item's own content, newest first. A version has its own:
    /// [`ContentItemVersion::revisions`].
    pub async fn revisions(&self) -> laravel::Result<Vec<ContentItemRevision>> {
        ContentItemRevision::query()
            .filter(ContentItemRevision::item_id.eq(self.id))
            .filter(ContentItemRevision::version_id.is_null())
            .order_by(ContentItemRevision::id.desc())
            .get()
            .await
    }

    /// The version for a language and context, if there is one. `context` is `""` for a plain
    /// translation.
    pub async fn version(&self, lang: &str, context: &str) -> laravel::Result<Option<ContentItemVersion>> {
        ContentItemVersion::query()
            .filter(ContentItemVersion::parent_id.eq(self.id))
            .filter(ContentItemVersion::lang.eq(lang))
            .filter(ContentItemVersion::context.eq(context))
            .first()
            .await
    }

    /// Every other version of the item: its translations, localisations and rewrites for other
    /// audiences, by language and then context.
    pub async fn versions(&self) -> laravel::Result<Vec<ContentItemVersion>> {
        ContentItemVersion::query()
            .filter(ContentItemVersion::parent_id.eq(self.id))
            .order_by(ContentItemVersion::lang.asc())
            .order_by(ContentItemVersion::context.asc())
            .get()
            .await
    }

    /// Creates or replaces the version for a language and context, and records it as a revision
    /// of that version. `data` is the whole version: the display title and the fields it
    /// overrides, which are cast as the item's own are. `author_id` is whoever made the change.
    ///
    /// # Errors
    /// With a `422` when a name isn't a field of the bundle or a value
    /// doesn't fit its field.
    pub async fn put_version(
        &self,
        lang: &str,
        context: &str,
        data: Map<String, Value>,
        author_id: Option<i64>,
    ) -> laravel::Result<ContentItemVersion> {
        let registry = self.fields().await?;
        let mut data = registry.cast(data)?;
        data.retain(|_, value| !value.is_null());
        db::transaction(async |_| {
            let version = match self.version(lang, context).await? {
                Some(mut version) => {
                    update!(version { data: data }).await?;
                    version
                }
                None => create!(ContentItemVersion { parent_id: self.id, lang, context, data: data }).await?,
            };
            sync_usages("content_items", self.id, Some(version.id), &version.data.0).await?;
            sync_references(&registry, "content_items", self.id, Some(version.id), &version.data.0).await?;
            let title = version.data.0.get("title").and_then(Value::as_str).unwrap_or(&self.title);
            create!(ContentItemRevision {
                item_id: self.id,
                version_id: version.id,
                author_id,
                lang: version.lang.clone(),
                slug: self.slug.clone(),
                title,
                data: version.data.0.clone(),
            })
            .await?;
            Ok(version)
        })
        .await
    }
}

/// A content item, or one of its versions, as it was after one save.
#[model]
pub struct ContentItemRevision {
    pub id: i64,
    pub item_id: i64,
    /// The version it is a revision of; `None` for the item's own content.
    pub version_id: Option<i64>,
    /// Who saved it.
    pub author_id: Option<i64>,
    pub lang: String,
    pub slug: String,
    pub title: String,
    /// The display title and every field.
    pub data: Json<Map<String, Value>>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

/// The same content for another audience: a translation, a localisation (a disclaimer for the UK
/// and one for Australia, both in English), or a rewrite for other readers (a report in full and
/// in plain language). `context` names the locale or audience and is empty for a plain translation.
#[model]
pub struct ContentItemVersion {
    pub id: i64,
    pub parent_id: i64,
    pub lang: String,
    #[default]
    pub context: String,
    /// The display title and every field of this version.
    pub data: Json<Map<String, Value>>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl ContentItemVersion {
    /// The revisions of this version, newest first.
    pub async fn revisions(&self) -> laravel::Result<Vec<ContentItemRevision>> {
        ContentItemRevision::query()
            .filter(ContentItemRevision::version_id.eq(self.id))
            .order_by(ContentItemRevision::id.desc())
            .get()
            .await
    }
}
