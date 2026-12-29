//! References between entities. The field data holds them (`{"ids": [25267, 36353]}` and any
//! metadata), `entity_references` indexes them, and [`expand`] loads what they point at.

use laravel::db::{self, AssertSqlSafe};
use laravel_jsonb::HasJsonInfo;
use serde_json::{Map, Value};
use soft_deletes::SoftDeletes;

use super::field::Registry;
use super::{ContentItem, MediaItem};

/// A table name from a field's options, which goes into SQL as an identifier.
fn is_table_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 63 && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// Rewrites the index rows of one entity, or of one of its versions, from its field data.
///
/// # Errors
/// With a `422` when an id doesn't exist in the field's target table.
pub(crate) async fn sync_references(
    registry: &Registry,
    parent_table: &str,
    parent_id: i64,
    version_id: Option<i64>,
    data: &Map<String, Value>,
) -> laravel::Result<()> {
    match version_id {
        Some(version_id) => db::query!("delete from entity_references where version_id = {version_id}").delete().await?,
        None => {
            db::query!("delete from entity_references where parent_table = {parent_table} and parent_id = {parent_id} and version_id is null")
                .delete()
                .await?
        }
    };
    for field in registry.fields() {
        let (Some(target), Some(stored)) = (field.target(), data.get(&field.name)) else {
            continue;
        };
        let ids = field.reference_ids(stored);
        if ids.is_empty() {
            continue;
        }
        if !is_table_name(target) {
            return Err(laravel::abort_with(500, format!("`{}` has a target that isn't a table name", field.name)));
        }
        // The ids are whole numbers and the table name was checked, so the text is safe.
        let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
        let sql = format!(r#"select count(*) from "{target}" where id in ({list})"#);
        let (found,): (i64,) = db::default_connection()?.query(AssertSqlSafe(sql)).select_as().await?.remove(0);
        if found != ids.len() as i64 {
            return Err(laravel::abort_with(422, format!("{}: an id isn't in {target}", field.name)));
        }
        let name = &field.name;
        for (weight, target_id) in ids.into_iter().enumerate() {
            let weight = weight as i32;
            db::query!(
                "insert into entity_references (parent_table, parent_id, version_id, field, target_table, target_id, weight)
                 values ({parent_table}, {parent_id}, {version_id}, {name}, {target}, {target_id}, {weight})"
            )
            .insert()
            .await?;
        }
    }
    Ok(())
}

/// Everything that shows the entity `(table, id)` inside itself, as `(table, id)`, each once: the
/// entities whose fields refer to it, those that use it as media, and the pages
/// it is placed on. When the entity changes, these are the caches to drop.
pub async fn dependents(table: &str, id: i64) -> laravel::Result<Vec<(String, i64)>> {
    let rows = db::query!(
        "select parent_table as tbl, parent_id as id from entity_references where target_table = {table} and target_id = {id}
         union
         select entity_table, entity_id from media_usages where {table} = 'media_items' and media_item_id = {id}
         union
         select 'pages', page_id from placements where {table} = 'content_items' and target_type = 'content_item' and target_id = {id}
         order by 1, 2"
    )
    .select()
    .await?;
    rows.iter().map(|row| Ok((row.try_get("tbl")?, row.try_get("id")?))).collect()
}

/// Field data with its references loaded: beside `ids` it gains `items`, and beside `id` it gains
/// `item`, each a flat document of the entity. Ids that no longer lead anywhere are left out of
/// `items`. Only references to content and media items are loaded, one level deep; nothing is
/// cached yet.
pub async fn expand(registry: &Registry, info: &Map<String, Value>) -> laravel::Result<Map<String, Value>> {
    let mut expanded = info.clone();
    for field in registry.fields() {
        let (Some(target), Some(Value::Object(stored))) = (field.target(), expanded.get_mut(&field.name)) else {
            continue;
        };
        let ids = field.reference_ids(&Value::Object(stored.clone()));
        let mut documents: Vec<(i64, Map<String, Value>)> = Vec::new();
        match target {
            "content_items" => {
                for item in ContentItem::query().scope(ContentItem::without_trashed).filter(ContentItem::id.is_in(&ids)).get().await? {
                    documents.push((item.id, item.document().map_err(|_| laravel::abort(500))?));
                }
            }
            "media_items" => {
                for item in MediaItem::query().scope(MediaItem::without_trashed).filter(MediaItem::id.is_in(&ids)).get().await? {
                    documents.push((item.id, item.document().map_err(|_| laravel::abort(500))?));
                }
            }
            _ => continue,
        }
        let mut items = ids.iter().filter_map(|id| documents.iter().find(|(found, _)| found == id).map(|(_, document)| Value::Object(document.clone())));
        if stored.contains_key("id") {
            stored.insert("item".to_owned(), items.next().unwrap_or(Value::Null));
        } else {
            stored.insert("items".to_owned(), Value::Array(items.collect()));
        }
    }
    Ok(expanded)
}
