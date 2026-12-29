//! Media assets, their files and revisions, and the index of where they are used.

use account_manager::{ContextRef, Resource};
use laravel::db::{self, Json};
use laravel::model::{create, model};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use laravel_jsonb::HasJsonInfo;
use serde_json::{Map, Value, json};
use soft_deletes::soft_deletes;

use super::field::Registry;
use super::reference::sync_references;
use super::snapshot_data;

/// An asset: the stable id that content refers to. Its files are [`MediaFile`]s.
#[model]
pub struct MediaItem {
    pub id: i64,
    /// A public id, for URLs and APIs.
    #[default]
    pub uuid: Uuid,
    pub author_id: Option<i64>,
    /// `image`, `video`, `audio`, `document`, `remote_video`, `embed` or another the application defines.
    pub bundle: String,
    /// Where it comes from: `local`, `oembed`, or an external library.
    #[default]
    pub source: String,
    /// The one core text. It is the alternative text of an image unless a usage says otherwise.
    pub title: Option<String>,
    #[default]
    pub status: String,
    /// Sparse custom fields, such as a credit, a focal point or a licence expiry.
    #[default]
    pub info: Json<Map<String, Value>>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    pub deleted_at: Option<Timestamp>,
}

soft_deletes!(MediaItem);

impl HasJsonInfo for MediaItem {
    fn info_key(&self) -> i64 {
        self.id
    }
}

impl Resource for MediaItem {
    const GROUP: &'static str = "media_items";

    fn owners(&self) -> Vec<i64> {
        self.author_id.into_iter().collect()
    }

    fn contexts(&self) -> Vec<ContextRef> {
        vec![ContextRef::new("bundle", &self.bundle)]
    }
}

/// An uploaded or fetched file to add to an asset as its next version.
#[derive(Clone, Debug, Default)]
pub struct NewFile {
    /// `local`, `s3` or `remote`.
    pub storage: String,
    pub uri: String,
    pub original_name: Option<String>,
    pub mime: Option<String>,
    pub size: Option<i64>,
    /// The file's SHA-256 as hex, to find exact duplicates.
    pub checksum: Option<String>,
    /// Technical metadata from extractors, such as the dimensions or duration.
    pub attributes: Map<String, Value>,
}

impl MediaItem {
    /// Sets the custom fields in `input`, removes the `null` ones, keeps the rest, and records the
    /// result as a revision, all or nothing.
    ///
    /// # Errors
    /// With a `422` that names each refused field, or when the asset's bundle isn't registered.
    pub async fn save_fields(&mut self, input: Map<String, Value>, author_id: Option<i64>) -> laravel::Result<MediaItemRevision> {
        let fields = Registry::load("media_items", Some(&self.bundle)).await?;
        let item = &*self;
        let (info, revision) = db::transaction(async |_| {
            let info = fields.save(item, &item.info.0, input, &[]).await?;
            sync_references(&fields, "media_items", item.id, None, &info).await?;
            let revision = item.record(&info, author_id).await?;
            Ok((info, revision))
        })
        .await?;
        self.info = Json(info);
        Ok(revision)
    }

    /// Adds `file` as the asset's next version and makes it the current original. The earlier
    /// versions stay, so a revision that pinned one can still show it. Every usage follows the
    /// current file.
    pub async fn add_file(&self, file: NewFile) -> laravel::Result<MediaFile> {
        let id = self.id;
        db::transaction(async |_| {
            // The asset's row is the lock, so two uploads can't take the same version number.
            db::query!("select id from media_items where id = {id} for update").select().await?;
            let next: Option<i32> =
                db::query!("select coalesce(max(version), 0) + 1 from media_files where media_item_id = {id} and role = 'original'").scalar().await?;
            db::query!("update media_files set is_current = false where media_item_id = {id} and role = 'original' and is_current")
                .update()
                .await?;
            create!(MediaFile {
                media_item_id: id,
                version: next.unwrap_or(1),
                storage: file.storage,
                uri: file.uri,
                original_name: file.original_name,
                mime: file.mime,
                size: file.size,
                checksum: file.checksum,
                attributes: file.attributes,
            })
            .await
        })
        .await
    }

    /// The original file that usages show now.
    pub async fn current_file(&self) -> laravel::Result<Option<MediaFile>> {
        MediaFile::query()
            .filter(MediaFile::media_item_id.eq(self.id))
            .filter(MediaFile::role.eq("original"))
            .filter(MediaFile::is_current.eq(true))
            .first()
            .await
    }

    /// Records the asset as it is now, with its current file. Call it after replacing the file or
    /// changing the title.
    pub async fn snapshot(&self, author_id: Option<i64>) -> laravel::Result<MediaItemRevision> {
        self.record(&self.info.0, author_id).await
    }

    async fn record(&self, info: &Map<String, Value>, author_id: Option<i64>) -> laravel::Result<MediaItemRevision> {
        let file_id = self.current_file().await?.map(|file| file.id);
        create!(MediaItemRevision {
            item_id: self.id,
            author_id,
            file_id,
            title: self.title.clone(),
            data: snapshot_data(self.title.as_deref(), info),
        })
        .await
    }

    /// The asset's revisions, newest first.
    pub async fn revisions(&self) -> laravel::Result<Vec<MediaItemRevision>> {
        MediaItemRevision::query()
            .filter(MediaItemRevision::item_id.eq(self.id))
            .order_by(MediaItemRevision::id.desc())
            .get()
            .await
    }

    /// A new usage of this asset, to put in a field of the content that shows it. Add `title`,
    /// `caption` or `role` to it where that place needs its own.
    pub fn usage(&self) -> Value {
        json!({ "usage_id": laravel::str::uuid7().to_string(), "item": self.id })
    }

    /// The entities that use this asset, as `(table, id)`, each once.
    pub async fn used_by(&self) -> laravel::Result<Vec<(String, i64)>> {
        let id = self.id;
        let rows = db::query!("select distinct entity_table, entity_id from media_usages where media_item_id = {id} order by 1, 2")
            .select()
            .await?;
        rows.iter().map(|row| Ok((row.try_get("entity_table")?, row.try_get("entity_id")?))).collect()
    }
}

/// One physical file of an asset: a version of the original, a derivative, or a related track.
#[model]
pub struct MediaFile {
    pub id: i64,
    pub media_item_id: i64,
    pub version: i32,
    /// `original`, `derivative`, `poster`, `transcript` or `caption_track`.
    #[default]
    pub role: String,
    /// The recipe of a derivative, such as `w1200_16x9`.
    pub style: Option<String>,
    pub storage: String,
    pub uri: String,
    pub original_name: Option<String>,
    pub mime: Option<String>,
    pub size: Option<i64>,
    /// Technical metadata written by extractors. These aren't registry fields.
    #[default]
    pub attributes: Json<Map<String, Value>>,
    pub checksum: Option<String>,
    /// A perceptual hash, to find near-duplicate images.
    pub phash: Option<i64>,
    #[default]
    pub is_current: bool,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

/// An asset's title and fields as they were after one save, and the file it had.
#[model]
pub struct MediaItemRevision {
    pub id: i64,
    pub item_id: i64,
    /// Who saved it.
    pub author_id: Option<i64>,
    /// The original file that was current.
    pub file_id: Option<i64>,
    pub title: Option<String>,
    /// The title and every field.
    pub data: Json<Map<String, Value>>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

/// A use of an asset, as found in an entity's field data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Usage {
    pub usage_id: String,
    pub item: i64,
    /// The top-level field that holds it.
    pub slot: String,
    /// What it is there for, such as `hero` or `gallery`. `inline` unless the usage says.
    pub role: String,
    /// Its position among the usages of its slot.
    pub weight: i32,
}

/// Every usage in `data`: an object with a `usage_id` and an `item`, at any depth, so one inside
/// rich text or a list is found too.
pub fn collect_usages(data: &Map<String, Value>) -> Vec<Usage> {
    fn walk(value: &Value, slot: &str, found: &mut Vec<Usage>, weight: &mut i32) {
        match value {
            Value::Object(object) => {
                if let (Some(Value::String(usage_id)), Some(item)) = (object.get("usage_id"), object.get("item").and_then(Value::as_i64)) {
                    let role = object.get("role").and_then(Value::as_str).unwrap_or("inline");
                    found.push(Usage { usage_id: usage_id.clone(), item, slot: slot.to_owned(), role: role.to_owned(), weight: *weight });
                    *weight += 1;
                } else {
                    object.values().for_each(|value| walk(value, slot, found, weight));
                }
            }
            Value::Array(list) => list.iter().for_each(|value| walk(value, slot, found, weight)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for (slot, value) in data {
        walk(value, slot, &mut found, &mut 0);
    }
    found
}

fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

/// Rewrites the index of the usages in one entity's data, or in one of its versions. Call it in
/// the transaction that saves the data.
///
/// # Errors
/// With a `422` when a `usage_id` isn't a UUID or an `item` isn't a media item.
pub(crate) async fn sync_usages(entity_table: &str, entity_id: i64, version_id: Option<i64>, data: &Map<String, Value>) -> laravel::Result<()> {
    let usages = collect_usages(data);
    let items: Vec<i64> = usages.iter().map(|usage| usage.item).collect();
    let known = MediaItem::query().filter(MediaItem::id.is_in(&items)).count().await?;
    let mut distinct = items.clone();
    distinct.sort_unstable();
    distinct.dedup();
    if usages.iter().any(|usage| !is_uuid(&usage.usage_id)) || known != distinct.len() as u64 {
        return Err(laravel::abort(422));
    }
    match version_id {
        Some(version_id) => db::query!("delete from media_usages where version_id = {version_id}").delete().await?,
        None => {
            db::query!("delete from media_usages where entity_table = {entity_table} and entity_id = {entity_id} and version_id is null")
                .delete()
                .await?
        }
    };
    for usage in usages {
        let Usage { usage_id, item, slot, role, weight } = usage;
        db::query!(
            "insert into media_usages (usage_id, media_item_id, entity_table, entity_id, version_id, slot, role, weight)
             values ({usage_id}::uuid, {item}, {entity_table}, {entity_id}, {version_id}, {slot}, {role}, {weight})"
        )
        .insert()
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usages_are_found_at_any_depth_and_numbered_within_their_slot() {
        let a = "018f3f6e-0000-7000-8000-000000000001";
        let b = "018f3f6e-0000-7000-8000-000000000002";
        let c = "018f3f6e-0000-7000-8000-000000000003";
        let Value::Object(data) = json!({
            "hero": { "usage_id": a, "item": 7, "role": "hero" },
            "body": { "root": { "children": [{ "type": "media", "usage_id": b, "item": 7 }, { "type": "paragraph" }, { "usage_id": c, "item": 9 }] } },
            "related": { "item": 3 },
        }) else {
            unreachable!()
        };
        let usages = collect_usages(&data);
        assert_eq!(usages.len(), 3);
        assert_eq!((usages[0].slot.as_str(), usages[0].role.as_str(), usages[0].weight), ("hero", "hero", 0));
        assert_eq!((usages[2].slot.as_str(), usages[2].item, usages[2].weight), ("body", 9, 1));
        assert!(is_uuid(a) && !is_uuid("7c1e") && !is_uuid("018f3f6e-0000-7000-8000-00000000000g"));
    }
}
