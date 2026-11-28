//! Writers for the generated shared-constants artifacts (TS module + JSON parity resource).

use std::fs;
use std::path::Path;

use crate::consts::{ConstValue, TABLE};

use super::GENERATED_HEADER;

/// File stem of the generated constants module (not a type: excluded from the barrel).
pub(super) const CONSTS_STEM: &str = "consts";

fn render_value(value: ConstValue) -> Result<String, String> {
    match value {
        ConstValue::U16(number) => Ok(number.to_string()),
        ConstValue::Str(text) => serde_json::to_string(text).map_err(|error| error.to_string()),
    }
}

/// Renders [`TABLE`] as TypeScript `export const NAME = value as const;` lines.
pub fn render_consts_ts() -> Result<String, String> {
    let mut out = String::from(GENERATED_HEADER);
    for (name, value) in TABLE {
        out.push_str(&format!(
            "export const {name} = {} as const;\n",
            render_value(*value)?
        ));
    }
    Ok(out)
}

/// Renders [`TABLE`] as a flat JSON object (same names/values as the TS output).
pub fn render_consts_json() -> Result<String, String> {
    let mut rows = Vec::with_capacity(TABLE.len());
    for (name, value) in TABLE {
        rows.push(format!("  \"{name}\": {}", render_value(*value)?));
    }
    Ok(format!("{{\n{}\n}}\n", rows.join(",\n")))
}

pub(super) fn write_consts_ts(dir: &Path) -> Result<(), String> {
    fs::write(dir.join(format!("{CONSTS_STEM}.ts")), render_consts_ts()?)
        .map_err(|error| error.to_string())
}

/// Writes the constants table as JSON to `path` (Android parity-test resource).
pub fn export_consts_json_to(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    fs::write(path, render_consts_json()?).map_err(|error| error.to_string())
}
