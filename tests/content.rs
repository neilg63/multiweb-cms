//! Content items: fields, revisions, versions and soft deletes.

mod common;

use account_manager::Resource;
use common::{article, article_bundle, author, create_app, field, object};
use laravel::model::{create, update};
use laravel_jsonb::{FieldValue, HasJsonInfo, InnerColumn};
use multiweb_cms::{ContentItem, ContentItemRevision, CustomField, DataType, MediaItem, Registry, dependents};
use serde_json::json;
use soft_deletes::SoftDeletes;

#[laravel::test(app = create_app)]
async fn fields_are_checked_stored_as_jsonb_and_recorded_as_revisions() -> laravel::Result<()> {
    let ada = author().await?;
    article_bundle().await?;
    let mut item = article(&ada, "babylon").await?;
    assert!(item.data.0.is_empty());

    // Names become snake case and text is cast by the field's type.
    let first = item
        .save_fields(object(json!({ "readingMins": "7", "published_on": "2026-12-28", "body": { "type": "root", "children": [] } })), Some(ada.id))
        .await?;
    assert_eq!(item.data.0["reading_mins"], json!(7));
    assert_eq!(first.data.0["title"], json!("Babylonian history"));
    assert_eq!(first.data.0["reading_mins"], json!(7));
    assert_eq!(first.author_id, Some(ada.id));

    // `null` removes a field and the others stay. The earlier revision keeps what it had.
    let second = item.save_fields(object(json!({ "published_on": null, "reading_mins": 9 })), Some(ada.id)).await?;
    assert!(!second.data.0.contains_key("published_on"));
    assert_eq!(second.data.0["body"]["type"], json!("root"));
    let revisions = item.revisions().await?;
    assert_eq!(revisions.iter().map(|revision| revision.id).collect::<Vec<_>>(), [second.id, first.id]);
    assert_eq!(revisions[1].data.0["published_on"], json!("2026-12-28"));

    // A refused value changes nothing, and neither does an unknown field or a column sent as one.
    assert!(item.save_fields(object(json!({ "reading_mins": 0 })), None).await.is_err());
    assert!(item.save_fields(object(json!({ "subtitle": "Rivers and kings" })), None).await.is_err());
    assert!(item.save_fields(object(json!({ "author_id": 7 })), None).await.is_err());
    assert_eq!(ContentItemRevision::query().count().await?, 2);

    // The stored row matches, a field can be filtered by its type, and the document is flat.
    let stored = ContentItem::query().filter(ContentItem::data.inner("reading_mins").gt(8)).first().await?.expect("the item matches");
    assert_eq!(stored.id, item.id);
    let document = stored.document()?;
    assert_eq!(document["title"], json!("Babylonian history"));
    assert_eq!(document["reading_mins"], json!(9));
    assert!(!document.contains_key("data"));

    // A column change is recorded with `snapshot`. The `title` column is the admin's name for
    // the item, and stands in for the display title until `data` has one.
    update!(item { title: "A history of Babylon" }).await?;
    let third = item.snapshot(Some(ada.id)).await?;
    assert_eq!((third.title.as_str(), &third.data.0["title"]), ("A history of Babylon", &json!("A history of Babylon")));
    let fourth = item.save_fields(object(json!({ "title": "Babylon: rivers and kings" })), Some(ada.id)).await?;
    assert_eq!((fourth.title.as_str(), &fourth.data.0["title"]), ("A history of Babylon", &json!("Babylon: rivers and kings")));
    assert_eq!(item.expanded().await?["title"], json!("Babylon: rivers and kings"));
    assert_eq!(item.title, "A history of Babylon");
    Ok(())
}

#[laravel::test(app = create_app)]
async fn a_bundle_has_its_own_fields_and_the_ones_of_every_bundle() -> laravel::Result<()> {
    let ada = author().await?;
    article_bundle().await?;
    field("content_items", None, "summary", DataType::Text, json!({ "max_length": 20 })).await?;
    let mut level = field("content_items", Some("article"), "level", DataType::Select, json!({ "choices": ["beginner", "expert"] })).await?;
    update!(level { required: true, default_value: laravel::db::Json(json!("beginner")) }).await?;

    let registry = Registry::load("content_items", Some("article")).await?;
    assert_eq!(registry.fields().len(), 7);
    assert!(registry.field("level").expect("it is attached").required);
    assert!(Registry::load("content_items", Some("recipe")).await.is_err(), "the bundle isn't registered");

    // The default fills a field that was never set, and a required field can't be removed.
    let mut item = article(&ada, "babylon").await?;
    item.save_fields(object(json!({ "summary": "Rivers and kings" })), Some(ada.id)).await?;
    assert_eq!(item.data.0["level"], json!("beginner"));
    assert!(item.save_fields(object(json!({ "level": null })), None).await.is_err());
    assert!(item.save_fields(object(json!({ "level": "novice" })), None).await.is_err());
    assert!(item.save_fields(object(json!({ "summary": "Rivers, kings and the first cities" })), None).await.is_err());
    item.save_fields(object(json!({ "level": "expert" })), Some(ada.id)).await?;
    assert_eq!(item.revisions().await?.len(), 2);

    // A field that is deleted is no longer one of the bundle's.
    CustomField::named("summary").await?.expect("it exists").trash().await?;
    assert!(item.save_fields(object(json!({ "summary": "Short" })), None).await.is_err());
    Ok(())
}

#[laravel::test(app = create_app)]
async fn references_are_ids_in_the_field_data_and_are_indexed_and_expanded() -> laravel::Result<()> {
    let ada = author().await?;
    article_bundle().await?;
    let mut images = field("content_items", Some("article"), "related_images", DataType::Reference, json!({ "target": "media_items" })).await?;
    update!(images { cardinality: -1 }).await?;
    field("content_items", Some("article"), "sequel", DataType::Reference, json!({ "target": "content_items" })).await?;
    let gate = create!(MediaItem { author_id: ada.id, bundle: "image", title: "The Ishtar Gate" }).await?;
    let lion = create!(MediaItem { author_id: ada.id, bundle: "image", title: "A striding lion" }).await?;
    let uruk = article(&ada, "uruk").await?;
    let mut babylon = article(&ada, "babylon").await?;

    // The stored form is small: the ids in order, and whatever describes the relationship.
    let related = json!({ "label": "Related Pictures", "ids": [lion.id, gate.id] });
    babylon.save_fields(object(json!({ "related_images": related, "sequel": uruk.id, "published_on": "2026-12-28" })), Some(ada.id)).await?;
    assert_eq!(babylon.data.0["related_images"], related);
    assert_eq!(babylon.data.0["sequel"], json!({ "id": uruk.id }));

    // Read through the registry, text becomes a date and a reference becomes `fk` or `fks`.
    let fields = babylon.fields().await?;
    assert!(matches!(fields.get(&babylon.data.0, "published_on")?, Some(FieldValue::Date(date)) if date.month() == 12));
    assert_eq!(fields.get(&babylon.data.0, "related_images")?, Some(FieldValue::Fks(vec![lion.id, gate.id])));
    assert_eq!(fields.get(&babylon.data.0, "sequel")?, Some(FieldValue::Fk(uruk.id)));

    // The index says what to refresh when a nested entity changes.
    let parent = [("content_items".to_owned(), babylon.id)];
    assert_eq!(dependents("media_items", gate.id).await?, parent);
    assert_eq!(dependents("content_items", uruk.id).await?, parent);
    assert!(dependents("content_items", babylon.id).await?.is_empty());

    // Expanded for the frontend, each reference has what it points at, in the stored order.
    let expanded = babylon.expanded().await?;
    assert_eq!(expanded["title"], json!("Babylonian history"));
    assert_eq!(expanded["related_images"]["label"], json!("Related Pictures"));
    assert_eq!(expanded["related_images"]["items"][0]["title"], json!("A striding lion"));
    assert_eq!(expanded["related_images"]["items"][1]["id"], json!(gate.id));
    assert_eq!(expanded["sequel"]["item"]["slug"], json!("uruk"));

    // An id that isn't in the target table is refused, and the index follows each save.
    assert!(babylon.save_fields(object(json!({ "sequel": uruk.id + 1000 })), None).await.is_err());
    babylon.save_fields(object(json!({ "related_images": [gate.id], "sequel": null })), Some(ada.id)).await?;
    assert!(dependents("media_items", lion.id).await?.is_empty());
    assert!(dependents("content_items", uruk.id).await?.is_empty());
    assert_eq!(babylon.data.0["related_images"], json!({ "ids": [gate.id] }));
    Ok(())
}

#[laravel::test(app = create_app)]
async fn versions_are_one_per_language_and_context() -> laravel::Result<()> {
    let ada = author().await?;
    article_bundle().await?;
    let item = article(&ada, "babylon").await?;

    let spanish = item.put_version("es", "", object(json!({ "title": "Historia de Babilonia" })), Some(ada.id)).await?;
    let mexico = item.put_version("es", "site:mx", object(json!({ "title": "Historia babilónica" })), Some(ada.id)).await?;
    assert_ne!(spanish.id, mexico.id);

    // Putting it again replaces the data of the same row.
    let again = item.put_version("es", "", object(json!({ "title": "Historia de Babilonia", "reading_mins": "8" })), Some(ada.id)).await?;
    assert_eq!(again.id, spanish.id);
    assert!(item.put_version("es", "", object(json!({ "subtitle": "Ríos y reyes" })), None).await.is_err(), "it isn't a field of the bundle");
    assert_eq!(item.version("es", "").await?.expect("it exists").data.0["reading_mins"], json!(8));
    assert_eq!(item.version("es", "site:mx").await?.expect("it exists").data.0["title"], json!("Historia babilónica"));
    assert!(item.version("fr", "").await?.is_none());

    // Each version keeps its own revisions, apart from the item's and from each other's.
    let revisions = again.revisions().await?;
    assert_eq!(revisions.len(), 2);
    assert_eq!((revisions[0].lang.as_str(), &revisions[0].data.0["reading_mins"]), ("es", &json!(8)));
    assert!(!revisions[1].data.0.contains_key("reading_mins"));
    assert_eq!(mexico.revisions().await?.len(), 1);
    assert!(item.revisions().await?.is_empty());
    Ok(())
}

#[laravel::test(app = create_app)]
async fn a_deleted_item_frees_its_slug_and_keeps_its_owner() -> laravel::Result<()> {
    let ada = author().await?;
    let item = article(&ada, "babylon").await?;
    assert!(article(&ada, "babylon").await.is_err(), "a live slug is unique in its bundle and language");

    assert_eq!(item.owners(), [ada.id]);
    assert_eq!(ContentItem::GROUP, "content_items");
    let item = item.trash().await?;
    assert_eq!(ContentItem::query().scope(ContentItem::without_trashed).count().await?, 0);
    let replacement = article(&ada, "babylon").await?;
    assert_ne!(replacement.id, item.id);
    Ok(())
}
