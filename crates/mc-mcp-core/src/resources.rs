use crate::model::ExtractedResource;

/// Extract resource metadata from a path under `assets/<namespace>/...` or `data/<namespace>/...`.
/// Accepts both archive-root paths (`assets/minecraft/lang/en_us.json`) and workspace paths
/// (`common/src/main/resources/assets/nomi/lang/en_us.json`).
pub fn extract_resource_from_file(
    file_path: &str,
    content: Option<&str>,
) -> Option<ExtractedResource> {
    let norm = file_path.replace('\\', "/");
    let rel = if let Some(idx) = norm.find("assets/") {
        &norm[idx..]
    } else if let Some(idx) = norm.find("data/") {
        &norm[idx..]
    } else {
        return None;
    };

    let mut parts = rel.splitn(3, '/');
    let root = parts.next()?; // assets or data
    let namespace = parts.next()?;
    let subpath = parts.next()?;
    if namespace.is_empty() || subpath.is_empty() {
        return None;
    }

    let category = classify_category(root, subpath);
    let keys = content
        .filter(|_| norm.ends_with(".json"))
        .map(|c| extract_json_keys(category, c))
        .unwrap_or_default();

    Some(ExtractedResource {
        namespace: namespace.to_string(),
        category: category.to_string(),
        resource_path: rel.to_string(),
        keys,
    })
}

fn classify_category(root: &str, subpath: &str) -> &'static str {
    let first_dir = subpath.split('/').next().unwrap_or("");
    match (root, first_dir) {
        ("assets", "lang") => "lang",
        ("assets", "models") => "model",
        ("assets", "blockstates") => "blockstate",
        ("data", "tags") => "tags",
        ("data", "recipe") | ("data", "recipes") => "recipe",
        ("data", "loot_table") | ("data", "loot_tables") => "loot_table",
        _ => "other",
    }
}

fn extract_json_keys(category: &str, content: &str) -> Vec<String> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(content) else {
        return Vec::new();
    };
    let mut keys = Vec::new();
    match category {
        "lang" => {
            if let Some(obj) = val.as_object() {
                keys.extend(obj.keys().take(5000).cloned());
            }
        }
        "tags" => {
            if let Some(arr) = val.get("values").and_then(|v| v.as_array()) {
                for item in arr.iter().take(2000) {
                    if let Some(s) = item.as_str() {
                        keys.push(s.to_string());
                    } else if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                        keys.push(id.to_string());
                    }
                }
            }
        }
        "recipe" => {
            if let Some(t) = val.get("type").and_then(|v| v.as_str()) {
                keys.push(format!("type:{t}"));
            }
            if let Some(r) = val.get("result") {
                if let Some(s) = r.as_str() {
                    keys.push(format!("result:{s}"));
                } else if let Some(id) = r.get("id").and_then(|v| v.as_str()) {
                    keys.push(format!("result:{id}"));
                } else if let Some(item) = r.get("item").and_then(|v| v.as_str()) {
                    keys.push(format!("result:{item}"));
                }
            }
        }
        "blockstate" => {
            if let Some(obj) = val.get("variants").and_then(|v| v.as_object()) {
                keys.extend(obj.keys().take(500).cloned());
            }
        }
        "model" => {
            if let Some(p) = val.get("parent").and_then(|v| v.as_str()) {
                keys.push(format!("parent:{p}"));
            }
            if let Some(obj) = val.get("textures").and_then(|v| v.as_object()) {
                for (k, v) in obj.iter().take(200) {
                    if let Some(s) = v.as_str() {
                        keys.push(format!("{k}:{s}"));
                    }
                }
            }
        }
        "loot_table" => {
            if let Some(t) = val.get("type").and_then(|v| v.as_str()) {
                keys.push(format!("type:{t}"));
            }
        }
        _ => {
            if let Some(obj) = val.as_object() {
                keys.extend(obj.keys().take(100).cloned());
            }
        }
    }
    keys
}
