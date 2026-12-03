//! Embedded skill installation support for agent-exec.
//!
//! `install-skills` is intentionally narrow: it installs only the built-in
//! `agent-exec` skill into `.agents/skills/` or `.claude/skills/` and records
//! the result in `.skill-lock.json`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Embedded content of `skills/agent-exec/SKILL.md`.
const EMBEDDED_SKILL_MD: &[u8] = include_bytes!("../skills/agent-exec/SKILL.md");
const EMBEDDED_CLI_CONTRACT_MD: &[u8] =
    include_bytes!("../skills/agent-exec/references/cli-contract.md");
const EMBEDDED_COMPLETION_EVENTS_MD: &[u8] =
    include_bytes!("../skills/agent-exec/references/completion-events.md");
const EMBEDDED_HERMES_MD: &[u8] = include_bytes!("../skills/agent-exec/references/hermes.md");
const EMBEDDED_OPENCLAW_MD: &[u8] = include_bytes!("../skills/agent-exec/references/openclaw.md");

/// Represents a single embedded file: relative path within the skill dir and content.
pub struct EmbeddedFile {
    pub relative_path: &'static str,
    pub content: &'static [u8],
}

/// All embedded files for the built-in `agent-exec` skill.
pub static EMBEDDED_AGENT_EXEC_FILES: &[EmbeddedFile] = &[
    EmbeddedFile {
        relative_path: "SKILL.md",
        content: EMBEDDED_SKILL_MD,
    },
    EmbeddedFile {
        relative_path: "references/cli-contract.md",
        content: EMBEDDED_CLI_CONTRACT_MD,
    },
    EmbeddedFile {
        relative_path: "references/completion-events.md",
        content: EMBEDDED_COMPLETION_EVENTS_MD,
    },
    EmbeddedFile {
        relative_path: "references/hermes.md",
        content: EMBEDDED_HERMES_MD,
    },
    EmbeddedFile {
        relative_path: "references/openclaw.md",
        content: EMBEDDED_OPENCLAW_MD,
    },
];

/// A single entry in `.skill-lock.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockEntry {
    /// Skill name (directory name under `.agents/skills/`).
    pub name: String,
    /// Source type string used when the skill was installed.
    pub source_type: String,
    /// RFC 3339 timestamp of installation.
    pub installed_at: String,
    /// Absolute path to the installed skill directory.
    pub path: String,
}

/// Add or replace `entry` in the `.skill-lock.json` at `path`, keeping every other
/// key and skill untouched. The file may be ours (`{"skills":[...]}`) or another
/// installer's (`{"version":3,"skills":{name:{...}},...}`); anything else is an
/// error and the file is left as it was.
pub fn upsert_lock_entry(path: &Path, entry: &LockEntry) -> Result<()> {
    let mut lock: serde_json::Value = if path.exists() {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("read lock file {}", path.display()))?;
        serde_json::from_str(&raw).with_context(|| {
            format!(
                "lock file {} is not valid JSON; not overwriting it",
                path.display()
            )
        })?
    } else {
        serde_json::json!({ "skills": [] })
    };
    let value = serde_json::to_value(entry).context("serialize lock entry")?;
    let skills = lock
        .as_object_mut()
        .with_context(|| format!("lock file {} is not a JSON object", path.display()))?
        .entry("skills")
        .or_insert_with(|| serde_json::json!([]));
    match skills {
        serde_json::Value::Array(list) => {
            match list.iter_mut().find(|e| e["name"] == entry.name.as_str()) {
                Some(existing) => *existing = value,
                None => list.push(value),
            }
        }
        serde_json::Value::Object(map) => {
            map.insert(entry.name.clone(), value);
        }
        _ => anyhow::bail!(
            "lock file {} has a `skills` value that is neither an array nor an object",
            path.display()
        ),
    }

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create dirs for {}", path.display()))?;
    }
    let json = serde_json::to_string_pretty(&lock).context("serialize lock file")?;
    std::fs::write(path, json).with_context(|| format!("write lock file {}", path.display()))
}

/// Result of installing the built-in skill.
#[derive(Debug, Clone)]
pub struct InstalledSkill {
    pub name: String,
    pub path: PathBuf,
    pub source_type: String,
}

/// Install the built-in `agent-exec` skill into `agents_dir/skills/agent-exec/`.
pub fn install_builtin(agents_dir: &Path) -> Result<InstalledSkill> {
    let name = "agent-exec";
    let dest = agents_dir.join("skills").join(name);
    std::fs::create_dir_all(&dest)
        .with_context(|| format!("create skill dir {}", dest.display()))?;
    for file in EMBEDDED_AGENT_EXEC_FILES {
        let file_dest = dest.join(file.relative_path);
        if let Some(parent) = file_dest.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create parent dir {}", parent.display()))?;
        }
        std::fs::write(&file_dest, file.content)
            .with_context(|| format!("write embedded file {}", file_dest.display()))?;
    }
    Ok(InstalledSkill {
        name: name.to_string(),
        path: dest,
        source_type: "embedded".to_string(),
    })
}

/// Resolve the root directory for skill installation.
pub fn resolve_root_dir(global: bool, claude: bool) -> Result<PathBuf> {
    let root_name = if claude { ".claude" } else { ".agents" };
    if global {
        let home = directories::UserDirs::new()
            .ok_or_else(|| anyhow::anyhow!("cannot determine home directory"))?
            .home_dir()
            .to_path_buf();
        Ok(home.join(root_name))
    } else {
        let cwd = std::env::current_dir().context("get current directory")?;
        Ok(cwd.join(root_name))
    }
}
