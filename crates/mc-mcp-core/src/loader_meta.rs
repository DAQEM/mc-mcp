use crate::model::ExtractedHook;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FabricModMeta {
    pub id: String,
    pub version: String,
    pub name: Option<String>,
    pub access_widener: Option<String>,
    pub mixins: Vec<String>,
    pub entrypoints: HashMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeoForgeModMeta {
    pub mod_ids: Vec<String>,
    pub mixins: Vec<String>,
    pub access_transformers: Vec<String>,
}

/// Parse `fabric.mod.json` and emit `loader_entrypoint` hooks + structured metadata.
pub fn parse_fabric_mod_json(
    file_path: &str,
    content: &str,
) -> anyhow::Result<(FabricModMeta, Vec<ExtractedHook>)> {
    let val: serde_json::Value = serde_json::from_str(content)?;
    let id = val
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();
    let version = val
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("0.0.0")
        .to_string();
    let name = val
        .get("name")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let access_widener = val
        .get("accessWidener")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let mut mixins = Vec::new();
    if let Some(arr) = val.get("mixins").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(s) = item.as_str() {
                mixins.push(s.to_string());
            } else if let Some(s) = item.get("config").and_then(|v| v.as_str()) {
                mixins.push(s.to_string());
            }
        }
    }

    let mut entrypoints: HashMap<String, Vec<String>> = HashMap::new();
    let mut hooks = Vec::new();

    if let Some(ep_obj) = val.get("entrypoints").and_then(|v| v.as_object()) {
        for (ep_type, ep_val) in ep_obj {
            let mut classes = Vec::new();
            if let Some(arr) = ep_val.as_array() {
                for item in arr {
                    let cls = item
                        .as_str()
                        .or_else(|| item.get("value").and_then(|v| v.as_str()));
                    if let Some(fqcn) = cls {
                        classes.push(fqcn.to_string());
                        hooks.push(ExtractedHook {
                            hook_kind: "loader_entrypoint".to_string(),
                            loader: "fabric".to_string(),
                            file_path: file_path.to_string(),
                            line: 1,
                            target_fqcn: fqcn.to_string(),
                            target_member: Some(ep_type.clone()),
                            target_descriptor: None,
                            raw_spec: format!("fabric.entrypoints.{ep_type}={fqcn}"),
                            metadata: json!({
                                "kind": "fabric_entrypoint",
                                "mod_id": id,
                                "entrypoint_type": ep_type,
                            }),
                        });
                    }
                }
            }
            entrypoints.insert(ep_type.clone(), classes);
        }
    }

    if let Some(aw) = &access_widener {
        hooks.push(ExtractedHook {
            hook_kind: "loader_entrypoint".to_string(),
            loader: "fabric".to_string(),
            file_path: file_path.to_string(),
            line: 1,
            target_fqcn: aw.clone(),
            target_member: Some("accessWidener".to_string()),
            target_descriptor: None,
            raw_spec: format!("fabric.accessWidener={aw}"),
            metadata: json!({
                "kind": "fabric_access_widener_ref",
                "mod_id": id,
                "ref_file": aw,
            }),
        });
    }

    for mx in &mixins {
        hooks.push(ExtractedHook {
            hook_kind: "loader_entrypoint".to_string(),
            loader: "fabric".to_string(),
            file_path: file_path.to_string(),
            line: 1,
            target_fqcn: mx.clone(),
            target_member: Some("mixins".to_string()),
            target_descriptor: None,
            raw_spec: format!("fabric.mixins={mx}"),
            metadata: json!({
                "kind": "fabric_mixin_ref",
                "mod_id": id,
                "ref_file": mx,
            }),
        });
    }

    Ok((
        FabricModMeta {
            id,
            version,
            name,
            access_widener,
            mixins,
            entrypoints,
        },
        hooks,
    ))
}

/// Parse `META-INF/neoforge.mods.toml` and emit `loader_entrypoint` hooks + metadata.
pub fn parse_neoforge_mods_toml(
    file_path: &str,
    content: &str,
) -> anyhow::Result<(NeoForgeModMeta, Vec<ExtractedHook>)> {
    let val: toml::Value = toml::from_str(content)?;
    let mut mod_ids = Vec::new();
    let mut mixins = Vec::new();
    let mut access_transformers = Vec::new();
    let mut hooks = Vec::new();

    if let Some(mods) = val.get("mods").and_then(|v| v.as_array()) {
        for m in mods {
            if let Some(mod_id) = m.get("modId").and_then(|v| v.as_str()) {
                mod_ids.push(mod_id.to_string());
                hooks.push(ExtractedHook {
                    hook_kind: "loader_entrypoint".to_string(),
                    loader: "neoforge".to_string(),
                    file_path: file_path.to_string(),
                    line: 1,
                    target_fqcn: mod_id.to_string(),
                    target_member: Some("modId".to_string()),
                    target_descriptor: None,
                    raw_spec: format!("neoforge.modId={mod_id}"),
                    metadata: json!({
                        "kind": "neoforge_mod",
                        "mod_id": mod_id,
                        "display_name": m.get("displayName").and_then(|v| v.as_str()),
                        "version": m.get("version").and_then(|v| v.as_str()),
                    }),
                });
            }
        }
    }

    if let Some(mx_arr) = val.get("mixins").and_then(|v| v.as_array()) {
        for item in mx_arr {
            if let Some(cfg) = item.get("config").and_then(|v| v.as_str()) {
                mixins.push(cfg.to_string());
                hooks.push(ExtractedHook {
                    hook_kind: "loader_entrypoint".to_string(),
                    loader: "neoforge".to_string(),
                    file_path: file_path.to_string(),
                    line: 1,
                    target_fqcn: cfg.to_string(),
                    target_member: Some("mixins".to_string()),
                    target_descriptor: None,
                    raw_spec: format!("neoforge.mixins={cfg}"),
                    metadata: json!({
                        "kind": "neoforge_mixin_ref",
                        "ref_file": cfg,
                    }),
                });
            }
        }
    }

    if let Some(at_arr) = val.get("accessTransformers").and_then(|v| v.as_array()) {
        for item in at_arr {
            if let Some(f) = item.get("file").and_then(|v| v.as_str()) {
                access_transformers.push(f.to_string());
                hooks.push(ExtractedHook {
                    hook_kind: "loader_entrypoint".to_string(),
                    loader: "neoforge".to_string(),
                    file_path: file_path.to_string(),
                    line: 1,
                    target_fqcn: f.to_string(),
                    target_member: Some("accessTransformers".to_string()),
                    target_descriptor: None,
                    raw_spec: format!("neoforge.accessTransformers={f}"),
                    metadata: json!({
                        "kind": "neoforge_at_ref",
                        "ref_file": f,
                    }),
                });
            }
        }
    }

    Ok((
        NeoForgeModMeta {
            mod_ids,
            mixins,
            access_transformers,
        },
        hooks,
    ))
}
