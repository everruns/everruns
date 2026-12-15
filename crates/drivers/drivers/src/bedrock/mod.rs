#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
//! AWS Bedrock Runtime provider driver for Everruns.
//!
//! The `bedrock` module of `everruns-drivers` implements the [`ChatDriver`] contract from `everruns-contracts`
//! using the AWS Bedrock Runtime `Converse` and `ConverseStream` APIs, signed
//! with SigV4 and sent over the shared provider HTTP client.
//! It is part of the [Everruns](https://everruns.com) ecosystem and pairs with
//! the application-facing `everruns` crate.
//!
//! Credentials are encoded as JSON in the `api_key` field:
//! ```json
//! {"access_key_id":"...","secret_access_key":"...","session_token":"...","region":"us-east-1"}
//! ```
//! `session_token` is optional. The `base_url` field is unused.
//!
//! With the opt-in `default-credentials` feature, [`BedrockAuth::default_chain`]
//! and [`provider_from_default_chain`] authenticate through the AWS default
//! credential chain instead (environment, profile/SSO, web identity,
//! ECS/AgentCore container credentials, instance profile), so a process running
//! under an IAM role needs no static keys.
//!
//! # Example
//!
//! ```
//! use everruns_drivers::bedrock::{BedrockChatDriver, register_driver};
//! use everruns_contracts::DriverRegistry;
//!
//! let mut registry = DriverRegistry::new();
//! register_driver(&mut registry);
//! ```

mod cache;
mod credential;
#[cfg(feature = "bedrock-default-credentials")]
mod default_chain;
mod driver;
mod ergo;
mod reasoning;
mod transport;

pub use credential::BedrockCredential;
#[cfg(feature = "bedrock-default-credentials")]
pub use driver::provider_from_default_chain;
pub use driver::{BedrockAuth, BedrockChatDriver, descriptor, from_env, provider, register_driver};

pub use everruns_contracts::driver_registry::{ChatDriver, DriverRegistry};
