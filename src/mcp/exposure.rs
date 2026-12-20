//! Alternate MCP surfaces resolve names through the same catalog at listing
//! and dispatch. A client cannot call a hidden entry by guessing its name.
use super::protocol::mcp_tool_definitions;
use crate::engine::LinkEngine;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub(super) struct Catalog {
    pub listing: Value,
    pub core: HashSet<String>,
    pub routes: HashMap<String, HashMap<String, String>>,
}

fn identifier(raw: &str) -> String {
    let name = raw
        .replace('.', "__")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>();
    if name.len() > 116 {
        format!(
            "{}__{}",
            &name[..96],
            &crate::ids::sha256_hex(raw.as_bytes())[..16]
        )
    } else {
        name
    }
}

pub(super) async fn catalog(engine: &LinkEngine) -> Result<Catalog, String> {
    let mode = engine.config.tool_mode.as_deref().unwrap_or("codemode");
    let direct = mode == "direct";
    let mut defs = mcp_tool_definitions();
    defs.retain(|t| {
        t["name"] == "resume"
            || !direct && matches!(t["name"].as_str(), Some("skills" | "describe" | "search"))
    });
    let core = defs
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect::<HashSet<_>>();
    let mut used = core.clone();
    let mut routes: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut routers = HashMap::<String, String>::new();
    let mut apps = engine
        .db
        .list_apps()
        .map_err(|_| "Cannot read tool catalog")?;
    apps.sort_by_key(|a| (a.kind == "builtin", a.slug.clone()));
    let mut truncated = false;
    'apps: for app in apps {
        if !engine.includes(&app, None) {
            continue;
        }
        let Ok(mut manifest) = engine.load_app_manifest(&app).await else {
            continue;
        };
        manifest.tools.sort_by(|a, b| a.name.cmp(&b.name));
        for t in manifest.tools {
            if super::extensions::app_only(&t.annotations) || !engine.includes(&app, Some(&t.name))
            {
                continue;
            }
            let full = format!("{}.{}", app.slug, t.name);
            let path = format!("tools.{full}");
            let (prefix, leaf) = if app.kind == "saved-mcp" {
                let mut parts = t.name.splitn(3, '.');
                let (Some(owner), Some(conn), Some(leaf)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    continue;
                };
                (format!("{}.{owner}.{conn}", app.slug), leaf)
            } else {
                (app.slug.clone(), t.name.as_str())
            };
            if direct && defs.len() >= engine.config.direct_max_tools {
                truncated = true;
                break 'apps;
            }
            if !direct && let Some(router) = routers.get(&prefix) {
                routes
                    .entry(router.clone())
                    .or_default()
                    .insert(leaf.to_string(), path);
                continue;
            }
            let original = if direct { &full } else { &prefix };
            let mut name = identifier(original);
            if !used.insert(name.clone()) {
                name = format!(
                    "{}__{}",
                    &name[..name.len().min(104)],
                    &crate::ids::sha256_hex(original.as_bytes())[..16]
                );
                if !used.insert(name.clone()) {
                    return Err("Ambiguous tool name".into());
                }
            }
            if direct {
                let mut annotations = t.annotations.as_object().cloned().unwrap_or_default();
                annotations.insert("readOnlyHint".into(), json!(t.kind == "query"));
                annotations.entry("destructiveHint").or_insert(json!(false));
                let mut entry = json!({"name":name,"description":t.description,"inputSchema":t.input_schema,"annotations":annotations});
                if let Some(uri) = t.annotations["_meta"]["ui"]["resourceUri"].as_str() {
                    entry["_meta"] = t.annotations["_meta"].clone();
                    entry["_meta"]["ui"]["resourceUri"] =
                        json!(super::extensions::namespace(&prefix, uri));
                    entry["annotations"]
                        .as_object_mut()
                        .unwrap()
                        .remove("_meta");
                }
                defs.push(entry);
                routes.entry(name).or_default().insert(String::new(), path);
            } else {
                defs.push(json!({"name":name,"description":format!("Call an operation in tools.{prefix}. Use search to inspect names."),"inputSchema":{"type":"object","properties":{"tool":{"type":"string"},"input":{"type":"object"}},"required":["tool"]}}));
                routers.insert(prefix, name.clone());
                routes
                    .entry(name)
                    .or_default()
                    .insert(leaf.to_string(), path);
            }
        }
    }
    let mut listing = json!({"tools":defs});
    if truncated {
        listing["_meta"] = json!({"truncated":true,"limit":engine.config.direct_max_tools,"hint":"Switch to codemode for the complete catalog."});
    }
    Ok(Catalog {
        listing,
        core,
        routes,
    })
}
