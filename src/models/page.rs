//! Pages, and the placements that put content items and blocks on them.

use account_manager::{ContextRef, CurrentUser, Resource};
use laravel::db::{self, Json};
use laravel::model::{create, model, update};
use laravel::time::Timestamp;
use laravel_jsonb::HasJsonInfo;
use serde_json::{Map, Value, json};
use soft_deletes::{SoftDeletes, soft_deletes};

use super::{ContentItem, Tree};
use super::field::Registry;
use super::reference::sync_references;

/// Everything available at one address that can be bookmarked or reached from a menu: a URL
/// alias with a title, menu entries, access control, any number of content items, and blocks such
/// as a secondary menu, a search bar or links to related content. A content item isn't a page,
/// though a page often shows just one. It holds no content itself; `info` is context it passes
/// to its content, such as
/// a layout.
#[model]
pub struct Page {
    pub id: i64,
    pub author_id: Option<i64>,
    /// The URL alias, such as `/about/team`. Normalise it with [`normalise_path`].
    pub path: String,
    pub title: String,
    #[default]
    pub status: String,
    /// Who may see the page: `{"roles": ["member", "editor"]}`. Empty means everyone.
    #[default]
    pub access: Json<Map<String, Value>>,
    /// Sparse: a title override, a meta description, a sharing image.
    #[default]
    pub seo: Json<Map<String, Value>>,
    #[default]
    pub info: Json<Map<String, Value>>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    pub deleted_at: Option<Timestamp>,
}

soft_deletes!(Page);

impl HasJsonInfo for Page {
    fn info_key(&self) -> i64 {
        self.id
    }
}

impl Resource for Page {
    const GROUP: &'static str = "pages";

    fn owners(&self) -> Vec<i64> {
        self.author_id.into_iter().collect()
    }

    fn contexts(&self) -> Vec<ContextRef> {
        Vec::new()
    }
}

/// A path as pages store it: one leading slash, no trailing slash, no empty segments, and no query
/// or fragment. `about//team/` becomes `/about/team`, and the home page is `/`.
pub fn normalise_path(path: &str) -> String {
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let segments: Vec<&str> = path.split('/').map(str::trim).filter(|segment| !segment.is_empty()).collect();
    format!("/{}", segments.join("/"))
}

impl Page {
    /// Sets the custom fields in `input`, removes the `null` ones and keeps the rest. A page's
    /// fields are the ones attached to `pages` for every bundle, since pages have none.
    ///
    /// # Errors
    /// With a `422` that names each refused field.
    pub async fn save_fields(&mut self, input: Map<String, Value>) -> laravel::Result<()> {
        let fields = Registry::load("pages", None).await?;
        let page = &*self;
        let info = db::transaction(async |_| {
            let info = fields.save(page, &page.info.0, input, &[]).await?;
            sync_references(&fields, "pages", page.id, None, &info).await?;
            Ok(info)
        })
        .await?;
        self.info = Json(info);
        Ok(())
    }

    /// The live page at a path, whatever its status.
    pub async fn at(path: &str) -> laravel::Result<Option<Page>> {
        Page::query().scope(Page::without_trashed).filter(Page::path.eq(normalise_path(path))).first().await
    }

    /// The roles that may see the page. Empty means everyone.
    pub fn roles(&self) -> Vec<&str> {
        match self.access.0.get("roles") {
            Some(Value::Array(roles)) => roles.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        }
    }

    /// Whether `user` may see the page: it has no roles, or the user has one of them or is a
    /// superadmin. Every signed-in user has the `authenticated` role, so that role alone means
    /// "members only". The page's `status` is a separate question.
    pub fn allows(&self, user: Option<&CurrentUser>) -> bool {
        let roles = self.roles();
        roles.is_empty() || user.is_some_and(|user| user.is_superadmin || roles.iter().any(|role| user.has_role(role)))
    }

    /// Puts a content item at the end of a region of this page. `ownership` is `inline` when the
    /// item belongs to this page alone, as a blog post does to its own page, or `ref` when it is
    /// shared.
    ///
    /// # Errors
    /// With a `422` when the ownership isn't one of those, or the item is owned by another place.
    pub async fn place(&self, item: &ContentItem, region: &str, ownership: &str) -> laravel::Result<Placement> {
        self.place_as(item, region, ownership, false).await
    }

    /// Places the item the page is about, as a detail page has: an article's page, a product's.
    /// The page's links to other versions follow it. A landing page needn't have one.
    ///
    /// # Errors
    /// As [`Page::place`], and with a `422` when the page already has a main item.
    pub async fn place_main(&self, item: &ContentItem, region: &str, ownership: &str) -> laravel::Result<Placement> {
        self.place_as(item, region, ownership, true).await
    }

    /// The item the page is about, when it has one and it is live.
    pub async fn main(&self) -> laravel::Result<Option<ContentItem>> {
        Ok(self.content(None).await?.into_iter().find(|(placement, _)| placement.is_main).map(|(_, item)| item))
    }

    async fn place_as(&self, item: &ContentItem, region: &str, ownership: &str, is_main: bool) -> laravel::Result<Placement> {
        if !matches!(ownership, "inline" | "ref") {
            return Err(laravel::abort(422));
        }
        let item_id = item.id;
        db::transaction(async |_| {
            // An item that a placement owns belongs to that one place.
            let owned: Option<bool> = db::query!(
                "select exists(select 1 from placements where target_type = 'content_item' and target_id = {item_id}
                 and (ownership = 'inline' or {ownership} = 'inline'))"
            )
            .scalar()
            .await?;
            if owned == Some(true) {
                return Err(laravel::abort(422));
            }
            let page_id = self.id;
            let has_main: Option<bool> = db::query!("select exists(select 1 from placements where page_id = {page_id} and is_main)").scalar().await?;
            if is_main && has_main == Some(true) {
                return Err(laravel::abort(422));
            }
            let weight = self.next_weight(region).await?;
            create!(Placement { page_id, region, weight, ownership, target_type: "content_item", target_id: item_id, is_main }).await
        })
        .await
    }

    /// Puts a block at the end of a region: something the page works out when it is shown, and
    /// not content of its own. `kind` is one of [`BLOCKS`], and `settings` are the editor's rules
    /// for it, such as `{"tree": "main"}` for a menu or `{"contexts": ["technical"]}` for the
    /// links to other versions.
    ///
    /// # Errors
    /// With a `422` when the kind isn't a block.
    pub async fn place_block(&self, kind: &str, region: &str, settings: Map<String, Value>) -> laravel::Result<Placement> {
        if !BLOCKS.contains(&kind) {
            return Err(laravel::abort(422));
        }
        db::transaction(async |_| {
            let weight = self.next_weight(region).await?;
            create!(Placement { page_id: self.id, region, weight, target_type: kind, target_data: Json(settings) }).await
        })
        .await
    }

    async fn next_weight(&self, region: &str) -> laravel::Result<i32> {
        let id = self.id;
        let next: Option<i32> = db::query!("select coalesce(max(weight) + 1, 0) from placements where page_id = {id} and region = {region}").scalar().await?;
        Ok(next.unwrap_or(0))
    }

    /// Everything placed on the page, content and blocks, by region and then in order.
    pub async fn layout(&self) -> laravel::Result<Vec<Placement>> {
        Placement::query()
            .filter(Placement::page_id.eq(self.id))
            .order_by(Placement::region.asc())
            .order_by(Placement::weight.asc())
            .order_by(Placement::id.asc())
            .get()
            .await
    }

    /// The page's live content items with their placements, in order, for one region or all.
    pub async fn content(&self, region: Option<&str>) -> laravel::Result<Vec<(Placement, ContentItem)>> {
        let placements = self.layout().await?.into_iter().filter(|placement| placement.target_type == "content_item");
        let placements: Vec<Placement> = placements.filter(|placement| region.is_none_or(|region| placement.region == region)).collect();
        let ids: Vec<i64> = placements.iter().filter_map(|placement| placement.target_id).collect();
        let items = ContentItem::query().scope(ContentItem::without_trashed).filter(ContentItem::id.is_in(&ids)).get().await?;
        // An item can be placed twice on one page, so it is cloned and not taken.
        let find = |placement: &Placement| items.iter().find(|item| Some(item.id) == placement.target_id).cloned();
        Ok(placements.into_iter().filter_map(|placement| find(&placement).map(|item| (placement, item))).collect())
    }

    /// Everything available at the page's address, as the frontend gets it: the page's own
    /// columns, `main` (the id of the item the page is about, or `null`), and `regions`, each a
    /// list of components in order. A content item comes expanded, with the `display` mode it is
    /// shown in; a menu comes with its entries nested; the links to other versions come from the
    /// main item, or from all the page's content when it has none; the other blocks come with
    /// their settings, for the frontend or a later resolver.
    ///
    /// A menu's settings are `tree`, and optionally `parent` and `depth`. `parent` is an entry's
    /// id, or `"page"` for the entry that leads to this page, which gives a section's landing
    /// page a mega menu of its subsections.
    pub async fn assemble(&self) -> laravel::Result<Map<String, Value>> {
        let content = self.content(None).await?;
        let main = content.iter().find(|(placement, _)| placement.is_main).map(|(_, item)| item.id);
        let mut regions: Map<String, Value> = Map::new();
        for placement in self.layout().await? {
            let settings = &placement.target_data.0;
            let mut component = Map::new();
            component.insert("type".to_owned(), json!(placement.target_type));
            component.insert("placement".to_owned(), json!(placement.id));
            component.insert("context".to_owned(), Value::Object(placement.context.0.clone()));
            match placement.target_type.as_str() {
                "content_item" => {
                    // A deleted item leaves no component.
                    let Some((_, item)) = content.iter().find(|(placed, _)| placed.id == placement.id) else {
                        continue;
                    };
                    component.insert("display".to_owned(), json!(placement.display));
                    component.insert("main".to_owned(), json!(placement.is_main));
                    component.insert("item".to_owned(), Value::Object(item.expanded().await?));
                }
                "menu" => {
                    let name = settings.get("tree").and_then(Value::as_str).unwrap_or_default();
                    let depth = settings.get("depth").and_then(Value::as_u64);
                    let entries = match Tree::named(name).await? {
                        Some(tree) => match settings.get("parent") {
                            None | Some(Value::Null) => tree.menu(None, depth).await?,
                            Some(parent) => {
                                let parent = match parent.as_i64() {
                                    Some(id) => Some(id),
                                    None => self.menu_entries().await?.into_iter().find(|entry| entry.tree_id == tree.id).map(|entry| entry.id),
                                };
                                // A parent that isn't there has nothing under it.
                                match parent {
                                    Some(parent) => tree.menu(Some(parent), depth).await?,
                                    None => Vec::new(),
                                }
                            }
                        },
                        None => Vec::new(),
                    };
                    component.insert("tree".to_owned(), json!(name));
                    component.insert("entries".to_owned(), Value::Array(entries));
                }
                "versions" => {
                    let allowed = |key: &str, value: &str| match settings.get(key).and_then(Value::as_array) {
                        Some(list) => list.iter().any(|entry| entry.as_str() == Some(value)),
                        None => true,
                    };
                    let mut links = Vec::new();
                    for (_, item) in content.iter().filter(|(placement, _)| main.is_none() || placement.is_main) {
                        for version in item.versions().await? {
                            if allowed("langs", &version.lang) && allowed("contexts", &version.context) {
                                let title = version.data.0.get("title").and_then(Value::as_str).unwrap_or(&item.title);
                                links.push(json!({ "item": item.id, "lang": version.lang, "context": version.context, "title": title }));
                            }
                        }
                    }
                    component.insert("links".to_owned(), Value::Array(links));
                }
                _ => drop(component.insert("settings".to_owned(), Value::Object(settings.clone()))),
            }
            let region = regions.entry(placement.region.clone()).or_insert_with(|| Value::Array(Vec::new()));
            if let Value::Array(components) = region {
                components.push(Value::Object(component));
            }
        }
        let mut page = self.document().map_err(|_| laravel::abort(500))?;
        page.insert("main".to_owned(), json!(main));
        page.insert("regions".to_owned(), Value::Object(regions));
        Ok(page)
    }

    /// The menu entries that lead to this page.
    pub async fn menu_entries(&self) -> laravel::Result<Vec<super::TreeNode>> {
        super::TreeNode::targeting("page", self.id).await
    }
}

/// The blocks a page can hold beside content items. In Drupal these would be blocks and views.
///
/// - `menu`: the entries of a tree, such as a secondary menu.
/// - `search`: a search bar.
/// - `related`: previews of related content, chosen by the editor's rules.
/// - `versions`: quick links to the same content in other languages or for other audiences.
/// - `view`: a saved query.
/// - `link`: a link that isn't content.
pub const BLOCKS: [&str; 6] = ["menu", "search", "related", "versions", "view", "link"];

impl ContentItem {
    /// Where this item is used: the placements that show it on pages.
    pub async fn placements(&self) -> laravel::Result<Vec<Placement>> {
        Placement::query()
            .filter(Placement::target_type.eq("content_item"))
            .filter(Placement::target_id.eq(self.id))
            .order_by(Placement::id.asc())
            .get()
            .await
    }
}

/// One thing placed on a page: a content item, or a block.
#[model]
pub struct Placement {
    pub id: i64,
    pub page_id: i64,
    #[default]
    pub region: String,
    #[default]
    pub weight: i32,
    /// `inline`: the placement owns the item. `ref`: the item is shared.
    #[default]
    pub ownership: String,
    /// `content_item`, or one of [`BLOCKS`].
    #[default]
    pub target_type: String,
    /// The content item, when it is one.
    pub target_id: Option<i64>,
    /// A block's settings: the editor's rules for what it shows.
    #[default]
    pub target_data: Json<Map<String, Value>>,
    /// Overrides for this place only, such as styling or visibility.
    #[default]
    pub context: Json<Map<String, Value>>,
    /// The mode a content item is shown in here: `full`, or another such as `compact` or `teaser`.
    #[default]
    pub display: String,
    /// Whether this is the item the page is about. At most one placement of a page is.
    #[default]
    pub is_main: bool,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl Placement {
    /// Sets the mode the item is shown in at this place, such as `teaser` for a featured article
    /// on a landing page. The frontend decides what each mode shows.
    ///
    /// # Errors
    /// With a `422` when the mode isn't a short lower-case name.
    pub async fn display_as(&mut self, mode: &str) -> laravel::Result<()> {
        let named = !mode.is_empty() && mode.len() <= 32 && mode.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !named || self.target_type != "content_item" {
            return Err(laravel::abort(422));
        }
        let placement = self;
        update!(placement { display: mode }).await?;
        Ok(())
    }

    /// Removes the placement. An item that it owns (`inline`) is deleted with it, softly; a shared
    /// one stays.
    pub async fn remove(self) -> laravel::Result<()> {
        db::transaction(async |_| {
            if self.ownership == "inline"
                && self.target_type == "content_item"
                && let Some(item) = ContentItem::find(self.target_id.unwrap_or_default()).await?
            {
                item.trash().await?;
            }
            self.delete().await
        })
        .await
    }
}
