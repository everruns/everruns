//! Anthropic Claude provider driver for Everruns.
//!
//! The `anthropic` module of `everruns-drivers` is part of the [Everruns](https://everruns.com)
//! ecosystem. It implements the [`ChatDriver`] contract from `everruns-contracts` and
//! registers Anthropic's Messages API driver into a [`DriverRegistry`].
//!
//! Provider crates depend on `everruns-contracts`; the provider SPI does not depend on
//! provider implementations. Hosts register whichever drivers they want to make
//! available.
//!
//! # Example
//!
//! ```
//! use everruns_drivers::anthropic::{AnthropicChatDriver, provider, register_driver};
//! use everruns_contracts::DriverRegistry;
//!
//! let driver = AnthropicChatDriver::new();
//! let service = provider("anthropic", "your-api-key");
//!
//! let mut registry = DriverRegistry::new();
//! register_driver(&mut registry);
//!
//! assert!(format!("{driver:?}").contains("AnthropicChatDriver"));
//! assert_eq!(service.id().as_str(), "anthropic");
//! ```

mod browser_toolset;
mod computer_toolset;
mod driver;
mod effort;
mod message_threads;
mod prefill;
mod recommended;
mod server_compaction;
mod web_search;

pub use driver::{AnthropicChatDriver, descriptor, from_env, provider, register_driver};

// Re-export core types for convenience
pub use everruns_contracts::driver_registry::{ChatDriver, DriverRegistry};

pub(crate) fn lock_unpoisoned<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
