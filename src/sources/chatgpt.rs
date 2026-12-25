//! ChatGPT account exports. Archive entries are read, never extracted.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{collections::HashSet, fs::File, path::Path};

pub(crate) fn conversation_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    name == "conversations.json"
        || name
            .strip_prefix("conversations-")
            .and_then(|s| s.strip_suffix(".json"))
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
}

pub(crate) fn is_export(path: &Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("zip"))
        || conversation_file(path)
        || path.is_dir()
            && std::fs::read_dir(path).is_ok_and(|entries| {
                entries
                    .flatten()
                    .any(|entry| conversation_file(&entry.path()))
            })
}

// One chunk at a time bounds memory to the largest conversations JSON member.
pub(crate) fn read(path: &Path, mut consume: impl FnMut(Vec<Value>) -> Result<()>) -> Result<()> {
    let before = std::fs::metadata(path).context("inspect ChatGPT export")?;
    if path.is_dir() {
        let mut files = std::fs::read_dir(path)
            .context("read ChatGPT export directory")?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<std::io::Result<Vec<_>>>()?;
        files.retain(|file| conversation_file(file));
        files.sort();
        ensure!(
            !files.is_empty(),
            "ChatGPT export has no conversation files"
        );
        for file in files {
            let metadata =
                std::fs::metadata(&file).context("inspect ChatGPT conversation chunk")?;
            let chunk = read_chunk(File::open(&file).context("open ChatGPT conversation chunk")?)?;
            crate::fingerprint::ensure_unchanged(&file, &metadata)?;
            consume(chunk)?;
        }
    } else if conversation_file(path) {
        consume(read_chunk(File::open(path).context("open ChatGPT JSON")?)?)?;
    } else {
        let mut archive = zip::ZipArchive::new(File::open(path).context("open ChatGPT ZIP")?)
            .context("read ChatGPT ZIP directory")?;
        let mut found = false;
        for index in 0..archive.len() {
            let entry = archive.by_index(index).context("read ChatGPT ZIP member")?;
            if !conversation_file(Path::new(entry.name())) {
                continue;
            }
            found = true;
            consume(read_chunk(entry)?)?;
        }
        ensure!(found, "ChatGPT ZIP has no conversation files");
    }
    crate::fingerprint::ensure_unchanged(path, &before)?;
    Ok(())
}

fn read_chunk(reader: impl std::io::Read) -> Result<Vec<Value>> {
    serde_json::from_reader(reader).map_err(|error| {
        anyhow::anyhow!(
            "invalid ChatGPT conversations JSON at line {}, column {}",
            error.line(),
            error.column()
        )
    })
}

pub(crate) fn timestamp(value: &Value) -> Option<String> {
    let seconds = value.as_f64()?;
    if !seconds.is_finite() {
        return None;
    }
    chrono::DateTime::from_timestamp(seconds.floor() as i64, 0).map(|time| time.to_rfc3339())
}

pub(crate) fn records(conversation: &Value) -> Result<Vec<super::NormalizedRecord>> {
    let mapping = conversation["mapping"]
        .as_object()
        .context("ChatGPT conversation missing mapping")?;
    let mut current = conversation["current_node"]
        .as_str()
        .context("ChatGPT conversation missing current_node")?;
    let mut seen = HashSet::new();
    let mut nodes = Vec::new();
    loop {
        ensure!(
            seen.insert(current),
            "ChatGPT conversation contains a parent cycle"
        );
        let node = mapping
            .get(current)
            .context("ChatGPT conversation has a missing parent")?;
        if let Some(message) = node.get("message").filter(|m| m.is_object()) {
            nodes.push(message);
        }
        match node["parent"].as_str() {
            Some(parent) => current = parent,
            None => break,
        }
    }
    nodes.reverse();
    Ok(nodes
        .into_iter()
        .filter_map(|message| {
            let role = message["author"]["role"].as_str()?;
            let content = &message["content"];
            let text = content["parts"]
                .as_array()
                .map(|parts| {
                    parts
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .or_else(|| content["text"].as_str().map(str::to_owned))
                .unwrap_or_default();
            // Keep unsupported multimodal records visible without inventing a transcription.
            let text = if text.is_empty() {
                format!(
                    "[{} content]",
                    content["content_type"].as_str().unwrap_or("unsupported")
                )
            } else {
                text
            };
            Some(super::NormalizedRecord::Message {
                timestamp: timestamp(&message["create_time"]),
                role: role.into(),
                content: text,
                opens_turn: role == "user",
                raw_json: message.to_string(),
            })
        })
        .collect())
}
