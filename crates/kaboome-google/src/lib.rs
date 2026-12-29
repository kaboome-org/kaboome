//! Real Google Calendar backend: strict TLS, OAuth (PKCE, loopback) and the
//! `CalendarApi` implementation. The core only sees the trait.

pub mod api;
pub mod context;
pub mod device;
pub mod http;
pub mod invitations;
pub mod mail;
pub mod msoauth;
pub mod oauth;
mod oauth_page;
pub mod outlook;
pub mod pairing;
pub mod releases;

pub use api::{GoogleCalendar, Session};
pub use oauth::Client;
