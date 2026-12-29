//! Content management for Laravel for Rust applications, on PostgreSQL.
//!
//! It is a package, like `account-manager`, which it builds on for users, roles and permissions.
//! An entity's custom fields are one `jsonb` object, and not a row per field. The field registry
//! (`custom_fields`, `bundles`, `custom_fields_entity_config`) says which fields a bundle has and
//! casts their values; `laravel-jsonb` stores and filters them.

pub mod models;

use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;

pub use models::{dependents, expand};
pub use models::{
    Bundle, ContentItem, ContentItemRevision, ContentItemVersion, CustomField, DataType, FieldConfig, MediaFile, MediaItem, MediaItemRevision, NewFile, Page, Placement, Registry, Tree, TreeNode,
};

laravel::db::migrations!(fn migrations = "database/migrations");

/// Add it after `account_manager::AccountsServiceProvider`, whose `users` table these tables
/// refer to.
pub struct CmsServiceProvider;

impl ServiceProvider for CmsServiceProvider {
    fn register(&self, app: &mut Registrar) {
        app.migrations().add(migrations());
    }
}
