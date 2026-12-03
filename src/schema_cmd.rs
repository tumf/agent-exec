//! Implementation of the `schema` subcommand.
//!
//! Returns `schema/agent-exec.schema.json`, embedded at build time so every
//! installed binary answers with its own schema regardless of where it runs.

use anyhow::{Context, Result};

use crate::schema::{Response, SchemaData};

const SCHEMA_JSON: &str = include_str!("../schema/agent-exec.schema.json");

pub struct SchemaOpts;

/// Execute the `schema` subcommand: print the embedded JSON Schema in a JSON envelope.
pub fn execute(_opts: SchemaOpts) -> Result<()> {
    let schema: serde_json::Value =
        serde_json::from_str(SCHEMA_JSON).context("schema file is not valid JSON")?;

    // Extract generated_at from the schema's `$comment` or use a static fallback.
    let generated_at = schema
        .get("$comment")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();

    let data = SchemaData {
        schema_format: "json-schema-draft-07".to_string(),
        schema,
        generated_at,
    };

    Response::new("schema", data).print();
    Ok(())
}
