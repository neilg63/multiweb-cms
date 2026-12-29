//! Pages, the content items and blocks placed on them, menus and access.

mod common;

use account_manager::models::{Role, RoleUser};
use account_manager::{AuthMethod, CurrentUser};
use common::{article, article_bundle, author, create_app, item, object};
use laravel::model::create;
use multiweb_cms::models::normalise_path;
use multiweb_cms::{ContentItem, Page, Tree, dependents};
use serde_json::json;
use soft_deletes::SoftDeletes;

fn titles(placed: &[(multiweb_cms::Placement, ContentItem)]) -> Vec<&str> {
    placed.iter().map(|(_, item)| item.title.as_str()).collect()
}

#[laravel::test(app = create_app)]
async fn a_page_is_an_alias_that_shows_any_number_of_content_items() -> laravel::Result<()> {
    let ada = author().await?;
    assert_eq!(normalise_path("about//team/?tab=1"), "/about/team");
    assert_eq!(normalise_path(""), "/");
    let page = create!(Page { author_id: ada.id, path: normalise_path("/history/"), title: "History" }).await?;
    let other = create!(Page { author_id: ada.id, path: "/courses", title: "Courses" }).await?;
    assert_eq!(Page::at("history").await?.expect("it is found").id, page.id);
    assert!(create!(Page { path: "/history", title: "Again" }).await.is_err(), "a live path is unique");

    let hero = item(&ada, "hero", "history-hero", "Hero").await?;
    let course = item(&ada, "course", "babylon", "Babylonian history").await?;
    let lesson = item(&ada, "lesson", "cuneiform", "Cuneiform").await?;
    let promo = item(&ada, "promo", "newsletter", "Newsletter").await?;

    // Any number of items, in order within a region. A shared one can be on several pages.
    page.place(&hero, "main", "inline").await?;
    page.place(&course, "main", "ref").await?;
    page.place(&promo, "aside", "ref").await?;
    other.place(&promo, "aside", "ref").await?;
    assert_eq!(titles(&page.content(Some("main")).await?), ["Hero", "Babylonian history"]);
    assert_eq!(titles(&page.content(None).await?), ["Newsletter", "Hero", "Babylonian history"]);
    assert_eq!(promo.placements().await?.len(), 2);
    assert_eq!(dependents("content_items", promo.id).await?, [("pages".to_owned(), page.id), ("pages".to_owned(), other.id)]);

    // An item that a placement owns belongs to that one place.
    assert!(other.place(&hero, "main", "ref").await.is_err());
    assert!(other.place(&course, "main", "inline").await.is_err());
    assert!(page.place(&lesson, "main", "shared").await.is_err());

    // A deleted item drops out of what is shown. Removing a placement deletes the item only if
    // the placement owned it.
    let promo = promo.trash().await?;
    assert_eq!(titles(&page.content(None).await?), ["Hero", "Babylonian history"]);
    for (placement, _) in page.content(None).await? {
        placement.remove().await?;
    }
    assert!(ContentItem::find(hero.id).await?.expect("the row stays").is_trashed());
    assert!(!ContentItem::find(course.id).await?.expect("the row stays").is_trashed());
    assert_eq!(promo.placements().await?.len(), 2);
    Ok(())
}

#[laravel::test(app = create_app)]
async fn a_page_holds_blocks_beside_its_content_and_is_assembled_for_the_frontend() -> laravel::Result<()> {
    let ada = author().await?;
    article_bundle().await?;
    let menu = create!(Tree { machine_name: "blog", label: "Blog", purpose: "menu" }).await?;
    menu.add(None, "Archive", object(json!({ "type": "link", "uri": "/blog/archive" }))).await?;

    // A simple blog: one page for one post, with what goes around it.
    let mut post = article(&ada, "disclaimer").await?;
    post.save_fields(object(json!({ "title": "Our disclaimer", "reading_mins": 4 })), Some(ada.id)).await?;
    post.put_version("es", "", object(json!({ "title": "Aviso legal" })), Some(ada.id)).await?;
    post.put_version("en", "au", object(json!({ "title": "Our disclaimer (Australia)" })), Some(ada.id)).await?;
    post.put_version("en", "technical", object(json!({ "title": "Disclaimer: the full terms" })), Some(ada.id)).await?;
    let page = create!(Page { author_id: ada.id, path: "/blog/disclaimer", title: "Disclaimer" }).await?;
    page.place_main(&post, "main", "inline").await?;
    assert!(page.place_main(&article(&ada, "another").await?, "main", "ref").await.is_err(), "a page has one main item");
    assert_eq!(page.main().await?.expect("it has one").id, post.id);
    page.place_block("versions", "main", object(json!({ "contexts": ["", "technical"] }))).await?;
    page.place_block("related", "main", object(json!({ "bundle": "article", "limit": 3 }))).await?;
    page.place_block("menu", "aside", object(json!({ "tree": "blog" }))).await?;
    page.place_block("search", "aside", object(json!({}))).await?;
    assert!(page.place_block("carousel", "aside", object(json!({}))).await.is_err(), "it isn't a kind of block");
    assert_eq!(page.layout().await?.len(), 5);
    assert_eq!(page.content(None).await?.len(), 1);

    let assembled = page.assemble().await?;
    assert_eq!(assembled["path"], json!("/blog/disclaimer"));
    let main = assembled["regions"]["main"].as_array().expect("a list");
    assert_eq!(main.iter().map(|component| component["type"].as_str().unwrap_or_default()).collect::<Vec<_>>(), ["content_item", "versions", "related"]);
    assert_eq!(main[0]["item"]["title"], json!("Our disclaimer"));
    assert_eq!((&assembled["main"], &main[0]["main"], &main[0]["display"]), (&json!(post.id), &json!(true), &json!("full")));
    assert_eq!(main[0]["item"]["reading_mins"], json!(4));

    // The editor's rule keeps the Australian version out of the quick links.
    let links: Vec<(&str, &str, &str)> = main[1]["links"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|link| (link["lang"].as_str().unwrap_or_default(), link["context"].as_str().unwrap_or_default(), link["title"].as_str().unwrap_or_default()))
        .collect();
    assert_eq!(links, [("en", "technical", "Disclaimer: the full terms"), ("es", "", "Aviso legal")]);
    assert_eq!(main[2]["settings"], json!({ "bundle": "article", "limit": 3 }));

    let aside = assembled["regions"]["aside"].as_array().expect("a list");
    assert_eq!(aside[0]["entries"][0]["label"], json!("Archive"));
    assert_eq!(aside[1]["type"], json!("search"));
    Ok(())
}

#[laravel::test(app = create_app)]
async fn a_landing_page_has_an_introduction_featured_items_and_a_menu_of_its_subsections() -> laravel::Result<()> {
    let ada = author().await?;
    article_bundle().await?;
    let landing = create!(Page { author_id: ada.id, path: "/courses", title: "Courses" }).await?;
    let history = create!(Page { path: "/courses/history", title: "History" }).await?;
    let science = create!(Page { path: "/courses/science", title: "Science" }).await?;
    let babylon = create!(Page { path: "/courses/history/babylon", title: "Babylon" }).await?;

    let menu = create!(Tree { machine_name: "main", label: "Main menu", purpose: "menu" }).await?;
    menu.add(None, "Home", object(json!({ "type": "link", "uri": "/" }))).await?;
    let courses = menu.add_page(None, "Courses", &landing).await?;
    let history_entry = menu.add_page(Some(&courses), "History", &history).await?;
    menu.add_page(Some(&courses), "Science", &science).await?;
    let babylon_entry = menu.add_page(Some(&history_entry), "Babylon", &babylon).await?;
    menu.add(Some(&babylon_entry), "Cuneiform", object(json!({ "type": "link", "uri": "/courses/history/babylon#cuneiform" }))).await?;

    // The section's introduction is the page's own; the featured articles are shared, and shown
    // here as teasers. Nothing is the main item.
    common::bundle("content_items", "intro").await?;
    let intro = item(&ada, "intro", "courses-intro", "About our courses").await?;
    landing.place(&intro, "intro", "inline").await?;
    for slug in ["first", "second"] {
        let mut featured = landing.place(&article(&ada, slug).await?, "featured", "ref").await?;
        featured.display_as("teaser").await?;
        assert!(featured.display_as("Not a mode").await.is_err());
    }
    landing.place_block("menu", "nav", object(json!({ "tree": "main", "parent": "page", "depth": 2 }))).await?;
    landing.place_block("versions", "nav", object(json!({}))).await?;
    assert!(landing.main().await?.is_none());

    let assembled = landing.assemble().await?;
    assert_eq!(assembled["main"], json!(null));
    let featured = assembled["regions"]["featured"].as_array().expect("a list");
    assert_eq!(featured.iter().map(|component| (&component["display"], &component["main"])).collect::<Vec<_>>(), [(&json!("teaser"), &json!(false)); 2]);
    assert_eq!(assembled["regions"]["intro"][0]["display"], json!("full"));

    // The subsections, and what is under each, but no deeper.
    let entries = &assembled["regions"]["nav"][0]["entries"];
    let labels = |entries: &serde_json::Value| entries.as_array().expect("a list").iter().map(|entry| entry["label"].as_str().unwrap_or_default().to_owned()).collect::<Vec<_>>();
    assert_eq!(labels(entries), ["History", "Science"]);
    assert_eq!(entries[0]["path"], json!("/courses/history"));
    assert_eq!(labels(&entries[0]["children"]), ["Babylon"]);
    assert_eq!(entries[0]["children"][0]["children"], json!([]));

    // The whole menu nests from the top, and a page that isn't in it has no section menu.
    let whole = menu.menu(None, None).await?;
    assert_eq!(whole[1]["children"][0]["children"][0]["children"][0]["label"], json!("Cuneiform"));
    babylon.place_block("menu", "nav", object(json!({ "tree": "footer", "parent": "page" }))).await?;
    assert_eq!(babylon.assemble().await?["regions"]["nav"][0]["entries"], json!([]));
    Ok(())
}

#[laravel::test(app = create_app)]
async fn menu_entries_lead_to_pages_and_move_with_what_is_under_them() -> laravel::Result<()> {
    let about = create!(Page { path: "/about", title: "About" }).await?;
    let team = create!(Page { path: "/about/team", title: "Team" }).await?;
    let menu = create!(Tree { machine_name: "main", label: "Main menu", purpose: "menu" }).await?;
    let footer = create!(Tree { machine_name: "footer", label: "Footer", purpose: "menu" }).await?;

    let home = menu.add(None, "Home", object(json!({ "type": "link", "uri": "/" }))).await?;
    let about_entry = menu.add_page(None, "About us", &about).await?;
    let mut team_entry = menu.add_page(Some(&about_entry), "The team", &team).await?;
    let ada_entry = menu.add(Some(&team_entry), "Ada", object(json!({ "type": "link", "uri": "/about/team#ada" }))).await?;
    footer.add_page(None, "Who we are", &about).await?;

    let labels = |nodes: &[multiweb_cms::TreeNode]| nodes.iter().map(|node| node.label.clone()).collect::<Vec<_>>();
    assert_eq!(labels(&Tree::named("main").await?.expect("it exists").nodes().await?), ["Home", "About us", "The team", "Ada"]);
    assert_eq!(labels(&about_entry.descendants().await?), ["The team", "Ada"]);
    assert_eq!(labels(&ada_entry.ancestors().await?), ["About us", "The team"]);
    // A page knows its entries, in every menu.
    assert_eq!(labels(&about.menu_entries().await?), ["About us", "Who we are"]);

    // Moving an entry takes what is under it along.
    team_entry.move_to(Some(&home)).await?;
    assert_eq!(labels(&ada_entry.ancestors().await?), ["Home", "The team"]);
    assert!(about_entry.descendants().await?.is_empty());
    assert_eq!((team_entry.parent_id, team_entry.weight), (Some(home.id), 0));
    Ok(())
}

#[laravel::test(app = create_app)]
async fn a_page_names_the_roles_that_may_see_it() -> laravel::Result<()> {
    let ada = author().await?;
    let editor = create!(Role { key: "editor", name: "Editor" }).await?;
    create!(RoleUser { role_id: editor.id, user_id: ada.id }).await?;
    let ada = CurrentUser::load(ada, AuthMethod::Session, None).await?;

    let open = create!(Page { path: "/", title: "Home" }).await?;
    let members = create!(Page { path: "/members", title: "Members", access: object(json!({ "roles": ["authenticated"] })) }).await?;
    let desk = create!(Page { path: "/desk", title: "Desk", access: object(json!({ "roles": ["editor", "publisher"] })) }).await?;
    let board = create!(Page { path: "/board", title: "Board", access: object(json!({ "roles": ["trustee"] })) }).await?;

    assert!(open.allows(None) && open.allows(Some(&ada)));
    assert!(!members.allows(None) && members.allows(Some(&ada)));
    assert!(!desk.allows(None) && desk.allows(Some(&ada)));
    assert!(!board.allows(Some(&ada)));
    assert_eq!(desk.roles(), ["editor", "publisher"]);
    Ok(())
}
