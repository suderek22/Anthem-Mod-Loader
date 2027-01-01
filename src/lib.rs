pub mod core;
pub mod dependencies;
pub mod github;
pub mod logs;
mod plugin_install;
mod plugin_updates;
pub mod plugins;
pub mod profiles;
pub mod protocol;
pub mod registry;
pub mod settings;
pub mod ui;

pub const APP_NAME: &str = "Anthem Mod Manager";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const APP_AUTHOR: &str = "suderek22";
pub const USER_AGENT: &str = concat!("Anthem-Mod-Manager/", env!("CARGO_PKG_VERSION"));
