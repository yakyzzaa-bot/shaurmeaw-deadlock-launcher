//! In-memory кэш состояния лаунчера, объединённый нативный watcher и двухканальный `IoWorker`.

mod cache_model;
mod disk_handlers;
mod heavy_handlers;
mod io_worker;
mod watcher;

pub use cache_model::*;
pub use io_worker::*;
pub use watcher::*;
