//! Media: assets, file versions, revisions, and the index of where an asset is used.

mod common;

use common::{article, article_bundle, author, bundle, create_app, field, object};
use laravel::db;
use laravel::model::{create, update};
use multiweb_cms::{DataType, MediaItem, NewFile};
use serde_json::json;

fn jpeg(uri: &str, size: i64) -> NewFile {
    NewFile {
        storage: "local".into(),
        uri: uri.into(),
        original_name: Some("Ishtar Gate.jpg".into()),
        mime: Some("image/jpeg".into()),
        size: Some(size),
        attributes: object(json!({ "width": 1600, "height": 900 })),
        ..NewFile::default()
    }
}

#[laravel::test(app = create_app)]
async fn replacing_a_file_adds_a_version_and_revisions_pin_the_one_they_had() -> laravel::Result<()> {
    let ada = author().await?;
    bundle("media_items", "image").await?;
    field("media_items", None, "credit", DataType::Text, json!({})).await?;
    let mut image = create!(MediaItem { author_id: ada.id, bundle: "image", title: "The Ishtar Gate" }).await?;
    assert_eq!((image.source.as_str(), image.status.as_str()), ("local", "active"));

    let first_file = image.add_file(jpeg("2026/12/ishtar-gate.jpg", 482_113)).await?;
    let first = image.save_fields(object(json!({ "credit": "Pergamon Museum" })), Some(ada.id)).await?;
    assert_eq!((first_file.version, first.file_id), (1, Some(first_file.id)));
    assert_eq!(first.data.0["title"], json!("The Ishtar Gate"));
    assert_eq!(first.data.0["credit"], json!("Pergamon Museum"));

    // The asset keeps its id; the new file becomes the current one and the old one stays.
    let second_file = image.add_file(jpeg("2026/12/ishtar-gate-v2.jpg", 512_000)).await?;
    update!(image { title: "The Ishtar Gate, restored" }).await?;
    let second = image.snapshot(Some(ada.id)).await?;
    assert_eq!(second_file.version, 2);
    assert_eq!(image.current_file().await?.expect("it has one").uri, "2026/12/ishtar-gate-v2.jpg");
    let revisions = image.revisions().await?;
    assert_eq!(revisions.iter().map(|revision| revision.file_id).collect::<Vec<_>>(), [Some(second_file.id), Some(first_file.id)]);
    assert_eq!(revisions[1].title.as_deref(), Some("The Ishtar Gate"));
    assert_eq!(second.data.0["credit"], json!("Pergamon Museum"));
    Ok(())
}

#[laravel::test(app = create_app)]
async fn saving_content_indexes_the_media_it_uses() -> laravel::Result<()> {
    let ada = author().await?;
    article_bundle().await?;
    let gate = create!(MediaItem { author_id: ada.id, bundle: "image", title: "The Ishtar Gate" }).await?;
    let lion = create!(MediaItem { author_id: ada.id, bundle: "image", title: "A striding lion" }).await?;
    let mut babylon = article(&ada, "babylon").await?;
    let mut uruk = article(&ada, "uruk").await?;

    // A usage is a small value in the content's own field data, with optional overrides. One in
    // rich text is found as well as one in a field of its own.
    let mut hero = gate.usage();
    hero["role"] = json!("hero");
    hero["caption"] = json!("The gate as rebuilt in Berlin");
    let inline = lion.usage();
    babylon
        .save_fields(
            object(json!({ "hero": hero, "body": { "root": { "children": [{ "type": "paragraph" }, { "type": "media", "media": inline }] } } })),
            Some(ada.id),
        )
        .await?;
    uruk.save_fields(object(json!({ "gallery": [gate.usage(), lion.usage()] })), Some(ada.id)).await?;

    assert_eq!(gate.used_by().await?, [("content_items".to_owned(), babylon.id), ("content_items".to_owned(), uruk.id)]);
    let slots = db::query!("select slot, role, weight from media_usages order by entity_id, slot, weight").select().await?;
    let slots: Vec<(String, String, i32)> =
        slots.iter().map(|row| Ok((row.try_get("slot")?, row.try_get("role")?, row.try_get("weight")?))).collect::<laravel::Result<_>>()?;
    let expected = [("body", "inline", 0), ("hero", "hero", 0), ("gallery", "inline", 0), ("gallery", "inline", 1)];
    assert_eq!(slots.iter().map(|(slot, role, weight)| (slot.as_str(), role.as_str(), *weight)).collect::<Vec<_>>(), expected);

    // The index follows each save: removing a field removes its usages.
    babylon.save_fields(object(json!({ "hero": null })), Some(ada.id)).await?;
    assert_eq!(gate.used_by().await?, [("content_items".to_owned(), uruk.id)]);

    // A translation repeats a usage, with its own caption, and is indexed beside the original.
    let mut translated = babylon.data.0["body"].clone();
    translated["root"]["children"][1]["media"]["caption"] = json!("Un león");
    let spanish = babylon.put_version("es", "", object(json!({ "title": "Babilonia", "body": translated })), Some(ada.id)).await?;
    let version_id = spanish.id;
    let indexed = db::query!("select count(*) from media_usages where version_id = {version_id}").scalar::<i64>().await?;
    assert_eq!(indexed, Some(1));
    assert_eq!(lion.used_by().await?.len(), 2);

    // A usage of something that isn't a media item, or without a real id, is refused and changes nothing.
    let before = babylon.revisions().await?.len();
    assert!(babylon.save_fields(object(json!({ "hero": { "usage_id": "7c1e", "item": gate.id } })), None).await.is_err());
    let mut missing = gate.usage();
    missing["item"] = json!(gate.id + 1000);
    assert!(babylon.save_fields(object(json!({ "hero": missing })), None).await.is_err());
    assert_eq!(babylon.revisions().await?.len(), before);
    Ok(())
}
