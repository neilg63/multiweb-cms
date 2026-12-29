mod content;
mod field;
mod media;
mod page;
mod reference;
mod tree;

pub use content::{ContentItem, ContentItemRevision, ContentItemVersion};
pub use field::{Bundle, CustomField, DataMode, DataType, Field, FieldConfig, FieldErrors, Registry};
pub use media::{MediaFile, MediaItem, MediaItemRevision, NewFile, Usage, collect_usages};
pub use page::{BLOCKS, Page, Placement, normalise_path};
pub use reference::{dependents, expand};
pub use tree::{Tree, TreeNode};

use serde_json::{Map, Value};

/// What a revision stores: the display title, then every custom field.
fn snapshot_data(title: Option<&str>, info: &Map<String, Value>) -> Map<String, Value> {
    let mut data = Map::new();
    if let Some(title) = title {
        data.insert("title".to_owned(), Value::String(title.to_owned()));
    }
    data.extend(info.clone());
    data
}
