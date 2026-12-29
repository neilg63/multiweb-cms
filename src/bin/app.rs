//! A minimal host application: `cargo run --features app -- migrate`, then `-- serve`.

use std::process::ExitCode;

use account_manager::AccountsServiceProvider;
use laravel::Application;
use multiweb_cms::CmsServiceProvider;

// The framework's own tables for the database session, cache and queue drivers.
laravel::db::migrations!(fn migrations = "database/app");

fn main() -> ExitCode {
    Application::configure()
        .with_migrations(migrations())
        .with_providers(|providers| {
            // Accounts first: the CMS tables refer to `users`.
            providers.add(AccountsServiceProvider);
            providers.add(CmsServiceProvider);
        })
        .with_auth(|auth, _| account_manager::register_auth(auth))
        .run()
}
