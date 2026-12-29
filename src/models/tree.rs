//! Trees and their nodes: menus now, hierarchical categories later.

use laravel::db::{self, Json, col};
use laravel::model::{create, model, update};
use laravel::time::Timestamp;
use serde_json::{Map, Value, json};
use soft_deletes::SoftDeletes;
use std::collections::HashMap;

/// A menu, or another hierarchy.
#[model]
pub struct Tree {
    pub id: i64,
    pub machine_name: String,
    pub label: String,
    /// `menu`, `category`, `media_library` or another the application defines.
    #[default]
    pub purpose: String,
    /// Whether its nodes have custom fields in `info`.
    #[default]
    pub fieldable: bool,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

/// An entry of a tree. The database keeps each node's ancestry in an `ltree` column, `path`, which
/// is why it isn't a field here: nothing writes it but the trigger.
#[model]
pub struct TreeNode {
    pub id: i64,
    pub tree_id: i64,
    pub parent_id: Option<i64>,
    #[default]
    pub weight: i32,
    pub label: String,
    /// Where a menu entry goes: `{"type": "page", "id": 12}`, `{"type": "link", "uri": "..."}`.
    #[default]
    pub target: Json<Map<String, Value>>,
    #[default]
    pub info: Json<Map<String, Value>>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl Tree {
    /// The tree with a machine name, such as `main`.
    pub async fn named(machine_name: &str) -> laravel::Result<Option<Tree>> {
        Tree::query().filter(Tree::machine_name.eq(machine_name)).first().await
    }

    /// Adds an entry at the end of its level: the top level, or under `parent`.
    pub async fn add(&self, parent: Option<&TreeNode>, label: &str, target: Map<String, Value>) -> laravel::Result<TreeNode> {
        let (tree_id, parent_id) = (self.id, parent.map(|parent| parent.id));
        db::transaction(async |_| {
            let next: Option<i32> =
                db::query!("select coalesce(max(weight) + 1, 0) from tree_nodes where tree_id = {tree_id} and parent_id is not distinct from {parent_id}")
                    .scalar()
                    .await?;
            create!(TreeNode { tree_id, parent_id, weight: next.unwrap_or(0), label, target: target }).await
        })
        .await
    }

    /// Adds an entry that leads to a page.
    pub async fn add_page(&self, parent: Option<&TreeNode>, label: &str, page: &super::Page) -> laravel::Result<TreeNode> {
        let Value::Object(target) = json!({ "type": "page", "id": page.id }) else { unreachable!() };
        self.add(parent, label, target).await
    }

    /// Every entry, parents before their children and each level in order, so a menu can be built
    /// in one pass by `parent_id`.
    pub async fn nodes(&self) -> laravel::Result<Vec<TreeNode>> {
        let tree_id = self.id;
        let rows = db::query!("select id from tree_nodes where tree_id = {tree_id} order by nlevel(path), weight, id").select().await?;
        let order: Vec<i64> = rows.iter().map(|row| row.try_get("id")).collect::<Result<_, _>>()?;
        in_order(order).await
    }

    /// The entries as a menu shows them: each with its `children` nested, and `path` when it
    /// leads to a live page. `parent` starts under one entry, for a section's own menu; `depth`
    /// limits the levels, so `2` gives a mega menu of subsections and what is under each.
    pub async fn menu(&self, parent: Option<i64>, depth: Option<u64>) -> laravel::Result<Vec<Value>> {
        let nodes = match parent {
            Some(id) => match TreeNode::query().filter(TreeNode::id.eq(id)).filter(TreeNode::tree_id.eq(self.id)).first().await? {
                Some(top) => top.descendants().await?,
                None => Vec::new(),
            },
            None => self.nodes().await?,
        };
        let page_ids: Vec<i64> = nodes.iter().filter_map(TreeNode::page_id).collect();
        let pages = super::Page::query().scope(super::Page::without_trashed).filter(super::Page::id.is_in(&page_ids)).get().await?;
        let paths: HashMap<i64, String> = pages.into_iter().map(|page| (page.id, page.path)).collect();
        Ok(nest(&nodes, parent, depth, &paths))
    }
}

/// The entries under `parent`, in order, each with its own children, down to `depth` levels.
fn nest(nodes: &[TreeNode], parent: Option<i64>, depth: Option<u64>, paths: &HashMap<i64, String>) -> Vec<Value> {
    if depth == Some(0) {
        return Vec::new();
    }
    let level = nodes.iter().filter(|node| node.parent_id == parent);
    level
        .map(|node| {
            let mut entry = json!({ "id": node.id, "label": node.label, "target": node.target.0, "info": node.info.0 });
            if let Some(path) = node.page_id().and_then(|id| paths.get(&id)) {
                entry["path"] = json!(path);
            }
            entry["children"] = Value::Array(nest(nodes, Some(node.id), depth.map(|depth| depth - 1), paths));
            entry
        })
        .collect()
}

async fn in_order(ids: Vec<i64>) -> laravel::Result<Vec<TreeNode>> {
    let mut nodes = TreeNode::query().filter(TreeNode::id.is_in(&ids)).get().await?;
    nodes.sort_by_key(|node| ids.iter().position(|id| *id == node.id));
    Ok(nodes)
}

impl TreeNode {
    /// The page the entry leads to, when its target is one.
    pub fn page_id(&self) -> Option<i64> {
        (self.target.0.get("type").and_then(Value::as_str) == Some("page")).then(|| self.target.0.get("id").and_then(Value::as_i64)).flatten()
    }

    /// The entries whose target is `{"type": kind, "id": id}`.
    pub(crate) async fn targeting(kind: &str, id: i64) -> laravel::Result<Vec<TreeNode>> {
        TreeNode::query()
            .filter(col("tree_nodes.target").json_contains(json!({ "type": kind, "id": id })))
            .order_by(TreeNode::id.asc())
            .get()
            .await
    }

    /// Everything under this entry, at any depth, parents before their children.
    pub async fn descendants(&self) -> laravel::Result<Vec<TreeNode>> {
        let id = self.id;
        let rows = db::query!(
            "select n.id from tree_nodes n join tree_nodes top on top.id = {id}
             where n.path <@ top.path and n.id <> top.id order by nlevel(n.path), n.weight, n.id"
        )
        .select()
        .await?;
        let order: Vec<i64> = rows.iter().map(|row| row.try_get("id")).collect::<Result<_, _>>()?;
        in_order(order).await
    }

    /// This entry's ancestors, from the top of the tree down to its parent.
    pub async fn ancestors(&self) -> laravel::Result<Vec<TreeNode>> {
        let id = self.id;
        let rows = db::query!(
            "select n.id from tree_nodes n join tree_nodes leaf on leaf.id = {id}
             where n.path @> leaf.path and n.id <> leaf.id order by nlevel(n.path)"
        )
        .select()
        .await?;
        let order: Vec<i64> = rows.iter().map(|row| row.try_get("id")).collect::<Result<_, _>>()?;
        in_order(order).await
    }

    /// Moves the entry, and everything under it, to the end of another level of the same tree.
    ///
    /// # Errors
    /// When `parent` is the entry itself or something under it, which the database refuses.
    pub async fn move_to(&mut self, parent: Option<&TreeNode>) -> laravel::Result<()> {
        let (tree_id, parent_id) = (self.tree_id, parent.map(|parent| parent.id));
        let next: Option<i32> =
            db::query!("select coalesce(max(weight) + 1, 0) from tree_nodes where tree_id = {tree_id} and parent_id is not distinct from {parent_id}")
                .scalar()
                .await?;
        let node = self;
        update!(node { parent_id: parent_id, weight: next.unwrap_or(0) }).await?;
        Ok(())
    }
}
