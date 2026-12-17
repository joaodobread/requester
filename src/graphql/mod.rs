//! GraphQL: o schema do servidor e tudo que o editor faz com ele.

pub mod edit;
pub mod query;
pub mod schema;

pub use schema::{Kind, Schema, Type, TypeRef};
